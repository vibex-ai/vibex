//! The session shell: the sessions page, the conversation and the workbench.
//!
//! Three pages side by side, drawn with `nsh`. The conversation is the one in
//! the middle: a header of three floating controls, the transcript as a
//! virtualized list of rows, and the prompt card pinned above the keyboard. A
//! session being written takes the transcript's place on that same page. The
//! sessions tree fills the page on its left and the workspace's files, changes
//! and terminal the page on its right. The app's session service owns the data
//! and the actions; this module binds them and decides how a row looks.
//!
//! The timeline renders desktop-projected turns and activity groups as a
//! virtual list with touch disclosures and native Markdown views. A turn's
//! working rows hang on one rail, so a run of steps reads as one run.
//!
//! A row's commands are behind a long press, in a menu raised beside the
//! finger ([`crate::ui::menu`]); what a command still has to ask is asked in
//! a sheet of cards ([`crate::ui::sheet`]).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use nsh_base::{ButtonElement, button};
use nsh_core::{
    element::{ImageSrc, Painter, Position, TextSelectionEvent, canvas},
    keymap::{OverFocused, When},
    prelude::*,
};

use crate::{
    copy, layout,
    screens::connecting::{self as connecting_screen, ConnectionState},
    theme,
    ui::{
        action, compose, field, markdown,
        menu::{self, Menu, MenuEntry, MenuSide},
        surface,
    },
    update,
};

pub(crate) mod find;
pub(crate) mod pager;
mod tree;
mod workbench;

pub(crate) use pager::track_text_selection;
use pager::{Pager, ShellPage};
pub use tree::{
    SidebarBotBadge, SidebarCardSlice, SidebarRowKind, SidebarRowView, SidebarSessionFilter,
    SidebarSessionFilters, SidebarSessionSortMode, SidebarSideChatBadgeState, SidebarTree,
};
use workbench::WorkbenchTab;

/// How a session is doing, for the drawer's dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    /// The Agent is working.
    Running,
    /// Waiting for a person: a question or a permission.
    Waiting,
    /// Idle.
    Idle,
    /// The last turn failed.
    Failed,
}

/// A session in the drawer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    /// The Agent's name.
    pub agent: String,
    /// When it last spoke, already formatted ("2m", "14:05").
    pub meta: String,
    pub state: SessionState,
    pub terminal: bool,
    /// The project the session belongs to, for the drawer's grouping.
    pub project_id: String,
    pub project_name: String,
    /// The checkout or worktree it runs in, for the row's second line.
    pub workspace_id: String,
    pub workspace_label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConversationState {
    Loading,
    #[default]
    Ready,
    Failed(SharedString),
}

/// What kind of timeline row this is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EntryKind {
    /// What the person wrote.
    User,
    /// What the Agent answered.
    Agent,
    /// The Agent's reasoning.
    Reasoning,
    /// A tool call or command.
    Tool,
    /// A system or Git notice.
    #[default]
    Notice,
    /// A failure.
    Error,
    /// The turn's changed files, summarized.
    Changes,
    /// A permission request or its resolution.
    Permission,
    /// A question request or its resolution.
    Question,
    /// A declarative Agent UI surface.
    UiSurface,
    /// The fold above one turn's working rows.
    ProcessHeader,
    ActivityGroup,
    Generating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityGlyph {
    Command,
    Search,
    Directory,
    Read,
    Edit,
    Create,
    Delete,
    Plan,
    Agent,
    Image,
    Integration,
    Web,
    Retry,
    Tool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityDetail {
    pub label: String,
    pub text: String,
    pub copy: String,
}

/// One materialized image preview attached to a timeline activity row (such as
/// an Agent `read` / `view_file` / `view_image` call).
///
/// Stores only compact cache URIs (`file://...`) and upright intrinsic
/// dimensions — never multi-MB base64 strings — so `publish()` and reactive
/// reads never clone raw image payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityImagePreview {
    pub id: String,
    pub label: String,
    pub mime_type: String,
    /// Compact URI pointing to the off-thread downscaled thumbnail (`<= 512px`)
    /// rendered inside the scrolling timeline.
    pub thumbnail_uri: String,
    /// Compact URI pointing to the full-resolution cached file opened on tap
    /// in the full-screen attachment preview sheet.
    pub full_uri: String,
    /// Upright intrinsic width in pixels (`0` if unknown).
    pub width: u32,
    /// Upright intrinsic height in pixels (`0` if unknown).
    pub height: u32,
}

/// Hydration state for an activity row's viewed-image preview(s).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ActivityImageState {
    /// Not a viewed-image row (or no image preview to display).
    #[default]
    None,
    /// Image bytes are being fetched from the host or downscaled off-thread.
    Loading,
    /// Materialized thumbnail preview(s) are ready to render.
    Ready(Vec<ActivityImagePreview>),
    /// Hydration failed; the card offers an explicit tap-to-retry action.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityView {
    pub glyph: ActivityGlyph,
    pub target: String,
    pub path: Option<String>,
    pub failed: bool,
    pub error: Option<String>,
    pub duration: Option<String>,
    /// Lines an edit added, when the row carries a patch to count them from.
    pub added_lines: Option<u32>,
    /// Lines an edit removed, when the row carries a patch to count them from.
    pub removed_lines: Option<u32>,
    pub details_pending: bool,
    pub details_loading: bool,
    pub details: Vec<ActivityDetail>,
    pub images: ActivityImageState,
}

/// Localized header copy for an Agent image-read row, matching desktop's
/// `Viewed N image(s)` / `Viewing N image(s)` disclosure labels.
pub fn viewed_image_label(count: usize, running: bool) -> String {
    viewed_image_label_for_locale(count, running, copy::language().locale())
}

fn viewed_image_label_for_locale(
    count: usize,
    running: bool,
    locale: vibex_locale::locale::Locale,
) -> String {
    let count = count.max(1);
    match (running, count) {
        (true, 1) => locale
            .text("Viewing 1 image", "正在查看 1 张图像", "正在檢視 1 張圖像")
            .to_owned(),
        (true, n) => locale
            .text(
                "Viewing {n} images",
                "正在查看 {n} 张图像",
                "正在檢視 {n} 張圖像",
            )
            .replace("{n}", &n.to_string()),
        (false, 1) => locale
            .text("Viewed 1 image", "已查看 1 张图像", "已檢視 1 張圖像")
            .to_owned(),
        (false, n) => locale
            .text(
                "Viewed {n} images",
                "已查看 {n} 张图像",
                "已檢視 {n} 張圖像",
            )
            .replace("{n}", &n.to_string()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnFileChange {
    pub path: String,
    pub row_id: String,
    pub deleted: bool,
}

/// One row of the transcript.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TimelineEntry {
    pub id: String,
    /// Stable `virtual_list` cell identity when it should survive an optimistic
    /// -> authoritative row ID handoff without tearing down and remounting the
    /// cell. Falls back to `id` when `None`.
    pub render_key: Option<String>,
    pub kind: EntryKind,
    /// A tool's name, the Agent's name, a row's heading.
    pub title: String,
    /// The text itself.
    pub body: String,
    /// A short status ("done", "running", a path).
    pub meta: String,
    pub streaming: bool,
    /// The turn this row belongs to; empty when the row stands alone.
    pub turn_id: String,
    /// Whether the fold or the row's detail is open.
    pub expanded: bool,
    /// Whether a row has more detail to read.
    pub expandable: bool,
    /// What the user message carried.
    pub attachments: Vec<AttachmentItem>,
    /// The row's newest sequence, for a fork cut.
    pub last_sequence: i64,
    /// When the turn started, for its working header.
    pub started_at_ms: i64,
    /// When the turn ended, when it did.
    pub ended_at_ms: i64,
    /// Whether the turn is finished.
    pub complete: bool,
    pub parent_id: Option<String>,
    pub activity: Option<ActivityView>,
    pub changed_files: Vec<TurnFileChange>,
    /// The Agent that ran the turn, for the working header's mark. Empty when
    /// the row does not know, which draws the default one.
    pub agent: String,
    /// Whether this is the turn's answer, the one row that concludes it.
    ///
    /// A turn's process rows are the Agent's working notes; only the answer is
    /// what the reader came for, so only it carries the row's actions.
    pub conclusion: bool,
    /// The emoji the Agent set on this message, when it set one.
    ///
    /// It rides on the bubble rather than in the prose: the Agent answers a
    /// message with a reaction through its own tool, and the reader sees it as
    /// the mark they would have left themselves.
    pub reaction: Option<SharedString>,
    /// How the message reached the turn, when it was not an ordinary prompt.
    ///
    /// A steered or resent message wears a glyph on the bubble's lower edge,
    /// as the desktop draws it: it says what the message did without a line of
    /// status text above the bubble.
    pub delivery: Option<MessageDelivery>,
    /// Declarative UI surface payload when `kind == EntryKind::UiSurface`.
    pub smart_card: Option<crate::ui::smart_card::SmartCardModel>,
}

/// How a message reached the turn it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageDelivery {
    /// Injected into a turn that was already running.
    Steer,
    /// Interrupted the running turn and claimed a new one.
    Resend,
}

/// What the session is running on, for the composer's runtime trigger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSummaryView {
    pub agent_id: String,
    pub agent: String,
    pub model_id: String,
    pub model: String,
    pub reasoning: String,
    pub mode: String,
    /// Whether the session has been moved off the Agent's own defaults.
    pub options_set: bool,
    pub reasoning_set: bool,
    pub mode_set: bool,
    pub available: bool,
}

/// Compact, Zedra-aligned readiness summary for one Agent in the runtime picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentReadinessView {
    pub origin_label: Option<String>,
    pub plan_capsule: Option<String>,
    pub remaining_label: Option<String>,
    pub reset_hint: Option<String>,
    pub quota_tone: vibex_ui::AgentQuotaTone,
    pub needs_sign_in: bool,
}

impl AgentReadinessView {
    pub fn is_empty(&self) -> bool {
        self.origin_label.is_none()
            && self.plan_capsule.is_none()
            && self.remaining_label.is_none()
            && !self.needs_sign_in
    }
}

/// The state and callbacks shared by the Agent settings sheet in both an open
/// session and a session being created.
#[derive(Clone)]
pub struct RuntimePickerHost {
    pub summary: Signal<Option<RuntimeSummaryView>>,
    pub options: Signal<Vec<RuntimeOptionView>>,
    pub readiness: Signal<std::collections::BTreeMap<String, AgentReadinessView>>,
    pub reasoning: Signal<Vec<RuntimeChoiceView>>,
    pub modes: Signal<Vec<RuntimeChoiceView>>,
    pub features: Signal<Vec<RuntimeFeatureView>>,
    pub open: Signal<bool>,
    pub busy: Signal<bool>,
    pub on_open: Action,
    pub on_close: Action,
    /// Called when the reader taps an Agent chip in the picker. New-session
    /// mode uses this to immediately switch the draft selection to that Agent's
    /// remembered provider, model and options; an existing session leaves it
    /// `None` so browsing another Agent does not mutate the live session until
    /// a model row is chosen.
    pub on_choose_agent: Option<ChooseAgent>,
    pub on_choose_runtime: Rc<dyn Fn(&str)>,
    pub on_choose_reasoning: Rc<dyn Fn(&str)>,
    pub on_choose_mode: Rc<dyn Fn(&str)>,
    pub on_choose_feature: ChooseFeature,
}

/// One Agent + auth source + model the runtime can run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeOptionView {
    pub id: String,
    pub agent_id: String,
    pub agent: String,
    pub model: String,
    /// Optional secondary note shown under the model name; empty when the
    /// fold header already names the provider.
    pub detail: String,
    pub selected: bool,
    /// Whether this option is the Agent's last remembered choice, used to
    /// expand its provider fold when browsing another Agent on a live session.
    pub preferred: bool,
    pub available: bool,
    /// The provider profile, account or route the option draws from, as a
    /// stable key to group by.
    pub source_key: String,
    /// The display name of the provider profile, account or route shown on the
    /// fold header.
    pub source_label: String,
    /// The model's own id, for its brand mark.
    pub model_id: String,
}

/// One value of a reasoning, mode or session option row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeChoiceView {
    pub value: String,
    pub label: String,
    pub selected: bool,
}

/// One of the Agent's own session options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeFeatureView {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub toggle: bool,
    pub explicit_value: Option<String>,
    pub values: Vec<RuntimeChoiceView>,
}

/// What the runtime last reported about the session's token use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TokenUsageView {
    /// Context used, as a percentage, when the runtime reports both numbers.
    pub percent: Option<u8>,
    pub used: u64,
    pub size: u64,
    pub input: u64,
    pub output: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarSectionKind {
    Folder,
    Group,
}

/// One drawer section the authority arranged: a folder or a session group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarSectionView {
    pub kind: SidebarSectionKind,
    pub pinned: bool,
    pub id: String,
    /// The project a folder or group belongs to; `None` only for a legacy
    /// runtime-wide section.
    pub project_id: Option<String>,
    /// The worktree a group is anchored to, for the session-row menus that
    /// offer to join a group in the same scope.
    pub workspace_id: Option<String>,
    pub parent_id: Option<String>,
    pub depth: usize,
    pub collapsed: bool,
    pub name: String,
    pub session_ids: Vec<String>,
    /// The idle days after which a folder archives its own sessions.
    pub auto_archive_after_days: Option<u8>,
    /// Whether automatic continuation is on for every member of a group.
    pub auto_continue: bool,
}

/// One message a session is holding for a later hour.
///
/// The row menu addresses the holder's queue entry, so the id travels with
/// the session it belongs to; a sheet that only knew the session could not
/// cancel or move the deadline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledSendView {
    pub session_id: String,
    pub message_id: u64,
    pub scheduled_at_ms: i64,
}

/// A prompt waiting for the running turn to settle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedMessageView {
    pub id: u64,
    pub text: String,
    pub attachment_count: usize,
    pub scheduled_at_ms: Option<i64>,
    /// True while this row is an optimistic local placeholder awaiting the
    /// desktop authority's assigned `message_id`.
    pub pending: bool,
}

/// One prompt already sent, for the composer's history sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposerHistoryEntry {
    pub id: String,
    pub text: String,
    pub sequence: i64,
}

/// What one step of the Agent's plan is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanStepState {
    Pending,
    Running,
    Completed,
    Failed,
}

/// One step of the Agent's current plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanStepView {
    pub title: String,
    pub state: PlanStepState,
}

/// The Agent's current plan, for the bar above the composer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanView {
    pub title: String,
    pub steps: Vec<PlanStepView>,
    pub completed: usize,
    pub current: usize,
}

/// The phase of the session's goal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalPhaseView {
    Active,
    Paused,
    Blocked,
    UsageLimited,
    BudgetLimited,
    Complete,
    Unknown,
}

/// The session's standing goal, for the bar above the composer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalView {
    pub objective: String,
    pub phase: GoalPhaseView,
    pub progress: Option<String>,
    pub can_pause: bool,
    pub can_resume: bool,
    pub can_clear: bool,
}

/// Lifecycle phase of an active background task or subagent above the composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundTaskStatus {
    Started,
    Running,
}

/// One active background task or subagent running for the open session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundTaskView {
    pub id: String,
    pub label: String,
    pub summary: String,
    pub status: BackgroundTaskStatus,
    pub started_at_ms: i64,
}

/// The Agent's predicted next prompt for the open session, shown as a tappable
/// suggestion above the empty composer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PredictedInputView {
    pub item_id: SharedString,
    pub text: SharedString,
}

/// What the reader asked the goal to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalControl {
    Pause,
    Resume,
    Clear,
}

/// The answer a permission card offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionChoice {
    /// Allow this one action.
    Allow,
    /// Allow this kind of action for the session.
    AlwaysAllow,
    /// Refuse it.
    Deny,
}

/// Answers a permission card with the exact button the user pressed.
type PermissionAction = Rc<dyn Fn(&str, &PermissionOption)>;

/// One button of a permission card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionOption {
    pub id: String,
    pub label: String,
    pub choice: PermissionChoice,
    /// The provider's own option id, when the request carried one. Sending it
    /// back applies exactly this button; two buttons can share a `choice`
    /// (plan approval offers "auto" and "bypass permissions" as two
    /// always-allow options), so the choice alone is not enough.
    pub provider_id: Option<String>,
}

/// A permission the Agent is waiting on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingPermission {
    pub request_id: String,
    pub title: String,
    /// What the action would do, one line each.
    pub details: Vec<String>,
    pub options: Vec<PermissionOption>,
}

/// The answer to one question field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionAnswer {
    /// Text, a number, or a chosen option's value.
    Text(String),
    /// A yes/no field.
    Boolean(bool),
    /// The values chosen in a multi-select field.
    Texts(Vec<String>),
}

/// One field of a question the Agent asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionField {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub required: bool,
    pub kind: QuestionFieldKind,
}

/// What a question field shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionFieldKind {
    /// A text field (a number is typed here too).
    Text { default: Option<String> },
    /// A choice among options.
    Choice {
        options: Vec<QuestionOption>,
        default: Option<String>,
    },
    /// Yes or no.
    Boolean { default: Option<bool> },
    /// Any number of the options.
    Multi {
        options: Vec<QuestionOption>,
        default: Vec<String>,
    },
}

/// One option of a choice field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionOption {
    pub value: String,
    pub label: String,
}

/// A question the Agent is waiting on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingQuestion {
    pub request_id: String,
    pub title: String,
    pub message: String,
    pub fields: Vec<QuestionField>,
}

/// What the person submitted for a question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionResponse {
    /// Every field's answer, in field order.
    Submit(Vec<(String, QuestionAnswer)>),
    /// Leave the question unanswered.
    Decline,
}

/// Answers a question card.
type QuestionAction = Rc<dyn Fn(&str, QuestionResponse)>;

/// What the person typed into the terminal.
type TerminalInput = Rc<dyn Fn(&str)>;

/// A file or photo waiting to be sent with the message or previewed in the
/// timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentItem {
    pub id: String,
    pub label: String,
    pub mime_type: String,
    /// Full-resolution URI (`file://...` once materialized, `data:` while
    /// staged in the composer, or `vibex-inline-attachment://...` while hydrating).
    pub uri: String,
    /// Optional compact URI (`file://...`) pointing to a downscaled thumbnail
    /// used in scrolling timeline tiles, preserving full-res `uri` for tap preview.
    pub thumbnail_uri: Option<String>,
}

impl AttachmentItem {
    /// Returns the compact thumbnail URI when materialized, falling back to
    /// `self.uri`.
    pub fn display_thumbnail_uri(&self) -> &str {
        self.thumbnail_uri
            .as_deref()
            .map(str::trim)
            .filter(|uri| !uri.is_empty())
            .unwrap_or(self.uri.as_str())
    }
}

/// Opens a path (a directory or a file) in the files surface.
type OpenPath = Rc<dyn Fn(&str)>;

/// Opens a path's diff, staged or not.
type OpenDiff = CollapseAction;

/// Opens the actions sheet for a session, with its id and title.
type SessionMenu = FolderNameAction;

use crate::screens::new_session::{
    NewBotHost, NewBotRoomHost, NewSessionFilingChoice, NewSessionFilingTarget, NewSessionHost,
    NewSessionMode, ProjectBrowserHost, WorkspaceChoice, new_session as new_session_page,
    project_browser_sheet as project_browser,
};

/// A callback with no arguments.
type Action = Rc<dyn Fn()>;
/// Chooses a value for one of the Agent's session options.
type ChooseAgent = Rc<dyn Fn(&str)>;
type ChooseFeature = Rc<dyn Fn(&str, Option<&str>)>;
/// Opens one user message for replacement.
type EditMessage = Rc<dyn Fn(i64, &str)>;
pub(crate) type OpenAttachment = Rc<dyn Fn(&AttachmentItem)>;
type BatchAction = Rc<dyn Fn(&[String])>;
type FolderNameAction = Rc<dyn Fn(&str, &str)>;
type CancelScheduledAction = Rc<dyn Fn(&str, u64)>;
type RescheduleScheduledAction = Rc<dyn Fn(&str, u64, u64)>;
type FolderArchiveAction = Rc<dyn Fn(&str, Option<u8>)>;
type CreateGroupAction = Rc<dyn Fn(&str, &[String])>;
type CollapseAction = SessionToggle;
type SessionToggle = Rc<dyn Fn(&str, bool)>;
type MoveSessionAction = Rc<dyn Fn(&str, Option<&str>)>;
pub type BrowseDirs = Rc<dyn Fn(Option<&str>)>;
/// Opens one row's full detail.
type ToggleDetail = Rc<dyn Fn(&str, i64)>;
type RevealRow = Rc<dyn Fn(&str, bool)>;
/// The last older-history snapshot the auto-load saw: the cursor, the row
/// count and the oldest loaded key. Held behind `Rc<RefCell<_>>` so the
/// scroll and load handlers share one value without re-rendering.
type AutoOlderSnapshot = Rc<RefCell<Option<(Option<String>, usize, Option<String>)>>>;

/// One entry of the composer's `/` palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandEntry {
    pub id: String,
    pub label: String,
    pub description: String,
    /// What pressing it puts in the composer.
    pub insertion: String,
}

/// Asks for the commands matching what follows `/`.
pub(crate) type CommandQuery = Rc<dyn Fn(&str)>;

/// Asks for the references matching what follows `@`.
pub(crate) type MentionQuery = Rc<dyn Fn(&str)>;

/// Discovery state for one composer palette (`/`, `@`, or `$`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PaletteStatus {
    /// No active query or palette is dismissed.
    #[default]
    Idle,
    /// Waiting on the runtime (or new-session choices) to answer the query.
    Loading,
    /// The latest query completed.
    Ready,
    /// The latest query failed; carries a short user-facing reason.
    Error(SharedString),
}

/// Which prefix opened the palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaletteKind {
    Slash,
    Mention,
    Skill,
}

/// State and callbacks for a native terminal Agent session rendered directly
/// on the main session page.
#[derive(Clone)]
pub struct SessionTerminalHost {
    pub visible: Signal<bool>,
    pub title: Signal<Option<SharedString>>,
    pub error: Signal<Option<SharedString>>,
    pub term_ref: ComponentRef<crate::screens::terminal::Terminal>,
    pub active: Signal<Option<String>>,
    pub busy: Signal<bool>,
    pub output_revision: Signal<u64>,
    pub stopped: Signal<Option<crate::screens::terminal::TerminalSessionStopped>>,
    pub restarting: Signal<bool>,
    pub on_data: TerminalInput,
    pub on_resize: Rc<dyn Fn(u32, u32)>,
    pub on_title: Rc<dyn Fn(&str)>,
    pub on_retry: Action,
    pub on_restart: Action,
}

/// What the shell may do, and the state it shows.
#[derive(Clone)]
pub struct SessionHost {
    pub sessions: Signal<Vec<SessionSummary>>,
    pub active: Signal<Option<String>>,
    pub pinned: Signal<Vec<String>>,
    pub auto_continue_sessions: Signal<Vec<String>>,
    pub sidebar: SidebarTree,
    pub on_set_session_auto_continue: SessionToggle,
    pub sidebar_sections: Signal<Vec<SidebarSectionView>>,
    pub folder_open: Signal<bool>,
    pub folder_name: Signal<String>,
    pub on_open_subfolder: Rc<dyn Fn(&str)>,
    pub on_open_folder: Action,
    pub on_close_folder: Action,
    pub on_create_folder: Action,
    pub on_rename_folder: FolderNameAction,
    pub on_archive_folder: Rc<dyn Fn(&str)>,
    pub on_delete_folder: Rc<dyn Fn(&str)>,
    pub on_rename_group: FolderNameAction,
    pub on_archive_group: Rc<dyn Fn(&str)>,
    pub on_delete_group: Rc<dyn Fn(&str)>,
    pub on_set_group_members: CreateGroupAction,
    pub on_set_group_pinned: SessionToggle,
    pub on_set_group_auto_continue: SessionToggle,
    pub on_create_group: CreateGroupAction,
    pub move_open: Signal<Option<String>>,
    pub on_open_move: Action,
    pub on_close_move: Action,
    pub on_move_session: MoveSessionAction,
    pub on_toggle_pin: Rc<dyn Fn(&str)>,

    pub timeline: Signal<Vec<TimelineEntry>>,
    pub conversation: Signal<ConversationState>,
    pub draft: Signal<String>,
    pub sending: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    /// Whether the transcript has older history, and a read of it is running.
    pub has_older: Signal<bool>,
    pub loading_older: Signal<bool>,
    /// Whether cached transcript rows are shown while newer authoritative history is still loading.
    pub timeline_syncing: Signal<bool>,
    /// Where the connection to the runtime stands.
    pub connection: Signal<ConnectionState>,
    /// Why the last connection attempt failed, when it did.
    pub connection_error: Signal<Option<SharedString>>,
    /// Asks the service to reconnect now.
    pub on_retry: Action,
    /// The connected runtime's label, shown in the drawer.
    pub runtime: Signal<Option<SharedString>>,
    /// The permission the Agent waits on, shown above the composer.
    pub pending: Signal<Option<PendingPermission>>,
    /// The question the Agent waits on, shown above the composer.
    pub question: Signal<Option<PendingQuestion>>,
    /// The declarative UI surface the Agent waits on, shown above the composer.
    pub ui_surface: Signal<Option<crate::ui::smart_card::SmartCardModel>>,
    /// An answer to either is in flight.
    pub resolving: Signal<bool>,
    pub on_select: Rc<dyn Fn(&str)>,
    pub on_send: Rc<dyn Fn(&str)>,
    pub on_refresh: Rc<dyn Fn()>,
    pub on_disconnect: Rc<dyn Fn()>,
    pub on_permission: PermissionAction,
    pub on_question: QuestionAction,
    pub on_ui_surface: crate::ui::smart_card::SmartCardAction,
    /// The `/` commands the session offers, filtered by what is typed.
    pub commands: Signal<Vec<CommandEntry>>,
    pub commands_status: Signal<PaletteStatus>,
    pub on_command_query: CommandQuery,
    /// The `@` references the session offers.
    pub mentions: Signal<Vec<CommandEntry>>,
    pub mentions_status: Signal<PaletteStatus>,
    pub on_mention_query: MentionQuery,
    /// The `$` skills the session offers.
    pub skills: Signal<Vec<CommandEntry>>,
    pub skills_status: Signal<PaletteStatus>,
    pub on_skill_query: MentionQuery,
    /// Remembers the suggestion the reader picked, for its command or reference.
    pub on_arm_entry: Rc<dyn Fn(&str)>,
    /// Files and photos waiting to be sent with the message.
    pub attachments: Signal<Vec<AttachmentItem>>,
    pub on_attach_image: Action,
    pub on_attach_camera: Action,
    pub on_attach_file: Action,
    pub on_remove_attachment: Rc<dyn Fn(&str)>,
    /// Starts a new session in the open session's workspace.
    pub on_new_session: Action,
    pub on_new_project: Action,
    /// Opens the settings sheet over the shell.
    pub on_open_settings: Action,
    /// The runtime the open session runs on, and the choices the runtime offers.
    pub runtime_summary: Signal<Option<RuntimeSummaryView>>,
    pub runtime_options: Signal<Vec<RuntimeOptionView>>,
    pub agent_readiness: Signal<std::collections::BTreeMap<String, AgentReadinessView>>,
    pub runtime_reasoning: Signal<Vec<RuntimeChoiceView>>,
    pub runtime_modes: Signal<Vec<RuntimeChoiceView>>,
    pub runtime_features: Signal<Vec<RuntimeFeatureView>>,
    /// The session's token use, when the runtime reports it.
    pub token_usage: Signal<Option<TokenUsageView>>,
    /// The Agent's current plan and the session's goal.
    pub plan: Signal<Option<PlanView>>,
    pub goal: Signal<Option<GoalView>>,
    /// Active background tasks and subagents running for the open session.
    pub background_tasks: Signal<Vec<BackgroundTaskView>>,
    /// The Agent's predicted next prompt for the open session.
    pub predicted_input: Signal<Option<PredictedInputView>>,
    /// The prompts already sent in this session.
    pub history: Signal<Vec<ComposerHistoryEntry>>,
    pub history_open: Signal<bool>,
    /// Prompts written ahead of a running turn.
    pub queued: Signal<Vec<QueuedMessageView>>,
    pub queue_paused: Signal<bool>,
    pub queue_manual: Signal<bool>,
    pub on_toggle_queue_manual: Action,
    /// The sequence of the latest user message that can be edited, and whether
    /// the composer is replacing it.
    pub editable_sequence: Signal<i64>,
    pub editing: Signal<bool>,
    pub on_edit_message: EditMessage,
    pub on_cancel_edit: Action,
    pub on_replace_message: Rc<dyn Fn(&str)>,

    pub on_send_queued: Rc<dyn Fn(u64)>,
    pub on_remove_queued: Rc<dyn Fn(u64)>,
    pub on_move_queued: Rc<dyn Fn(u64, isize)>,
    pub on_edit_queued: Rc<dyn Fn(u64, String)>,
    pub on_schedule_queued: Rc<dyn Fn(u64, Option<u64>)>,
    /// The scheduled-send menu and the prompt waiting on it.
    pub schedule_open: Signal<bool>,
    pub scheduled: Signal<bool>,
    pub on_open_schedule: Action,
    pub on_close_schedule: Action,
    pub on_schedule: Rc<dyn Fn(u64)>,
    pub on_cancel_schedule: Action,
    pub on_clear_queue: Action,
    pub on_toggle_queue_paused: Action,
    pub on_open_history: Action,
    pub on_close_history: Action,
    pub on_recall_history: Rc<dyn Fn(&str)>,

    pub on_goal_control: Rc<dyn Fn(GoalControl)>,
    pub runtime_open: Signal<bool>,
    pub runtime_busy: Signal<bool>,
    pub on_open_runtime: Action,
    pub on_close_runtime: Action,
    pub on_choose_runtime: Rc<dyn Fn(&str)>,
    pub on_choose_reasoning: Rc<dyn Fn(&str)>,
    pub on_choose_mode: Rc<dyn Fn(&str)>,
    pub on_choose_feature: ChooseFeature,
    /// Opens or closes one turn's working rows.
    pub on_toggle_turn: Rc<dyn Fn(&str)>,
    pub on_reveal_row: RevealRow,
    /// Opens a row's full detail, by row id and sequence.
    pub on_toggle_detail: ToggleDetail,
    /// Explicitly retries hydrating an activity row's viewed-image preview.
    pub on_retry_activity_image: ToggleDetail,
    /// Whether the conversation find bar is open.
    pub find_open: Signal<bool>,
    pub on_toggle_find: Action,
    /// Whether the last turn needs an explicit continue, and the action for it.
    pub needs_continue: Signal<bool>,
    pub on_continue_turn: Action,
    /// Whether the optional conversation chrome is shown.
    pub show_token_usage: Signal<bool>,
    pub show_plan_goal: Signal<bool>,
    pub show_generation_status: Signal<bool>,
    pub show_reasoning: Signal<bool>,
    /// Whether a paused turn continues on its own.
    pub auto_continue: Signal<bool>,
    pub on_toggle_auto_continue: Action,
    pub team_open: Signal<bool>,
    pub team_tasks: Signal<Vec<crate::screens::team::TeamTaskView>>,
    pub team_busy: Signal<bool>,
    pub team_error: Signal<Option<SharedString>>,
    pub on_open_team: Action,
    pub on_close_team: Action,
    pub on_refresh_team: Action,
    pub on_accept_team: Rc<dyn Fn(&str)>,
    pub on_cancel_team: Rc<dyn Fn(&str)>,
    pub on_interrupt_team: Rc<dyn Fn(&str)>,
    /// Reads the page above the transcript.
    pub on_load_older: Action,
    /// Forks the conversation through a row's sequence.
    pub on_fork: Rc<dyn Fn(i64)>,
    /// Native terminal Agent session shown directly on the main session page.
    pub session_terminal: SessionTerminalHost,
    /// The workbench terminal surface, managing independent workspace shells.
    pub terminal_open: Signal<bool>,
    pub terminal_visible: Signal<bool>,
    pub terminal_title: Signal<Option<SharedString>>,
    pub terminal_error: Signal<Option<SharedString>>,
    pub terminal_ref: ComponentRef<crate::screens::terminal::Terminal>,
    pub on_open_terminal: Action,
    pub on_terminal_data: TerminalInput,
    pub on_terminal_resize: Rc<dyn Fn(u32, u32)>,
    pub on_terminal_title: Rc<dyn Fn(&str)>,
    pub terminal_choices: Signal<Vec<crate::screens::terminal::TerminalChoice>>,
    pub terminal_id: Signal<Option<String>>,
    pub terminal_busy: Signal<bool>,
    pub terminal_output_revision: Signal<u64>,
    pub on_retry_terminal: Action,
    pub on_kill_terminal: Rc<dyn Fn(&str)>,
    pub on_select_terminal: Rc<dyn Fn(&str)>,
    pub on_new_terminal: Action,
    /// Stops the active session's turn.
    pub on_interrupt: Action,
    /// Opens the runtime switcher over the live session.
    pub on_switch_runtime: Action,
    /// The files surface, when it is open over the shell.
    pub files_open: Signal<bool>,
    pub files_entries: Signal<Vec<crate::screens::files::FileEntry>>,
    pub files_search: Signal<Vec<crate::screens::files::FileSearchRow>>,
    pub files_searching: Signal<bool>,
    pub files_path: Signal<Option<String>>,
    pub on_search_files: crate::screens::files::FileSearch,
    pub files_preview: Signal<Option<crate::screens::files::FilePreview>>,
    pub files_error: Signal<Option<SharedString>>,
    pub on_open_files: Action,
    pub on_refresh_files: Action,
    pub on_collapse_files: Action,
    pub on_open_dir: OpenPath,
    pub on_open_file: crate::screens::files::OpenFile,
    pub on_files_back: Action,
    /// Whether a new session is being written on the conversation page, and
    /// what it can be started with.
    pub new_session_open: Signal<bool>,
    /// Active mode of the unified creation screen (`Session`, `Bot`, or `Group`).
    pub new_creation_mode: Signal<NewSessionMode>,
    /// Optional mobile-native New Bot creator bindings.
    pub new_bot: Option<NewBotHost>,
    /// Optional mobile-native New Bot Group Chat creator bindings.
    pub new_bot_room: Option<NewBotRoomHost>,
    pub new_workspaces: Signal<Vec<WorkspaceChoice>>,
    pub new_workspace: Signal<Option<String>>,
    pub new_filing_choices: Signal<Vec<NewSessionFilingChoice>>,
    pub new_filing_target: Signal<Option<NewSessionFilingTarget>>,
    pub new_runtime: RuntimePickerHost,
    pub new_busy: Signal<bool>,
    pub new_error: Signal<Option<SharedString>>,
    pub on_create_session: Action,
    pub new_worktree_branch: Signal<String>,
    pub new_base_ref: Signal<String>,
    pub new_title: Signal<String>,
    pub new_prompt: Signal<String>,
    pub new_attachments: Signal<Vec<AttachmentItem>>,
    pub on_create_temporary_session: Action,
    pub project_browser: ProjectBrowserHost,
    pub on_attach_new_image: Action,
    pub on_attach_new_file: Action,
    pub on_remove_new_attachment: Rc<dyn Fn(&str)>,
    /// The message attachment whose preview is open.
    pub attachment_preview: Signal<Option<AttachmentItem>>,
    pub on_open_attachment: OpenAttachment,
    pub on_close_attachment: Action,
    pub on_create_worktree_session: Action,
    pub on_close_new_session: Action,
    /// The id of the session whose actions are open, if any.
    pub session_actions: Signal<Option<String>>,
    /// The title being edited in that sheet.
    pub session_rename: Signal<String>,
    pub session_busy: Signal<bool>,
    /// Sessions whose automatic continuation the reader suspended. The row
    /// menu lifts a suspension; only the badge used to read it.
    pub auto_continue_paused: Signal<Vec<String>>,
    /// The messages the holder is waiting to send later, by session.
    pub scheduled_sends: Signal<Vec<ScheduledSendView>>,
    pub on_resume_auto_continue: Rc<dyn Fn(&str)>,
    pub on_cancel_scheduled_send: CancelScheduledAction,
    /// Moves a held send to `seconds` from now, the other half of the same
    /// deadline the schedule menu asks about.
    pub on_reschedule_scheduled_send: RescheduleScheduledAction,
    pub on_set_folder_auto_archive: FolderArchiveAction,
    pub on_toggle_project_new_session_location: Rc<dyn Fn(&str)>,
    pub on_remove_project: Rc<dyn Fn(&str)>,
    pub on_session_menu: SessionMenu,
    pub on_pin_sessions: BatchAction,
    pub on_fork_sessions: BatchAction,
    pub on_archive_sessions: BatchAction,
    pub on_delete_sessions: BatchAction,
    pub on_close_session_actions: Action,
    pub on_rename_session: Action,
    pub on_archive_session: Action,
    pub on_delete_session: Action,
    /// The Git surface, when it is open over the shell.
    pub git_open: Signal<bool>,
    pub git_branch: Signal<Option<SharedString>>,
    pub git_totals: Signal<(u32, u32)>,
    pub git_changes: Signal<Vec<crate::screens::git::GitChangeRow>>,
    pub git_diff: Signal<Option<crate::screens::git::GitDiffPreview>>,
    pub git_error: Signal<Option<SharedString>>,
    pub on_open_git: Action,
    pub on_open_git_diff: OpenDiff,
    pub on_stage_git: OpenPath,
    pub on_unstage_git: OpenPath,
    pub git_selected: Signal<Vec<String>>,
    pub on_toggle_git_selection: OpenPath,
    pub on_toggle_git_directory: BatchAction,
    pub on_toggle_git_directories: Action,
    pub on_revert_git_selection: BatchAction,
    pub git_message: Signal<String>,
    pub git_committing: Signal<bool>,
    pub git_amend: Signal<bool>,
    pub git_push_after: Signal<bool>,
    pub git_remote_busy: Signal<Option<crate::screens::git::GitRemoteActivity>>,
    pub git_remote_sync_prompt: Signal<Option<crate::screens::git::GitRemoteSyncPrompt>>,
    pub git_branches: Signal<Vec<crate::screens::git::BranchRow>>,
    pub git_branch_menu: Signal<bool>,
    pub on_open_git_branches: Action,
    pub on_close_git_branches: Action,
    pub on_select_git_branch: Rc<dyn Fn(&str)>,
    pub worktrees: Signal<Vec<crate::screens::git::WorktreeRow>>,
    pub worktree_menu: Signal<bool>,
    pub worktree_operations: Signal<Vec<crate::screens::git::WorktreeOperationRow>>,
    pub worktree_busy: Signal<bool>,
    pub worktree_error: Signal<Option<SharedString>>,
    pub on_open_worktrees: Action,
    pub on_close_worktrees: Action,
    pub on_archive_worktree: Rc<dyn Fn(&str)>,
    pub on_merge_worktree: Rc<dyn Fn(&str)>,
    pub on_discard_worktree: Rc<dyn Fn(&str)>,
    pub on_continue_worktree: Rc<dyn Fn(&str)>,
    pub on_abort_worktree: Rc<dyn Fn(&str)>,
    pub on_resolve_worktree: crate::screens::git::ResolveWorktree,
    pub on_restore_worktree: Rc<dyn Fn(&str)>,
    pub on_toggle_git_amend: Action,
    pub on_toggle_git_push_after: Action,
    /// Reads the branch sync counts and the change list as the workbench
    /// opens, so the Changes tab shows them before it is pressed.
    pub on_prime_git: Action,
    pub on_git_push: Action,
    pub on_git_pull: Action,
    pub on_git_pull_with_strategy: Rc<dyn Fn(crate::screens::git::GitPullStrategyKind)>,
    pub on_git_pull_and_push: Rc<dyn Fn(crate::screens::git::GitPullStrategyKind)>,
    pub on_dismiss_git_remote_sync_prompt: Action,
    pub on_git_fetch: Action,
    pub git_history: Signal<Vec<crate::screens::git::CommitRow>>,
    pub git_show_history: Signal<bool>,
    /// Whether the history has more pages, and a page is being read.
    pub git_history_more: Signal<bool>,
    pub git_history_loading: Signal<bool>,
    /// The commit search, run against the whole history rather than the page.
    pub git_history_query: Signal<String>,
    pub git_commit_detail: Signal<Option<crate::screens::git::CommitDetailPreview>>,
    pub on_commit_git: Action,
    pub on_toggle_git_history: Action,
    /// Reads the next page of the history, and searches all of it.
    pub on_load_more_git_history: Action,
    pub on_search_git_history: Rc<dyn Fn(&str)>,
    pub on_open_git_commit: OpenPath,
    pub on_revert_git: OpenPath,
    pub on_git_back: Action,
    pub on_refresh_git: Action,
    /// Optional Android virtual-screen active control banner state & actions.
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    pub phone_control: Option<PhoneControlBannerHost>,
    /// Optional contextual banner and sidebar attention dot for missing OS notification / live update permissions.
    pub notification_setup: Option<NotificationSetupBannerHost>,
    /// Optional hold-to-talk voice input host state & actions.
    pub voice: Option<VoiceComposerHost>,
    /// Persistent Vibex Bot host bindings (sidebar list, chat banner, activity, and Needs you inbox).
    pub bot: BotSessionHost,
    /// Native mobile Repo Hub (Forge) host bindings and compact Changes branch PR/CI card.
    pub forge: crate::screens::forge::ForgeHost,
    /// Native mobile Config Center host bindings.
    pub management: crate::screens::management::ManagementHost,
    /// Native mobile Usage Statistics host bindings.
    pub usage: crate::screens::usage::UsageHost,
    /// Native mobile Workflows host bindings.
    pub workflow: crate::screens::workflow::WorkflowHost,
}

/// Contextual session banner & sidebar settings badge for missing OS
/// notification, Fluid Cloud / Live Updates, or background sync permissions.
#[derive(Clone)]
pub struct NotificationSetupBannerHost {
    /// Whether the single-line contextual banner is currently visible.
    pub banner_visible: Signal<bool>,
    /// True when base OS notifications themselves are blocked (vs only Fluid Cloud / background sync).
    pub missing_base_notifications: Signal<bool>,
    /// True when the device supports Android 16+ promoted Live Updates / Fluid Cloud capsules.
    pub supports_promoted: Signal<bool>,
    /// Whether the sidebar Settings gear button shows a subtle amber attention dot.
    pub settings_badge: Signal<bool>,
    pub on_open_setup: Action,
    pub on_dismiss_banner: Action,
}

/// Active Android virtual-screen banner controls rendered below the session top bar.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[derive(Clone)]
pub struct PhoneControlBannerHost {
    pub state: Signal<crate::screens::settings::PhoneControlUiState>,
    pub on_open_overlay: Action,
    pub on_stop_ai: Action,
    /// Returns control to the Agent after the user finished a handoff step.
    pub on_return_to_ai: Action,
}

/// Host bindings for hold-to-talk voice input in the composer.
#[derive(Clone)]
pub struct VoiceComposerHost {
    pub available: Signal<bool>,
    pub listening: Signal<bool>,
    pub transcribing: Signal<bool>,
    pub partial: Signal<String>,
    pub recording_ms: Signal<u64>,
    pub level: Signal<u8>,
    pub on_start: Action,
    /// Stops recognition; when `true`, submits the transcript immediately.
    pub on_stop: Rc<dyn Fn(bool)>,
    pub on_cancel: Action,
}

/// Host bindings for persistent Vibex Bot surfaces inside the mobile session shell:
/// sidebar `Bots` section, active Bot chat banner, `Bot activity` sheet,
/// and global `Needs you` inbox sheet.
#[derive(Clone)]
pub struct BotSessionHost {
    pub feature_enabled: Signal<bool>,
    pub overview_loading: Signal<bool>,
    pub sidebar_bots: Signal<Vec<crate::screens::bot_chat::BotSidebarRowView>>,
    pub sidebar_rooms: Signal<Vec<crate::screens::bot_room::BotRoomSidebarRowView>>,
    pub pinned_keys: Signal<Vec<String>>,
    pub on_toggle_pin: Rc<dyn Fn(&str)>,
    pub on_set_bot_tag: crate::screens::bot_chat::BotTagSetCallback,
    pub custom_groups: Signal<Vec<crate::screens::bot_chat::BotCustomGroupView>>,
    pub bot_group_assignments: Signal<std::collections::BTreeMap<String, String>>,
    pub on_create_bot_group: Rc<dyn Fn(&str)>,
    pub on_rename_bot_group: crate::screens::bot_chat::BotGroupRenameCallback,
    pub on_delete_bot_group: Rc<dyn Fn(&str)>,
    pub on_set_bot_group_collapsed: crate::screens::bot_chat::BotGroupCollapseCallback,
    pub on_move_bot_group: crate::screens::bot_chat::BotGroupMoveCallback,
    pub on_assign_bot_group: crate::screens::bot_chat::BotGroupAssignCallback,
    pub needs_you_count: Signal<usize>,
    pub sidebar_collapsed: Signal<bool>,
    pub on_toggle_sidebar_collapsed: Action,
    pub projects_collapsed: Signal<bool>,
    pub on_toggle_projects_collapsed: Action,
    pub expanded_bot_ids: Signal<std::collections::BTreeSet<String>>,
    pub on_set_bot_topics_expanded: crate::screens::bot_chat::BotTopicsExpandCallback,
    pub render_avatar: Option<crate::screens::bot_chat::BotAvatarRenderer>,
    pub on_select_bot: Rc<dyn Fn(&str)>,
    pub on_select_room: Rc<dyn Fn(&str)>,
    pub on_reorder_bot: crate::screens::bot_chat::BotReorderCallback,
    pub on_open_needs_you: Action,
    pub chat: crate::screens::bot_chat::BotChatBannerHost,
    pub room: crate::screens::bot_room::BotRoomHost,
    pub peer_direct: crate::screens::bot_chat::PeerDirectChatHost,
    pub activity: crate::screens::bot_activity::BotActivityHost,
    pub needs_you_inbox: crate::screens::needs_you_inbox::NeedsYouInboxHost,
}

impl BotSessionHost {
    /// Inert placeholder host used in headless tests or before Bot state connects.
    pub fn inert() -> Self {
        let noop: Action = Rc::new(|| {});
        let noop_str: Rc<dyn Fn(&str)> = Rc::new(|_| {});
        let noop_bool: Rc<dyn Fn(bool)> = Rc::new(|_| {});
        let noop_str_bool: crate::screens::bot_chat::BotPauseCallback = Rc::new(|_, _| {});
        let noop_str_str: crate::screens::bot_chat::BotOfferAcceptCallback = Rc::new(|_, _| {});
        let noop_create_topic: crate::screens::bot_chat::BotCreateTopicCallback =
            Rc::new(|_, _| {});
        let noop_rename_topic: crate::screens::bot_chat::BotRenameTopicCallback =
            Rc::new(|_, _, _| {});
        let noop_archive_topic: crate::screens::bot_chat::BotArchiveTopicCallback =
            Rc::new(|_, _, _| {});
        let noop_reorder: crate::screens::bot_chat::BotReorderCallback = Rc::new(|_, _| {});
        let sidebar_collapsed = signal(false);
        let projects_collapsed = signal(false);
        let expanded_bot_ids = signal(std::collections::BTreeSet::new());
        let pinned_keys: Signal<Vec<String>> = signal(Vec::new());
        let custom_groups: Signal<Vec<crate::screens::bot_chat::BotCustomGroupView>> =
            signal(Vec::new());
        let bot_group_assignments: Signal<std::collections::BTreeMap<String, String>> =
            signal(std::collections::BTreeMap::new());
        let sidebar_bots: Signal<Vec<crate::screens::bot_chat::BotSidebarRowView>> =
            signal(Vec::new());
        let next_group_seq = Rc::new(std::cell::Cell::new(1usize));
        Self {
            feature_enabled: signal(false),
            overview_loading: signal(false),
            sidebar_bots,
            sidebar_rooms: signal(Vec::new()),
            pinned_keys,
            on_toggle_pin: Rc::new(move |key: &str| {
                pinned_keys.update(|keys| {
                    if let Some(pos) = keys.iter().position(|existing| existing == key) {
                        keys.remove(pos);
                    } else {
                        keys.push(key.to_owned());
                    }
                });
            }),
            on_set_bot_tag: Rc::new(move |bot_id: &str, tag: Option<&str>| {
                let clean = tag
                    .map(|t| t.trim().chars().take(24).collect::<String>())
                    .filter(|t| !t.is_empty());
                sidebar_bots.update(|list| {
                    if let Some(bot) = list.iter_mut().find(|item| item.bot_id == bot_id) {
                        bot.tag = clean.clone();
                    }
                });
            }),
            custom_groups,
            bot_group_assignments,
            on_create_bot_group: {
                let next_group_seq = next_group_seq.clone();
                Rc::new(move |name: &str| {
                    let trimmed: String = name.trim().chars().take(48).collect();
                    if trimmed.is_empty() {
                        return;
                    }
                    let seq = next_group_seq.get();
                    next_group_seq.set(seq + 1);
                    custom_groups.update(|groups| {
                        groups.push(crate::screens::bot_chat::BotCustomGroupView {
                            id: format!("grp-local-{seq}"),
                            name: trimmed.clone(),
                            collapsed: false,
                        });
                    });
                })
            },
            on_rename_bot_group: Rc::new(move |group_id: &str, name: &str| {
                let trimmed: String = name.trim().chars().take(48).collect();
                if trimmed.is_empty() {
                    return;
                }
                custom_groups.update(|groups| {
                    if let Some(group) = groups.iter_mut().find(|g| g.id == group_id) {
                        group.name = trimmed.clone();
                    }
                });
            }),
            on_delete_bot_group: Rc::new(move |group_id: &str| {
                custom_groups.update(|groups| groups.retain(|g| g.id != group_id));
                bot_group_assignments.update(|map| map.retain(|_, gid| gid != group_id));
            }),
            on_set_bot_group_collapsed: Rc::new(move |group_id: &str, collapsed: bool| {
                custom_groups.update(|groups| {
                    if let Some(group) = groups.iter_mut().find(|g| g.id == group_id) {
                        group.collapsed = collapsed;
                    }
                });
            }),
            on_move_bot_group: Rc::new(move |group_id: &str, delta: i32| {
                custom_groups.update(|groups| {
                    let Some(idx) = groups.iter().position(|g| g.id == group_id) else {
                        return;
                    };
                    let target = if delta < 0 {
                        idx.checked_sub(1)
                    } else if delta > 0 && idx + 1 < groups.len() {
                        Some(idx + 1)
                    } else {
                        None
                    };
                    if let Some(next_idx) = target {
                        groups.swap(idx, next_idx);
                    }
                });
            }),
            on_assign_bot_group: Rc::new(move |bot_id: &str, group_id: Option<&str>| {
                bot_group_assignments.update(|map| {
                    if let Some(gid) = group_id {
                        map.insert(bot_id.to_owned(), gid.to_owned());
                    } else {
                        map.remove(bot_id);
                    }
                });
            }),
            needs_you_count: signal(0),
            sidebar_collapsed,
            on_toggle_sidebar_collapsed: Rc::new(move || {
                sidebar_collapsed.set(!sidebar_collapsed.get_untracked());
            }),
            projects_collapsed,
            on_toggle_projects_collapsed: Rc::new(move || {
                let next = !projects_collapsed.get_untracked();
                projects_collapsed.set(next);
                if next {
                    sidebar_collapsed.set(false);
                }
            }),
            expanded_bot_ids,
            on_set_bot_topics_expanded: Rc::new(move |bot_id: &str, expanded: bool| {
                expanded_bot_ids.update(|set| {
                    if expanded {
                        set.insert(bot_id.to_owned());
                    } else {
                        set.remove(bot_id);
                    }
                });
            }),
            render_avatar: None,
            on_select_bot: noop_str.clone(),
            on_select_room: noop_str.clone(),
            on_reorder_bot: noop_reorder,
            on_open_needs_you: noop.clone(),
            chat: crate::screens::bot_chat::BotChatBannerHost {
                banner: signal(None),
                turn_activity: signal(None),
                busy: signal(false),
                topics_error: signal(None),
                render_avatar: None,
                on_start_fresh: noop_str.clone(),
                on_toggle_pause: noop_str_bool.clone(),
                on_open_activity: noop_str.clone(),
                on_open_needs_you: noop.clone(),
                on_accept_offer: noop_str_str.clone(),
                on_select_topic: noop_str_str.clone(),
                on_create_topic: noop_create_topic,
                on_rename_topic: noop_rename_topic,
                on_archive_topic: noop_archive_topic,
                on_delete_topic: noop_str_str,
            },
            room: crate::screens::bot_room::BotRoomHost::inert(),
            peer_direct: crate::screens::bot_chat::PeerDirectChatHost::inert(),
            activity: crate::screens::bot_activity::BotActivityHost {
                open: signal(false),
                bot_id: signal(SharedString::from("")),
                bot_name: signal(SharedString::from("")),
                avatar_svg: signal(None),
                expression_label: signal(SharedString::from("")),
                description: signal(SharedString::from("")),
                is_paused: signal(false),
                authority_host_label: signal(SharedString::from("")),
                is_headless_server: signal(false),
                runtime_summary: signal(SharedString::from("")),
                autonomy_label: signal(SharedString::from("")),
                reply_style_label: signal(SharedString::from("")),
                execution_policy_label: signal(SharedString::from("")),
                routines: signal(Vec::new()),
                waits: signal(Vec::new()),
                authorized_projects: signal(Vec::new()),
                managed_sessions: signal(Vec::new()),
                needs_you: signal(Vec::new()),
                today: signal(Default::default()),
                today_collapsed: signal(false),
                workers: signal(Vec::new()),
                items: signal(Vec::new()),
                suggestions: signal(Vec::new()),
                rooms: signal(Vec::new()),
                dream: signal(Default::default()),
                memory: signal(Default::default()),
                busy: signal(false),
                error: signal(None),
                render_avatar: None,
                on_refresh: noop.clone(),
                on_toggle_pause: noop_str_bool.clone(),
                on_start_fresh: noop_str.clone(),
                on_open_worker_session: noop_str.clone(),
                on_open_worker_diff: noop_str.clone(),
                on_open_room: noop_str.clone(),
                on_dismiss_item: noop_str.clone(),
                on_cancel_wait: noop_str.clone(),
                on_start_suggestion: noop_str.clone(),
                on_dismiss_suggestion: noop_str.clone(),
                on_toggle_look_around: noop_bool,
                on_forget_memory: noop_str.clone(),
                on_toggle_project_auth: noop_str_bool,
                on_resume_managed_session: noop_str.clone(),
                on_release_managed_session: noop_str.clone(),
                on_open_needs_you_session: noop_str.clone(),
                on_approve_needs_you: noop_str.clone(),
                on_snooze_needs_you: noop_str.clone(),
                on_snooze_needs_you_until: None,
                on_dismiss_needs_you: noop_str.clone(),
                on_close: noop.clone(),
            },
            needs_you_inbox: crate::screens::needs_you_inbox::NeedsYouInboxHost {
                open: signal(false),
                items: signal(Vec::new()),
                busy: signal(false),
                error: signal(None),
                on_refresh: noop.clone(),
                on_open: noop_str.clone(),
                on_approve: noop_str.clone(),
                on_reply_option: None,
                on_resolve_peer: None,
                on_snooze: noop_str.clone(),
                on_snooze_until: None,
                on_dismiss: noop_str,
                on_close: noop,
            },
        }
    }
}

/// Release action determined by how far the finger slid upward while holding
/// the composer microphone button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceGestureZone {
    /// Finger stayed near the mic button: release fills the draft box.
    FillDraft,
    /// Finger slid up past the send threshold: release sends immediately.
    Send,
    /// Finger slid further up into the cancel zone: release discards audio.
    Cancel,
}

const VOICE_SEND_UP_THRESHOLD: f32 = 56.0;
const VOICE_CANCEL_UP_THRESHOLD: f32 = 132.0;

/// Classifies upward vertical drag distance (`up_dy = -delta_y`) into a voice
/// gesture release action.
pub fn classify_voice_gesture(up_dy: f32) -> VoiceGestureZone {
    if up_dy >= VOICE_CANCEL_UP_THRESHOLD {
        VoiceGestureZone::Cancel
    } else if up_dy >= VOICE_SEND_UP_THRESHOLD {
        VoiceGestureZone::Send
    } else {
        VoiceGestureZone::FillDraft
    }
}

/// The session shell, or the terminal or files surface over it.
///
/// A connection that is not up yet (or came back down) shows the connecting
/// page while there is no transcript to hold on to; once a transcript exists,
/// the shell stays and a banner says the connection is being restored.
/// Grace window before showing the yellow "Reconnecting..." strip over an
/// already-rendered workspace shell, keeping fast sub-second cold-start
/// handshakes and foreground/network reconnects visually seamless without
/// shifting the transcript layout.
const CONNECTING_BANNER_GRACE_MS: u64 = 1_200;

pub fn session(host: SessionHost) -> impl IntoElement {
    let connection = host.connection;
    let timeline = host.timeline;
    let sessions = host.sessions;
    let sidebar_bots = host.bot.sidebar_bots;
    let sidebar_rooms = host.bot.sidebar_rooms;
    let bot_active_room = host.bot.room.active_room;
    let bot_active_peer_direct = host.bot.peer_direct.active_peer;
    let error = host.connection_error;
    let on_retry = host.on_retry.clone();
    let on_switch_runtime = host.on_switch_runtime.clone();
    let on_disconnect = host.on_disconnect.clone();
    let on_open_settings = host.on_open_settings.clone();
    let shell_host = host.clone();
    let established = signal(false);
    effect(move || {
        if connection.get() == ConnectionState::Online {
            established.set(true);
        }
    });
    let has_cached_shell = computed(move || {
        !sessions.with(Vec::is_empty)
            || !sidebar_bots.with(Vec::is_empty)
            || !sidebar_rooms.with(Vec::is_empty)
            || bot_active_room.with(Option::is_some)
            || bot_active_peer_direct.with(Option::is_some)
    });
    view().flex_1().bg(theme::block_page_adaptive()).child(
        when(
            move || {
                let state = connection.get();
                !established.get()
                    && state != ConnectionState::Online
                    && timeline.with(Vec::is_empty)
                    && bot_active_room.with(Option::is_none)
                    && bot_active_peer_direct.with(Option::is_none)
                    && (state == ConnectionState::Offline || !has_cached_shell.get())
            },
            move || {
                connecting_screen::connecting(connecting_screen::ConnectingHost {
                    state: connection,
                    error,
                    on_retry: on_retry.clone(),
                    on_switch_runtime: on_switch_runtime.clone(),
                    on_disconnect: on_disconnect.clone(),
                    on_open_settings: on_open_settings.clone(),
                })
            },
        )
        .otherwise(move || surfaces(shell_host.clone())),
    )
}

fn surfaces(host: SessionHost) -> impl IntoElement {
    let pager = Pager::new();
    let overlays = Overlays {
        menu: signal(None),
        rename: signal(false),
        reschedule: signal(None),
        bot_topics: signal(None),
        bot_turn_activity_open: signal(false),
        bot_topic_rename: signal(None),
        bot_topic_rename_draft: signal(String::new()),
        bot_room_rename: signal(None),
        bot_room_rename_draft: signal(String::new()),
        bot_group_create_open: signal(false),
        bot_group_create_draft: signal(String::new()),
        bot_group_rename: signal(None),
        bot_group_rename_draft: signal(String::new()),
        bot_group_members: signal(None),
        bot_assign_group: signal(None),
        bot_tag_edit: signal(None),
        bot_tag_draft: signal(String::new()),
    };
    let initial_tab = if host.git_open.get_untracked() {
        Some(WorkbenchTab::Changes)
    } else if host.terminal_open.get_untracked() {
        Some(WorkbenchTab::Terminal)
    } else if host.files_open.get_untracked() {
        Some(WorkbenchTab::Files)
    } else {
        None
    };
    let tab = signal(initial_tab.unwrap_or_default());
    let terminal_find = signal(false);
    let session_terminal_find = signal(false);
    if initial_tab.is_some() {
        pager.show_initial(ShellPage::Workbench);
    }
    let rail_host = host.clone();
    let creating = host.new_session_open;
    // A raised menu is the first thing the back key puts away, followed by Bot sheets.
    let bot_activity_open = host.bot.activity.open;
    let bot_activity_close = host.bot.activity.on_close.clone();
    let bot_inbox_open = host.bot.needs_you_inbox.open;
    let bot_inbox_close = host.bot.needs_you_inbox.on_close.clone();
    let bot_room_settings_open = host.bot.room.settings_open;
    pager.on_pre_back(move || {
        if menu::dismiss(overlays.menu) {
            return true;
        }
        if overlays.bot_room_rename.with_untracked(Option::is_some) {
            overlays.bot_room_rename.set(None);
            dismiss_keyboard();
            return true;
        }
        if overlays.bot_group_create_open.get_untracked() {
            overlays.bot_group_create_open.set(false);
            dismiss_keyboard();
            return true;
        }
        if overlays.bot_group_rename.with_untracked(Option::is_some) {
            overlays.bot_group_rename.set(None);
            dismiss_keyboard();
            return true;
        }
        if overlays.bot_group_members.with_untracked(Option::is_some) {
            overlays.bot_group_members.set(None);
            return true;
        }
        if overlays.bot_assign_group.with_untracked(Option::is_some) {
            overlays.bot_assign_group.set(None);
            return true;
        }
        if overlays.bot_tag_edit.with_untracked(Option::is_some) {
            overlays.bot_tag_edit.set(None);
            dismiss_keyboard();
            return true;
        }
        if overlays.bot_topic_rename.with_untracked(Option::is_some) {
            overlays.bot_topic_rename.set(None);
            dismiss_keyboard();
            return true;
        }
        if overlays.bot_turn_activity_open.get_untracked() {
            overlays.bot_turn_activity_open.set(false);
            return true;
        }
        if overlays.bot_topics.with_untracked(Option::is_some) {
            overlays.bot_topics.set(None);
            return true;
        }
        if bot_room_settings_open.get_untracked() {
            bot_room_settings_open.set(false);
            dismiss_keyboard();
            return true;
        }
        if bot_inbox_open.get_untracked() {
            bot_inbox_open.set(false);
            bot_inbox_close();
            return true;
        }
        if bot_activity_open.get_untracked() {
            bot_activity_open.set(false);
            bot_activity_close();
            return true;
        }
        false
    });
    pager.on_workbench_back({
        let host = host.clone();
        move || {
            if tab.get_untracked() == WorkbenchTab::Terminal && terminal_find.get_untracked() {
                terminal_find.set(false);
                dismiss_keyboard();
                true
            } else {
                tab.get_untracked().back(&host)
            }
        }
    });
    pager.on_back({
        let host = host.clone();
        move || {
            if host.forge.open.get_untracked() {
                dismiss_keyboard();
                if host
                    .forge
                    .detail
                    .with_untracked(|d| !matches!(d, crate::screens::forge::ForgeDetailKind::None))
                {
                    (host.forge.on_back_detail)();
                } else {
                    (host.forge.on_close)();
                    pager.return_from_aux_page();
                }
                true
            } else if host.management.open.get_untracked() {
                dismiss_keyboard();
                (host.management.on_close)();
                pager.return_from_aux_page();
                true
            } else if host.usage.open.get_untracked() {
                dismiss_keyboard();
                (host.usage.on_close)();
                pager.return_from_aux_page();
                true
            } else if host.workflow.open.get_untracked() {
                dismiss_keyboard();
                (host.workflow.on_close)();
                pager.return_from_aux_page();
                true
            } else if creating.get_untracked() {
                // Backing out of a session being written puts its Agent settings
                // sheet away first, then returns to the open session.
                dismiss_keyboard();
                if host.new_runtime.open.get_untracked() {
                    (host.new_runtime.on_close)();
                } else {
                    (host.on_close_new_session)();
                }
                true
            } else if session_terminal_find.get_untracked() {
                session_terminal_find.set(false);
                dismiss_keyboard();
                true
            } else if host.find_open.get_untracked() {
                (host.on_toggle_find)();
                true
            } else {
                false
            }
        }
    });
    // A session is written (or Repo Hub / Config Center / Usage opened) on the conversation page,
    // whichever page asked for it.
    let forge_open = host.forge.open;
    let management_open = host.management.open;
    let usage_open = host.usage.open;
    let workflow_open = host.workflow.open;
    let bot_room_active = host.bot.room.active_room;
    let bot_peer_direct_active = host.bot.peer_direct.active_peer;
    effect(move || {
        if creating.get()
            || forge_open.get()
            || management_open.get()
            || usage_open.get()
            || workflow_open.get()
            || bot_room_active.with(Option::is_some)
            || bot_peer_direct_active.with(Option::is_some)
        {
            pager.focus_conversation();
        }
    });
    // Bot chats and full-screen auxiliary pages (Repo Hub, Config Center, Usage, Workflows) have no
    // right-side Workbench pane; disabling it in the pager blocks both left-swipe and
    // programmatic opens while active.
    let bot_banner = host.bot.chat.banner;
    let forge_open_for_pager = host.forge.open;
    let management_open_for_pager = host.management.open;
    let usage_open_for_pager = host.usage.open;
    let workflow_open_for_pager = host.workflow.open;
    effect(move || {
        let bot_active = !creating.get()
            && (bot_banner.with(Option::is_some) || bot_peer_direct_active.with(Option::is_some));
        let overlay_active = forge_open_for_pager.get()
            || management_open_for_pager.get()
            || usage_open_for_pager.get()
            || workflow_open_for_pager.get();
        pager.set_workbench_enabled(!bot_active && !overlay_active);
    });
    let active = host.active;
    let session = active_session(&host);
    let session_terminal_visible = host.session_terminal.visible;
    cleanup(move || {
        session_terminal_visible.try_set(false);
    });
    effect(move || {
        let is_terminal =
            session.with(|session| session.as_ref().is_some_and(|session| session.terminal));
        let open = pager.home_visible()
            && !creating.get()
            && !forge_open.get()
            && !management_open.get()
            && !usage_open.get()
            && !workflow_open.get()
            && is_terminal;
        session_terminal_visible.set(open);
        if !open {
            session_terminal_find.set(false);
        }
    });
    let previous = stored(None::<String>);
    effect(move || {
        let current = active.get();
        let prior = previous.replace(current.clone());
        if prior != current {
            session_terminal_find.set(false);
            if prior.is_some() {
                pager.focus_conversation();
            }
        }
    });
    // Hardware keyboard workspace shortcuts (iPadOS Magic Keyboard / Android keyboard).
    // `When::Auto` fires unless a focused text input claims the keystroke itself.
    on_key_with("mod+b", KeyOptions::default(), move |_| {
        pager.toggle_sessions();
    });
    on_key_with("mod+j", KeyOptions::default(), move |_| {
        pager.toggle_workbench();
    });
    on_key_with("mod+shift+b", KeyOptions::default(), move |_| {
        pager.toggle_workbench();
    });
    {
        let on_new_session = host.on_new_session.clone();
        let on_close_forge = host.forge.on_close.clone();
        let on_close_management = host.management.on_close.clone();
        let on_close_usage = host.usage.on_close.clone();
        let on_close_workflow = host.workflow.on_close.clone();
        on_key_with("mod+n", KeyOptions::default(), move |_| {
            dismiss_keyboard();
            if forge_open.get_untracked() {
                on_close_forge();
            }
            if management_open.get_untracked() {
                on_close_management();
            }
            if usage_open.get_untracked() {
                on_close_usage();
            }
            if workflow_open.get_untracked() {
                on_close_workflow();
            }
            on_new_session();
            pager.focus_conversation();
        });
    }
    {
        let on_toggle_find = host.on_toggle_find.clone();
        on_key_with("mod+f", KeyOptions::default(), move |_| {
            if pager.workbench_visible_untracked() && tab.get_untracked() == WorkbenchTab::Terminal
            {
                terminal_find.update(|open| *open = !*open);
            } else if session_terminal_visible.get_untracked() {
                session_terminal_find.update(|open| *open = !*open);
            } else if !creating.get_untracked()
                && !forge_open.get_untracked()
                && !management_open.get_untracked()
                && !usage_open.get_untracked()
                && bot_room_active.with_untracked(Option::is_none)
                && bot_peer_direct_active.with_untracked(Option::is_none)
            {
                on_toggle_find();
            }
        });
    }
    for (shortcut, target_tab) in [
        ("mod+1", WorkbenchTab::Files),
        ("mod+2", WorkbenchTab::Changes),
        ("mod+3", WorkbenchTab::Terminal),
    ] {
        on_key_with(shortcut, KeyOptions::default(), move |_| {
            if !creating.get_untracked()
                && !forge_open.get_untracked()
                && !management_open.get_untracked()
                && !usage_open.get_untracked()
                && bot_banner.with_untracked(Option::is_none)
            {
                tab.set(target_tab);
                pager.open(ShellPage::Workbench);
            }
        });
    }
    let drawer_host = host.clone();
    view()
        .flex_1()
        .min_h(px(0.0))
        .relative()
        .child(pager::pager(
            pager,
            shell(host.clone(), pager, tab, overlays, session_terminal_find),
            drawer(drawer_host, pager, overlays),
            move || {
                workbench::workbench(pager, tab, terminal_find, rail_host.clone()).into_element()
            },
        ))
        // The sheets a session's commands lead to belong to no one page: a
        // row on the sessions page and the conversation's own header raise
        // the same ones.
        .child(rename_session_sheet(&host, overlays.rename))
        .child(scheduled_send_sheet(
            overlays.reschedule,
            host.on_reschedule_scheduled_send.clone(),
        ))
        .child(move_session_sheet(
            host.move_open,
            host.sidebar_sections,
            host.on_move_session.clone(),
            host.on_close_move.clone(),
        ))
        .child(attachment_preview_sheet(
            host.attachment_preview,
            host.on_close_attachment.clone(),
        ))
        .child(crate::screens::team::team(crate::screens::team::TeamHost {
            open: host.team_open,
            tasks: host.team_tasks,
            busy: host.team_busy,
            error: host.team_error,
            on_refresh: host.on_refresh_team.clone(),
            on_accept: host.on_accept_team.clone(),
            on_cancel: host.on_cancel_team.clone(),
            on_interrupt: host.on_interrupt_team.clone(),
            on_close: host.on_close_team.clone(),
        }))
        .child(crate::screens::bot_activity::bot_activity(
            host.bot.activity.clone(),
        ))
        .child(crate::screens::needs_you_inbox::needs_you_inbox(
            host.bot.needs_you_inbox.clone(),
        ))
        .child({
            let on_select_topic = host.bot.chat.on_select_topic.clone();
            let select_and_close: crate::screens::bot_chat::BotSelectTopicCallback =
                Rc::new(move |bot_id, session_id| {
                    on_select_topic(bot_id, session_id);
                    pager.focus_conversation();
                });
            let on_create_topic = host.bot.chat.on_create_topic.clone();
            let create_and_close: crate::screens::bot_chat::BotCreateTopicCallback =
                Rc::new(move |bot_id, title| {
                    on_create_topic(bot_id, title);
                    pager.focus_conversation();
                });
            let on_request_rename: crate::screens::bot_chat::BotTopicRenameRequestCallback =
                Rc::new(move |bot_id, session_id, current_title| {
                    overlays.bot_topics.set(None);
                    overlays
                        .bot_topic_rename_draft
                        .set(current_title.to_owned());
                    overlays
                        .bot_topic_rename
                        .set(Some((bot_id.to_owned(), session_id.to_owned())));
                });
            crate::screens::bot_chat::bot_topics_sheet(
                overlays.bot_topics,
                host.bot.sidebar_bots,
                host.bot.chat.banner,
                host.bot.chat.busy,
                host.bot.chat.topics_error,
                select_and_close,
                create_and_close,
                on_request_rename,
                host.bot.chat.on_archive_topic.clone(),
                host.bot.chat.on_delete_topic.clone(),
                Rc::new(|| {}),
            )
        })
        .child(crate::screens::bot_chat::bot_turn_activity_sheet(
            overlays.bot_turn_activity_open,
            host.bot.chat.banner,
            host.bot.chat.turn_activity,
        ))
        .child(rename_bot_topic_sheet(&host, overlays))
        .child(rename_bot_room_sheet(&host, overlays))
        .child(create_bot_group_sheet(&host, overlays))
        .child(rename_bot_group_sheet(&host, overlays))
        .child(edit_bot_tag_sheet(&host, overlays))
        .child(crate::screens::bot_chat::bot_group_members_sheet(
            overlays.bot_group_members,
            host.bot.custom_groups,
            host.bot.sidebar_bots,
            host.bot.bot_group_assignments,
            host.bot.render_avatar.clone(),
            host.bot.on_assign_bot_group.clone(),
        ))
        .child(crate::screens::bot_chat::bot_assign_group_sheet(
            overlays.bot_assign_group,
            host.bot.custom_groups,
            host.bot.sidebar_bots,
            host.bot.bot_group_assignments,
            host.bot.on_assign_bot_group.clone(),
            Rc::new(move || {
                overlays.bot_group_create_draft.set(String::new());
                overlays.bot_group_create_open.set(true);
            }),
        ))
        .child(project_browser(host.project_browser.clone()))
        .child(menu::menu_layer(overlays.menu))
}

fn workbench_surfaces(
    host: SessionHost,
    tab: Signal<WorkbenchTab>,
    terminal_find: Signal<bool>,
) -> impl IntoElement {
    let terminal = crate::screens::terminal::TerminalHost {
        mode: crate::screens::terminal::TerminalMode::Workspace {
            terminals: host.terminal_choices,
            on_kill: host.on_kill_terminal.clone(),
            on_select_terminal: host.on_select_terminal.clone(),
            on_new_terminal: host.on_new_terminal.clone(),
        },
        title: host.terminal_title,
        error: host.terminal_error,
        term_ref: host.terminal_ref,
        visible: host.terminal_visible,
        on_data: host.on_terminal_data.clone(),
        on_resize: host.on_terminal_resize.clone(),
        on_title: host.on_terminal_title.clone(),
        active: host.terminal_id,
        busy: host.terminal_busy,
        output_revision: host.terminal_output_revision,
        find_open: terminal_find,
        on_retry: host.on_retry_terminal.clone(),
    };
    let files = crate::screens::files::FilesHost {
        entries: host.files_entries,
        search: host.files_search,
        searching: host.files_searching,
        path: host.files_path,
        on_search: host.on_search_files.clone(),
        on_refresh: host.on_refresh_files.clone(),
        on_collapse: host.on_collapse_files.clone(),
        file: host.files_preview,
        error: host.files_error,
        on_open_dir: host.on_open_dir.clone(),
        on_open_file: host.on_open_file.clone(),
        on_back: host.on_files_back.clone(),
    };
    let git = crate::screens::git::GitHost {
        active_session: host.active,
        branch: host.git_branch,
        totals: host.git_totals,
        changes: host.git_changes,
        diff: host.git_diff,
        error: host.git_error,
        on_open_diff: host.on_open_git_diff.clone(),
        on_stage: host.on_stage_git.clone(),
        on_unstage: host.on_unstage_git.clone(),
        selected: host.git_selected,
        on_toggle_selection: host.on_toggle_git_selection.clone(),
        on_toggle_directory: host.on_toggle_git_directory.clone(),
        on_toggle_directories: host.on_toggle_git_directories.clone(),
        on_revert_selection: host.on_revert_git_selection.clone(),
        message: host.git_message,
        committing: host.git_committing,
        amend: host.git_amend,
        push_after: host.git_push_after,
        remote_busy: host.git_remote_busy,
        remote_sync_prompt: host.git_remote_sync_prompt,
        branches: host.git_branches,
        branch_menu: host.git_branch_menu,
        on_open_branches: host.on_open_git_branches.clone(),
        on_close_branches: host.on_close_git_branches.clone(),
        on_select_branch: host.on_select_git_branch.clone(),
        worktrees: host.worktrees,
        worktree_menu: host.worktree_menu,
        worktree_operations: host.worktree_operations,
        worktree_busy: host.worktree_busy,
        worktree_error: host.worktree_error,
        on_open_worktrees: host.on_open_worktrees.clone(),
        on_close_worktrees: host.on_close_worktrees.clone(),
        on_archive_worktree: host.on_archive_worktree.clone(),
        on_merge_worktree: host.on_merge_worktree.clone(),
        on_discard_worktree: host.on_discard_worktree.clone(),
        on_continue_worktree: host.on_continue_worktree.clone(),
        on_abort_worktree: host.on_abort_worktree.clone(),
        on_resolve_worktree: host.on_resolve_worktree.clone(),
        on_restore_worktree: host.on_restore_worktree.clone(),
        on_toggle_amend: host.on_toggle_git_amend.clone(),
        on_toggle_push_after: host.on_toggle_git_push_after.clone(),
        on_push: host.on_git_push.clone(),
        on_pull: host.on_git_pull.clone(),
        on_pull_with_strategy: host.on_git_pull_with_strategy.clone(),
        on_pull_and_push: host.on_git_pull_and_push.clone(),
        on_dismiss_remote_sync_prompt: host.on_dismiss_git_remote_sync_prompt.clone(),
        on_fetch: host.on_git_fetch.clone(),
        history: host.git_history,
        show_history: host.git_show_history,
        history_more: host.git_history_more,
        history_loading: host.git_history_loading,
        history_query: host.git_history_query,
        commit_detail: host.git_commit_detail,
        on_open_commit: host.on_open_git_commit.clone(),
        on_revert: host.on_revert_git.clone(),
        on_commit: host.on_commit_git.clone(),
        on_toggle_history: host.on_toggle_git_history.clone(),
        on_load_more_history: host.on_load_more_git_history.clone(),
        on_search_history: host.on_search_git_history.clone(),
        on_back: host.on_git_back.clone(),
        on_refresh: host.on_refresh_git.clone(),
    };
    let git_open = host.git_open;
    let files_open = host.files_open;
    let terminal_open = host.terminal_open;
    view()
        .flex_1()
        .min_h(px(0.0))
        .child(workbench::tab_panel(
            tab,
            WorkbenchTab::Files,
            move || files_open.get(),
            move || crate::screens::files::files(files.clone()).into_element(),
        ))
        .child(workbench::tab_panel(
            tab,
            WorkbenchTab::Changes,
            move || git_open.get(),
            move || crate::screens::git::git(git.clone()).into_element(),
        ))
        .child(workbench::tab_panel(
            tab,
            WorkbenchTab::Terminal,
            move || terminal_open.get(),
            move || crate::screens::terminal::terminal(terminal.clone()).into_element(),
        ))
}

pub fn handle_back() -> bool {
    pager::current().is_some_and(Pager::back)
}

/// Returns the session workspace to the conversation view when on a side page.
pub fn show_conversation() {
    if let Some(pager) = pager::current() {
        pager.focus_conversation();
    }
}

fn center_safe_left_now() -> f32 {
    pager::current().map_or_else(|| safe_area().left.0, Pager::center_safe_left)
}

fn center_safe_right_now() -> f32 {
    pager::current().map_or_else(|| safe_area().right.0, Pager::center_safe_right)
}

/// The conversation page: header, transcript, cards and composer. A session
/// being written takes the transcript's place under the same header.
fn shell(
    host: SessionHost,
    pager: Pager,
    tab: Signal<WorkbenchTab>,
    overlays: Overlays,
    session_terminal_find: Signal<bool>,
) -> impl IntoElement {
    let connection = host.connection;
    let connection_error = host.connection_error;
    let on_retry = host.on_retry.clone();
    let terminal = active_session(&host);
    let is_terminal =
        move || terminal.with(|session| session.as_ref().is_some_and(|session| session.terminal));
    let composer_host = host.clone();
    let composer_input = element_ref();
    let jump_to_message = signal(None::<i64>);
    let scroll_to_end_rev = signal(0u64);
    let runtime_panel = signal(RuntimePanel::Model);
    let smart_card_sheet_model = signal(None::<crate::ui::smart_card::SmartCardModel>);
    let creating = host.new_session_open;
    let connection_banner_visible = signal(connection.get_untracked() == ConnectionState::Offline);
    {
        let banner_gen = Rc::new(Cell::new(0u64));
        let prev_conn = Rc::new(Cell::new(connection.get_untracked()));
        effect(move || {
            let state = connection.get();
            let prev = prev_conn.replace(state);
            let next_gen = banner_gen.get().wrapping_add(1);
            banner_gen.set(next_gen);
            match state {
                ConnectionState::Online => {
                    connection_banner_visible.set(false);
                }
                ConnectionState::Offline => {
                    connection_banner_visible.set(true);
                }
                ConnectionState::Connecting => {
                    if prev == ConnectionState::Offline {
                        // Explicit Retry from an Offline banner keeps immediate feedback.
                        connection_banner_visible.set(true);
                    } else {
                        let banner_gen = banner_gen.clone();
                        set_timeout(
                            std::time::Duration::from_millis(CONNECTING_BANNER_GRACE_MS),
                            move || {
                                if banner_gen.get() == next_gen
                                    && connection.get_untracked() == ConnectionState::Connecting
                                {
                                    connection_banner_visible.set(true);
                                }
                            },
                        );
                    }
                }
            }
        });
    }
    // Whether the group tabs take the bar's room above the transcript: the
    // connection strip below them uses the same answer, so the two never both
    // inset for the bar.
    let tabs_above_for_banner = group_tabs_visible(&host);
    let sibling_strip_above =
        computed(move || tabs_above_for_banner.get() || connection_banner_visible.get());
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    let phone_control_above = {
        let state = host.phone_control.as_ref().map(|pc| pc.state);
        let active = host.active;
        computed(move || {
            state.is_some_and(|s| {
                active.with(|current| {
                    s.with(|state| phone_control_banner_visible(state, current.as_deref()))
                })
            })
        })
    };
    #[cfg(not(all(feature = "phone-control", not(target_os = "ios"))))]
    let phone_control_above = computed(|| false);
    let notification_banner_above = {
        let notif_visible = host.notification_setup.as_ref().map(|n| n.banner_visible);
        computed(move || {
            !connection_banner_visible.get()
                && !phone_control_above.get()
                && notif_visible.is_some_and(|v| v.get())
        })
    };
    let alert_banner_above =
        computed(move || phone_control_above.get() || notification_banner_above.get());
    let strip_above_bot_banner =
        computed(move || sibling_strip_above.get() || alert_banner_above.get());
    let bot_chat_host = host.bot.chat.clone();
    let bot_banner_signal = bot_chat_host.banner;
    let bot_chat_active =
        computed(move || !creating.get() && bot_banner_signal.with(Option::is_some));
    let bot_empty_hero = {
        let active = host.active;
        let conversation = host.conversation;
        let timeline = host.timeline;
        computed(move || {
            bot_chat_active.get()
                && active.with(Option::is_some)
                && matches!(conversation.get(), ConversationState::Ready)
                && timeline.with(|entries| !has_visible_bot_timeline(entries))
        })
    };
    let transcript_bounds = signal(None::<(f32, f32)>);
    let bot_topics_error_signal = host.bot.chat.topics_error;
    let bot_notices_visible = computed(move || {
        bot_banner_signal.with(crate::screens::bot_chat::has_bot_chat_notices)
            || bot_topics_error_signal.with(Option::is_some)
    });
    let terminal_strip_above =
        computed(move || strip_above_bot_banner.get() || bot_notices_visible.get());
    let create_host = NewSessionHost {
        mode: host.new_creation_mode,
        bot: host.new_bot.clone(),
        bot_room: host.new_bot_room.clone(),
        workspaces: host.new_workspaces,
        workspace: host.new_workspace,
        filing_choices: host.new_filing_choices,
        filing_target: host.new_filing_target,
        runtime: host.new_runtime.clone(),
        busy: host.new_busy,
        error: host.new_error,
        on_create: host.on_create_session.clone(),
        on_create_temporary: host.on_create_temporary_session.clone(),
        title: host.new_title,
        prompt: host.new_prompt,
        attachments: host.new_attachments,
        on_attach_image: host.on_attach_new_image.clone(),
        on_attach_file: host.on_attach_new_file.clone(),
        on_remove_attachment: host.on_remove_new_attachment.clone(),
        commands: host.commands,
        commands_status: host.commands_status,
        mentions: host.mentions,
        mentions_status: host.mentions_status,
        skills: host.skills,
        skills_status: host.skills_status,
        on_command_query: host.on_command_query.clone(),
        on_mention_query: host.on_mention_query.clone(),
        on_skill_query: host.on_skill_query.clone(),
        on_arm_entry: host.on_arm_entry.clone(),
        worktree_branch: host.new_worktree_branch,
        base_ref: host.new_base_ref,
        on_create_worktree: host.on_create_worktree_session.clone(),
    };

    let mut forge_host = host.forge.clone();
    let repo_hub_open = forge_host.open;
    {
        let raw_close = forge_host.on_close.clone();
        forge_host.on_close = Rc::new(move || {
            raw_close();
            pager.return_from_aux_page();
        });
    }
    let mut management_host = host.management.clone();
    let management_open = management_host.open;
    {
        let raw_close = management_host.on_close.clone();
        management_host.on_close = Rc::new(move || {
            raw_close();
            pager.return_from_aux_page();
        });
    }
    let mut usage_host = host.usage.clone();
    let usage_open = usage_host.open;
    {
        let raw_close = usage_host.on_close.clone();
        usage_host.on_close = Rc::new(move || {
            raw_close();
            pager.return_from_aux_page();
        });
    }
    let mut workflow_host = host.workflow.clone();
    let workflow_open = workflow_host.open;
    {
        let raw_close = workflow_host.on_close.clone();
        workflow_host.on_close = Rc::new(move || {
            raw_close();
            pager.return_from_aux_page();
        });
    }
    let bot_room_host = host.bot.room.clone();
    let bot_room_active_sig = bot_room_host.active_room;
    let bot_room_open =
        computed(move || !creating.get() && bot_room_active_sig.with(Option::is_some));
    let peer_direct_host = host.bot.peer_direct.clone();
    let peer_direct_active_sig = peer_direct_host.active_peer;
    let peer_direct_open =
        computed(move || !creating.get() && peer_direct_active_sig.with(Option::is_some));
    let aux_page_open = computed(move || {
        repo_hub_open.get()
            || management_open.get()
            || usage_open.get()
            || workflow_open.get()
            || bot_room_open.get()
            || peer_direct_open.get()
    });
    let on_open_sessions_from_room: Action = Rc::new(move || {
        pager.toggle_sessions();
    });
    let on_open_sessions_from_peer = on_open_sessions_from_room.clone();
    let bot_needs_you_for_room = host.bot.needs_you_count;
    let on_open_needs_you_from_room = host.bot.on_open_needs_you.clone();

    provide_context(crate::ui::reply_cards::MobileReplyCardActions {
        on_send: Some(host.on_send.clone()),
        on_open_file: Some({
            let open_files = host.on_open_files.clone();
            let open_file = host.on_open_file.clone();
            Rc::new(move |path: &str, line: Option<u32>| {
                if bot_chat_active.get_untracked() {
                    return;
                }
                open_files();
                open_file(path, line);
                tab.set(WorkbenchTab::Files);
                pager.open(ShellPage::Workbench);
            })
        }),
    });

    view()
        .flex_1()
        .relative()
        // The page tone the cards sit on: where a palette makes the card and
        // the page the same white, this is the step between them, and the
        // floating bar's glass has something to be glass over.
        .bg(theme::block_page_adaptive())
        .flex_col()
        .test_id("conversation-page")
        .child(when(move || !aux_page_open.get(), {
            let host = host.clone();
            move || header(host.clone(), pager, overlays, session_terminal_find)
        }))
        .child(when(
            move || !aux_page_open.get() && bot_chat_active.get(),
            {
                let bot_chat_host = bot_chat_host.clone();
                let active = host.active;
                move || {
                    crate::screens::bot_chat::bot_chat_identity_overlay(
                        bot_chat_host.clone(),
                        active,
                        bot_empty_hero,
                        transcript_bounds,
                        overlays.bot_turn_activity_open,
                    )
                }
            },
        ))
        .child(when(
            move || repo_hub_open.get(),
            move || {
                crate::motion::bind_subpage_enter(view().flex_1().min_h(px(0.0)))
                    .child(crate::screens::forge::repo_hub_page(forge_host.clone()))
            },
        ))
        .child(when(
            move || !repo_hub_open.get() && management_open.get(),
            move || {
                crate::motion::bind_subpage_enter(view().flex_1().min_h(px(0.0))).child(
                    crate::screens::management::management_page(management_host.clone()),
                )
            },
        ))
        .child(when(
            move || !repo_hub_open.get() && !management_open.get() && usage_open.get(),
            move || {
                crate::motion::bind_subpage_enter(view().flex_1().min_h(px(0.0)))
                    .child(crate::screens::usage::usage_page(usage_host.clone()))
            },
        ))
        .child(when(
            move || {
                !repo_hub_open.get()
                    && !management_open.get()
                    && !usage_open.get()
                    && workflow_open.get()
            },
            move || {
                crate::motion::bind_subpage_enter(view().flex_1().min_h(px(0.0))).child(
                    crate::screens::workflow::workflow_page(workflow_host.clone()),
                )
            },
        ))
        .child(when(
            move || {
                !repo_hub_open.get()
                    && !management_open.get()
                    && !usage_open.get()
                    && !workflow_open.get()
                    && bot_room_open.get()
            },
            move || {
                crate::screens::bot_room::bot_room_page(
                    bot_room_host.clone(),
                    bot_needs_you_for_room,
                    on_open_sessions_from_room.clone(),
                    on_open_needs_you_from_room.clone(),
                )
            },
        ))
        .child(when(
            move || {
                !repo_hub_open.get()
                    && !management_open.get()
                    && !usage_open.get()
                    && !workflow_open.get()
                    && !bot_room_open.get()
                    && peer_direct_open.get()
            },
            move || {
                crate::screens::bot_chat::peer_direct_chat_page(
                    peer_direct_host.clone(),
                    on_open_sessions_from_peer.clone(),
                )
            },
        ))
        .child(when(
            move || !aux_page_open.get() && creating.get(),
            move || new_session_page(create_host.clone()),
        ))
        .child({
            // The conversation stays mounted under a session being written or
            // Repo Hub / Config Center / Usage being browsed, so backing out
            // finds it where it was left.
            let column = view()
                .flex_1()
                .min_h(px(0.0))
                .flex_col()
                .relative()
                // The glass the transcript passes under. It lives in here
                // rather than on the page so that it and the group tabs are
                // siblings: the tabs clear it by `z_index`, which only orders
                // siblings, and the band must not blur the controls on it.
                // Native terminal sessions sit below the floating bar instead
                // of scrolling behind it, so they omit the glass band.
                .child(when(
                    move || !is_terminal(),
                    move || top_glass(bot_chat_active),
                ))
                // The bar floats over the page and the transcript runs beneath
                // it: the list starts at the page's top edge, and the space the
                // bar takes is the list's own content padding (see
                // `timeline_view`), so a message scrolled up keeps showing
                // through the glass instead of stopping at a hard edge.
                .style_when(
                    move || creating.get() || aux_page_open.get(),
                    |style| style.hidden(),
                )
                .child(group_tabs(&host))
                // The connection strip belongs under the bar, not on the page's
                // top edge: the status bar and the system's own chrome live
                // there, and a strip in that band drew over them. In flow here,
                // it is pushed below the bar by the same inset the tabs use,
                // and it sits above the glass so the blur never touches it.
                .child(when(move || connection_banner_visible.get(), {
                    let tabs_above = tabs_above_for_banner;
                    move || {
                        view()
                            .z_index(2)
                            .pt(move || {
                                if tabs_above.get() {
                                    px(0.0)
                                } else {
                                    px(top_bar_inset_for(bot_chat_active.get()))
                                }
                            })
                            .child(connection_banner(
                                connection,
                                connection_error,
                                on_retry.clone(),
                            ))
                    }
                }));
            #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
            let column = column.child(phone_control_banner(
                host.phone_control.clone(),
                phone_control_above,
                sibling_strip_above,
            ));
            let column = column.child(notification_setup_banner(
                host.notification_setup.clone(),
                notification_banner_above,
                sibling_strip_above,
                bot_chat_active,
            ));
            let column = column.child(when(
                move || bot_notices_visible.get(),
                move || {
                    view()
                        .z_index(2)
                        .w_full()
                        .flex_shrink_0()
                        .pt(move || {
                            if strip_above_bot_banner.get() {
                                px(0.0)
                            } else {
                                px(top_bar_inset_for(bot_chat_active.get()))
                            }
                        })
                        .child(crate::screens::bot_chat::bot_chat_notices(
                            bot_chat_host.clone(),
                        ))
                },
            ));
            column
                .child(
                    view()
                        .relative()
                        .flex_1()
                        .min_h(px(0.0))
                        .flex_col()
                        .on_layout(move |bounds: &Bounds<Points>| {
                            let h = bounds.size.height.0;
                            if h <= 0.0 {
                                return;
                            }
                            let next = (bounds.origin.y.0, h);
                            if transcript_bounds.get_untracked().is_none_or(|(py, ph)| {
                                (py - next.0).abs() > 0.5 || (ph - next.1).abs() > 0.5
                            }) {
                                transcript_bounds.set(Some(next));
                            }
                        })
                        .child(
                            when(is_terminal, {
                                let session_term = host.session_terminal.clone();
                                move || {
                                    let term_host = crate::screens::terminal::TerminalHost {
                                        mode: crate::screens::terminal::TerminalMode::Session {
                                            stopped: session_term.stopped,
                                            restarting: session_term.restarting,
                                            on_restart: session_term.on_restart.clone(),
                                        },
                                        title: session_term.title,
                                        error: session_term.error,
                                        term_ref: session_term.term_ref,
                                        visible: session_term.visible,
                                        on_data: session_term.on_data.clone(),
                                        on_resize: session_term.on_resize.clone(),
                                        on_title: session_term.on_title.clone(),
                                        active: session_term.active,
                                        busy: session_term.busy,
                                        output_revision: session_term.output_revision,
                                        find_open: session_terminal_find,
                                        on_retry: session_term.on_retry.clone(),
                                    };
                                    view()
                                        .flex_1()
                                        .min_h(px(0.0))
                                        .flex_col()
                                        .pt(move || {
                                            if terminal_strip_above.get() {
                                                px(0.0)
                                            } else {
                                                px(top_bar_inset_for(bot_chat_active.get()))
                                            }
                                        })
                                        .child(crate::screens::terminal::terminal(term_host))
                                }
                            })
                            .otherwise({
                                let host = host.clone();
                                move || {
                                    timeline_view(
                                        host.clone(),
                                        jump_to_message,
                                        scroll_to_end_rev,
                                        pager,
                                        tab,
                                        smart_card_sheet_model,
                                        alert_banner_above,
                                        connection_banner_visible,
                                    )
                                }
                            }),
                        )
                        // A failure floats here and leaves on its own. Drawn
                        // into the page it had no way out: it outlived the
                        // condition it described, and the reader had to leave
                        // the session to be rid of it.
                        .child({
                            let error = host.error;
                            crate::ui::toast::toast(
                                error,
                                top_bar_inset_for(bot_chat_active.get_untracked())
                                    + theme::SPACING_SM,
                                move || error.set(None),
                            )
                        }),
                )
                .child(when(move || !is_terminal() && !bot_chat_active.get(), {
                    let host = host.clone();
                    move || {
                        composer_palettes(
                            host.draft,
                            host.commands,
                            host.commands_status,
                            host.mentions,
                            host.mentions_status,
                            host.skills,
                            host.skills_status,
                            host.on_command_query.clone(),
                            host.on_mention_query.clone(),
                            host.on_skill_query.clone(),
                            host.on_arm_entry.clone(),
                        )
                    }
                }))
                .child(when(
                    move || !is_terminal() && host.pending.get().is_some(),
                    {
                        let pending = host.pending;
                        let resolving = host.resolving;
                        let on_permission = host.on_permission.clone();
                        move || permission_card(pending, resolving, on_permission.clone())
                    },
                ))
                .child(when(
                    move || !is_terminal() && host.question.get().is_some(),
                    {
                        let question = host.question;
                        let resolving = host.resolving;
                        let on_question = host.on_question.clone();
                        move || question_card(question, resolving, on_question.clone())
                    },
                ))
                .child(when(
                    move || {
                        !is_terminal()
                            && host.pending.get().is_none()
                            && host.question.get().is_none()
                            && host.ui_surface.get().is_some()
                    },
                    {
                        let ui_surface = host.ui_surface;
                        let resolving = host.resolving;
                        let on_ui_surface = host.on_ui_surface.clone();
                        let open_files = host.on_open_files.clone();
                        let open_file = host.on_open_file.clone();
                        move || {
                            let on_open_file: crate::ui::smart_card::SmartCardOpenFile = {
                                let open_files = open_files.clone();
                                let open_file = open_file.clone();
                                Rc::new(move |path| {
                                    if bot_chat_active.get_untracked() {
                                        return;
                                    }
                                    open_files();
                                    open_file(path, None);
                                    tab.set(WorkbenchTab::Files);
                                    pager.open(ShellPage::Workbench);
                                })
                            };
                            let on_open_sheet: Rc<dyn Fn(crate::ui::smart_card::SmartCardModel)> =
                                Rc::new(move |card| smart_card_sheet_model.set(Some(card)));
                            crate::ui::smart_card::pending_smart_card(
                                ui_surface,
                                resolving,
                                on_ui_surface.clone(),
                                on_open_file,
                                on_open_sheet,
                            )
                        }
                    },
                ))
                .child(when(
                    move || {
                        terminal.with(|session| {
                            session.as_ref().is_some_and(|session| !session.terminal)
                        })
                    },
                    move || {
                        composer(
                            composer_host.clone(),
                            composer_input,
                            runtime_panel,
                            scroll_to_end_rev,
                            pager,
                            tab,
                            smart_card_sheet_model,
                        )
                    },
                ))
        })
        .child(runtime_sheet(
            RuntimePickerHost {
                summary: host.runtime_summary,
                options: host.runtime_options,
                readiness: host.agent_readiness,
                reasoning: host.runtime_reasoning,
                modes: host.runtime_modes,
                features: host.runtime_features,
                open: host.runtime_open,
                busy: host.runtime_busy,
                on_open: host.on_open_runtime.clone(),
                on_close: host.on_close_runtime.clone(),
                on_choose_agent: None,
                on_choose_runtime: host.on_choose_runtime.clone(),
                on_choose_reasoning: host.on_choose_reasoning.clone(),
                on_choose_mode: host.on_choose_mode.clone(),
                on_choose_feature: host.on_choose_feature.clone(),
            },
            runtime_panel,
        ))
        .child(history_sheet(host.clone(), jump_to_message, composer_input))
        .child({
            let resolving = host.resolving;
            let on_ui_surface = host.on_ui_surface.clone();
            let open_files = host.on_open_files.clone();
            let open_file = host.on_open_file.clone();
            let on_open_file: crate::ui::smart_card::SmartCardOpenFile = Rc::new(move |path| {
                smart_card_sheet_model.set(None);
                if bot_chat_active.get_untracked() {
                    return;
                }
                open_files();
                open_file(path, None);
                tab.set(WorkbenchTab::Files);
                pager.open(ShellPage::Workbench);
            });
            crate::ui::smart_card::smart_card_sheet(
                smart_card_sheet_model,
                resolving,
                on_ui_surface,
                on_open_file,
            )
        })
}

/// The conversation's top bar: three objects on the page rather than a strip
/// across it. The way to the sessions, the session's own title and menu, and
/// the two ways out of it: a new session, and the workbench.
fn header(
    host: SessionHost,
    pager: Pager,
    overlays: Overlays,
    session_terminal_find: Signal<bool>,
) -> impl IntoElement {
    let creating = host.new_session_open;
    let bot_banner = host.bot.chat.banner;
    let is_bot_chat = move || !creating.get() && bot_banner.with(Option::is_some);

    when(is_bot_chat, {
        let host = host.clone();
        move || {
            let bot_host = host.bot.chat.clone();
            let global_needs_you = host.bot.needs_you_count;
            let on_open_sessions: Rc<dyn Fn()> = Rc::new(move || pager.toggle_sessions());
            let on_open_topics: Rc<dyn Fn()> = {
                let bot_banner = host.bot.chat.banner;
                Rc::new(move || {
                    if let Some(bot_id) =
                        bot_banner.with_untracked(|b| b.as_ref().map(|v| v.bot_id.clone()))
                    {
                        crate::motion::tick();
                        dismiss_keyboard();
                        overlays.bot_topics.set(Some(bot_id));
                    }
                })
            };
            let on_open_menu: Rc<dyn Fn()> = {
                let host = host.clone();
                Rc::new(move || {
                    let Some(banner) = host.bot.chat.banner.get_untracked() else {
                        return;
                    };
                    crate::motion::tick();
                    dismiss_keyboard();
                    let mut entries = Vec::new();
                    if banner.topics_supported {
                        let caps = crate::screens::bot_chat::mobile_bot_topic_menu_capabilities(
                            banner.is_cloud_assistant,
                            banner.active_topic_is_home,
                            banner.active_topic_is_archived,
                        );
                        let topics_bot_id = banner.bot_id.clone();
                        entries.push(MenuEntry::new(
                            icon!("layers"),
                            copy::text("Direct topics", "话题列表", "話題列表"),
                            move || overlays.bot_topics.set(Some(topics_bot_id.clone())),
                        ));
                        if caps.can_create_topic {
                            let new_topic_bot_id = banner.bot_id.clone();
                            let on_create_topic = host.bot.chat.on_create_topic.clone();
                            entries.push(MenuEntry::new(
                                icon!("plus"),
                                copy::text("New topic", "新建旁聊", "新增旁聊"),
                                move || on_create_topic(&new_topic_bot_id, None),
                            ));
                        }
                        if let Some(session_id) = banner.active_session_id.clone() {
                            if caps.can_rename_topic {
                                let rename_bot_id = banner.bot_id.clone();
                                let rename_session_id = session_id.clone();
                                let current_title = banner.active_topic_title.clone();
                                entries.push(MenuEntry::new(
                                    icon!("pencil"),
                                    copy::text("Rename topic", "重命名旁聊", "重新命名旁聊"),
                                    move || {
                                        overlays.bot_topic_rename_draft.set(current_title.clone());
                                        overlays.bot_topic_rename.set(Some((
                                            rename_bot_id.clone(),
                                            rename_session_id.clone(),
                                        )));
                                    },
                                ));
                            }
                            if caps.can_archive_or_restore {
                                let archive_bot_id = banner.bot_id.clone();
                                let archive_session_id = session_id.clone();
                                let next_archived = !banner.active_topic_is_archived;
                                let on_archive_topic = host.bot.chat.on_archive_topic.clone();
                                entries.push(MenuEntry::new(
                                    if next_archived {
                                        icon!("file-archive")
                                    } else {
                                        icon!("rotate-ccw")
                                    },
                                    if next_archived {
                                        copy::text("Archive topic", "归档旁聊", "封存旁聊")
                                    } else {
                                        copy::text(
                                            "Unarchive topic",
                                            "取消归档旁聊",
                                            "取消封存旁聊",
                                        )
                                    },
                                    move || {
                                        on_archive_topic(
                                            &archive_bot_id,
                                            &archive_session_id,
                                            next_archived,
                                        )
                                    },
                                ));
                            }
                            if caps.can_delete_topic {
                                let delete_bot_id = banner.bot_id.clone();
                                let delete_session_id = session_id;
                                let delete_title = banner.active_topic_title.clone();
                                let on_delete_topic = host.bot.chat.on_delete_topic.clone();
                                entries.push(
                                    MenuEntry::new(
                                        icon!("trash-2"),
                                        copy::text("Delete topic", "删除旁聊", "刪除旁聊"),
                                        move || {
                                            let on_delete = on_delete_topic.clone();
                                            let delete_bot_id = delete_bot_id.clone();
                                            let delete_session_id = delete_session_id.clone();
                                            crate::screens::bot_chat::confirm_delete_archived_topic(
                                                delete_title.clone(),
                                                move || {
                                                    on_delete(&delete_bot_id, &delete_session_id)
                                                },
                                            );
                                        },
                                    )
                                    .danger(),
                                );
                            }
                        }
                    }
                    let detail_id = banner.bot_id.clone();
                    let open_activity = host.bot.chat.on_open_activity.clone();
                    entries.push(MenuEntry::new(
                        icon!("activity"),
                        copy::text("Bot details", "Bot 详情", "Bot 詳情"),
                        move || open_activity(&detail_id),
                    ));
                    let pause_id = banner.bot_id.clone();
                    let next_paused = !banner.is_paused;
                    let on_pause = host.bot.chat.on_toggle_pause.clone();
                    entries.push(MenuEntry::new(
                        icon!("pause"),
                        if banner.is_paused {
                            copy::text("Resume Bot", "恢复 Bot", "恢復 Bot")
                        } else {
                            copy::text("Pause Bot", "暂停 Bot", "暫停 Bot")
                        },
                        move || on_pause(&pause_id, next_paused),
                    ));
                    let fresh_id = banner.bot_id.clone();
                    let on_fresh = host.bot.chat.on_start_fresh.clone();
                    entries.push(MenuEntry::new(
                        icon!("rotate-ccw"),
                        copy::text("Start fresh", "新开对话", "新開對話"),
                        move || on_fresh(&fresh_id),
                    ));
                    if !host.find_open.get_untracked() {
                        let find = host.on_toggle_find.clone();
                        entries.push(MenuEntry::new(
                            icon!("search"),
                            copy::text("Find in conversation", "在会话中查找", "在工作階段中尋找"),
                            move || find(),
                        ));
                    }
                    let recallable = !host.sending.get_untracked()
                        && host.timeline.with_untracked(|entries| {
                            entries.iter().any(|entry| entry.kind == EntryKind::User)
                        });
                    if recallable {
                        let history = host.on_open_history.clone();
                        entries.push(MenuEntry::new(
                            icon!("history"),
                            copy::text("Earlier messages", "历史消息", "歷史訊息"),
                            move || history(),
                        ));
                    }
                    let anchor = safe_area().top.0 + crate::screens::bot_chat::BOT_HEADER_HEIGHT;
                    let menu = entries.into_iter().fold(
                        Menu::at(anchor)
                            .side(MenuSide::Trailing)
                            .scoped(pager.home_scope_bounds()),
                        |menu, entry| menu.entry(entry),
                    );
                    overlays.menu.set(Some(menu));
                })
            };
            crate::screens::bot_chat::bot_chat_header(
                bot_host,
                global_needs_you,
                on_open_sessions,
                on_open_topics,
                on_open_menu,
            )
        }
    })
    .otherwise(move || standard_header(host.clone(), pager, overlays, session_terminal_find))
}

fn standard_header(
    host: SessionHost,
    pager: Pager,
    overlays: Overlays,
    session_terminal_find: Signal<bool>,
) -> impl IntoElement {
    let creating = host.new_session_open;
    let terminal_choices = host.terminal_choices;
    let terminal_running = move || {
        terminal_choices.with(|choices| choices.iter().any(|choice| choice.status == "running"))
    };
    let activity = crate::ui::activity::ActivityClock::start();
    let session = active_session(&host);
    // The row's own rule: the pulse is the primary accent, and green only when
    // the session keeps going by itself. The header reads the same list the row
    // does, so the two marks never disagree about the same session.
    let auto_continue = host.auto_continue_sessions;
    let on_stop_creating = host.on_close_new_session.clone();
    let has_menu = move || !creating.get() && session.with(Option::is_some);
    let new_creation_mode = host.new_creation_mode;
    let new_bot_enabled = host.new_bot.as_ref().map(|b| b.enabled);
    let new_room_enabled = host.new_bot_room.as_ref().map(|r| r.enabled);
    let new_room_bots = host.new_bot_room.as_ref().map(|r| r.available_bots);
    let bot_creation_available = move || new_bot_enabled.is_some_and(|enabled| enabled.get());
    let room_creation_available = move || {
        new_room_enabled.is_some_and(|enabled| enabled.get())
            && new_room_bots.is_some_and(|bots| bots.with(|list| !list.is_empty()))
    };
    let show_creation_switcher =
        move || creating.get() && (bot_creation_available() || room_creation_available());
    let title = computed(move || {
        if creating.get() {
            copy::text("New session", "新建会话", "新增工作階段").to_owned()
        } else {
            session.with(|session| {
                session
                    .as_ref()
                    .map_or_else(|| "Vibex".to_owned(), |session| session.title.clone())
            })
        }
    });
    let open_menu = {
        let host = host.clone();
        move || {
            let Some(current) = session.get_untracked() else {
                return;
            };
            // The tick a held drawer row gives the hand: the header raises the
            // same card, so opening it feels the same.
            crate::motion::tick();
            dismiss_keyboard();
            let mut lead = Vec::new();
            if current.terminal {
                let interactive = host.session_terminal.active.with_untracked(Option::is_some)
                    && host
                        .session_terminal
                        .stopped
                        .with_untracked(Option::is_none)
                    && !host.session_terminal.restarting.get_untracked();
                if interactive && !session_terminal_find.get_untracked() {
                    lead.push(MenuEntry::new(
                        icon!("search"),
                        copy::text("Find in terminal", "在终端中查找", "在終端中尋找"),
                        move || session_terminal_find.set(true),
                    ));
                }
            } else if !host.find_open.get_untracked() {
                let find = host.on_toggle_find.clone();
                lead.push(MenuEntry::new(
                    icon!("search"),
                    copy::text("Find in conversation", "在会话中查找", "在工作階段中尋找"),
                    move || find(),
                ));
            }
            let recallable = !current.terminal
                && !host.sending.get_untracked()
                && host.timeline.with_untracked(|entries| {
                    entries.iter().any(|entry| entry.kind == EntryKind::User)
                });
            if recallable {
                let history = host.on_open_history.clone();
                lead.push(MenuEntry::new(
                    icon!("history"),
                    copy::text("Earlier messages", "历史消息", "歷史訊息"),
                    move || history(),
                ));
            }
            if let Some(bot_id) = host
                .bot
                .chat
                .banner
                .with_untracked(|banner| banner.as_ref().map(|view| view.bot_id.clone()))
            {
                let open_activity = host.bot.chat.on_open_activity.clone();
                lead.push(MenuEntry::new(
                    icon!("activity"),
                    copy::text("Bot activity", "Bot 动态", "Bot 動態"),
                    move || open_activity(&bot_id),
                ));
            }
            if host.bot.needs_you_count.get_untracked() > 0 {
                let open_needs_you = host.bot.on_open_needs_you.clone();
                lead.push(MenuEntry::new(
                    icon!("circle-question-mark"),
                    copy::text("Needs you", "待你确认", "待你確認"),
                    move || open_needs_you(),
                ));
            }
            let team = host.on_open_team.clone();
            lead.push(MenuEntry::new(
                icon!("bot"),
                copy::text("Team", "团队", "團隊"),
                move || team(),
            ));
            // The header stands the menu under the bar and lifts the bar out
            // of the page, which is what a long press does to a drawer row: the
            // same card, the same shadow, so the menu belongs to something
            // rather than floating over a dimmed page.
            let header_top = safe_area().top.0;
            let raised = menu::MenuRow {
                key: current.id.clone(),
                top: header_top,
                height: theme::HEADER_HEIGHT,
                mark: Some(icon(agent_icon(&current.agent))),
                custom_mark: None,
                title: current.title.clone().into(),
                title_size: theme::font_detail(),
                trailing: String::new().into(),
            };
            overlays.menu.set(Some(
                session_menu(
                    &host,
                    overlays,
                    &current.id,
                    &current.title,
                    (header_top + theme::HEADER_HEIGHT / 2.0, MenuSide::Center),
                    lead,
                )
                .scoped(pager.home_scope_bounds())
                .from_row(raised),
            ));
        }
    };
    // The bar floats over the conversation rather than sitting on top of it:
    // its controls are filled panes with a shadow, so a message scrolls
    // underneath and is read in the gaps between them instead of being cut off
    // at a hard edge. They take `header_pane` — the prompt card's own fill —
    // because the bar and the field are the same instrument at the two ends of
    // the page, and the card tone left the bar a dimmer block in the dark
    // appearance. `pt_safe_area` keeps the panes below the status bar.
    view()
        .w_full()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .z_index(2)
        .pt_safe_area()
        .pl(move || px(pager.center_safe_left()))
        .pr(move || px(pager.center_safe_right()))
        .child(
            view()
                .w_full()
                .h(px(theme::HEADER_HEIGHT))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .px(px(theme::SPACING_MD))
                .child(when(
                    move || pager.is_compact() || !pager.sidebar_open(),
                    move || {
                        dynamic(move || {
                            let compact = pager.is_compact();
                            surface::round_button(
                                if compact {
                                    icon!("menu")
                                } else {
                                    icon!("panel-left")
                                },
                                if compact {
                                    copy::text("Sessions", "会话", "工作階段")
                                } else {
                                    copy::text("Show sidebar", "显示侧栏", "顯示側欄")
                                },
                                move || pager.toggle_sessions(),
                            )
                            .bg(theme::header_pane)
                            .shadow(theme::floating_pane_shadow())
                            .into_element()
                        })
                    },
                ))
                .child(
                    view().flex_1().min_w(px(0.0)).items_center().child(
                        when(show_creation_switcher, move || {
                            crate::screens::new_session::creation_mode_switcher(
                                new_creation_mode,
                                bot_creation_available,
                                room_creation_available,
                            )
                        })
                        .otherwise(move || {
                            let open_menu = open_menu.clone();
                            button()
                                .max_w(relative(1.0))
                                .h(px(theme::COMPACT_CONTROL + 2.0))
                                .pl(px(theme::SPACING_MD))
                                .pr(px(theme::SPACING_MD))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .rounded_full()
                                .bg(theme::header_pane)
                                .shadow(theme::floating_pane_shadow())
                                .active(|style| style.opacity(0.6))
                                .accessibility_label(move || {
                                    SharedString::from(if has_menu() {
                                        format!(
                                            "{}: {}",
                                            copy::text(
                                                "Conversation menu",
                                                "会话菜单",
                                                "工作階段選單",
                                            ),
                                            title.get()
                                        )
                                    } else {
                                        title.get()
                                    })
                                })
                                .disabled(move || !has_menu())
                                .on_press(open_menu)
                                .child(dynamic(move || {
                                    let state = if creating.get() {
                                        None
                                    } else {
                                        session.with(|session| {
                                            session.as_ref().map(|session| session.state)
                                        })
                                    };
                                    match state {
                                        Some(SessionState::Running) => {
                                            let continues = session.with(|session| {
                                                session.as_ref().is_some_and(|session| {
                                                    auto_continue.with(|continuing| {
                                                        continuing
                                                            .iter()
                                                            .any(|id| id == &session.id)
                                                    })
                                                })
                                            });
                                            crate::ui::activity::activity_ring(
                                                activity,
                                                if continues {
                                                    theme::accent_green
                                                } else {
                                                    theme::primary
                                                },
                                            )
                                            .into_element()
                                        }
                                        // The desktop answers this state with its
                                        // question-mark icon everywhere it reports it,
                                        // so the header draws the same mark as the row
                                        // instead of a dot that reads as one more
                                        // status.
                                        Some(SessionState::Waiting) => {
                                            svg(icon!("circle-question-mark"))
                                                .size(px(theme::SIDEBAR_META_ICON))
                                                .text_color(theme::accent_yellow)
                                                .into_element()
                                        }
                                        Some(SessionState::Failed) => {
                                            surface::status_dot(theme::accent_red).into_element()
                                        }
                                        _ => view().into_element(),
                                    }
                                }))
                                .child(
                                    text(move || title.get())
                                        .truncate()
                                        .min_w(px(0.0))
                                        .flex_shrink(1.0)
                                        .text_size(px(theme::font_detail()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    svg(icon!("chevron-down"))
                                        .size(px(12.0))
                                        .flex_shrink_0()
                                        .text_color(theme::text_muted)
                                        .style_when(move || !has_menu(), |style| style.hidden()),
                                )
                        }),
                    ),
                )
                .child(
                    when(
                        move || creating.get(),
                        move || {
                            let stop = on_stop_creating.clone();
                            surface::round_button(
                                icon!("x"),
                                copy::text("Cancel", "取消", "取消"),
                                move || {
                                    dismiss_keyboard();
                                    stop();
                                },
                            )
                        },
                    )
                    .otherwise({
                        let bot_needs_you_count = host.bot.needs_you_count;
                        let on_open_needs_you = host.bot.on_open_needs_you.clone();
                        move || {
                            let on_open_needs_you = on_open_needs_you.clone();
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .child(when(
                                    move || bot_needs_you_count.get() > 0,
                                    move || {
                                        let on_open = on_open_needs_you.clone();
                                        surface::round_button(
                                            icon!("bot"),
                                            copy::text("Needs you", "待你确认", "待你確認"),
                                            move || on_open(),
                                        )
                                        .bg(theme::header_pane)
                                        .shadow(theme::floating_pane_shadow())
                                        .relative()
                                        .child(
                                            surface::status_dot(theme::accent_yellow)
                                                .absolute()
                                                .top(px(3.0))
                                                .right(px(3.0)),
                                        )
                                    },
                                ))
                                // The drawer owns "new session": its own control is the
                                // one place to start one, so the header does not offer a
                                // second way to the same page.
                                .child(
                                    surface::round_button(
                                        icon!("panel-right"),
                                        copy::text(
                                            "Files, Git, and terminal",
                                            "文件、Git 与终端",
                                            "檔案、Git 與終端機",
                                        ),
                                        move || pager.toggle_workbench(),
                                    )
                                    .bg(move || {
                                        if pager.is_wide() && pager.workbench_visible() {
                                            theme::tint(theme::primary())
                                        } else {
                                            theme::header_pane()
                                        }
                                    })
                                    .shadow(theme::floating_pane_shadow())
                                    .relative()
                                    .child(when(
                                        terminal_running,
                                        || {
                                            surface::status_dot(theme::accent_success)
                                                .absolute()
                                                .top(px(3.0))
                                                .right(px(3.0))
                                        },
                                    )),
                                )
                        }
                    }),
                ),
        )
}

fn active_session(host: &SessionHost) -> Memo<Option<SessionSummary>> {
    let sessions = host.sessions;
    let active = host.active;
    computed(move || {
        let active = active.get()?;
        sessions.with(|sessions| {
            sessions
                .iter()
                .find(|session| session.id == active)
                .cloned()
        })
    })
}

/// The sessions of the open session's group, when it is in one with others:
/// the tabs above the transcript.
fn group_members(host: &SessionHost) -> Memo<Vec<String>> {
    let active = host.active;
    let sections = host.sidebar_sections;
    computed(move || {
        let Some(id) = active.get() else {
            return Vec::new();
        };
        sections.with(|sections| {
            sections
                .iter()
                .find(|section| {
                    section.kind == SidebarSectionKind::Group && section.session_ids.contains(&id)
                })
                .map(|section| section.session_ids.clone())
                .unwrap_or_default()
        })
    })
}

/// Whether the group tabs stand above the transcript: they do when the open
/// session shares its group with another, the only time the strip is drawn.
fn group_tabs_visible(host: &SessionHost) -> Memo<bool> {
    let members = group_members(host);
    let bot_banner = host.bot.chat.banner;
    computed(move || bot_banner.with(Option::is_none) && members.with(|members| members.len() > 1))
}

fn group_tabs(host: &SessionHost) -> impl IntoElement {
    let active = host.active;
    let sessions = host.sessions;
    let on_select = host.on_select.clone();
    let members = group_members(host);
    let visible = group_tabs_visible(host);
    when(
        move || visible.get(),
        move || {
            let on_select = on_select.clone();
            pager::guard_horizontal_scroll(scroll().horizontal())
                .scrollbar(false)
                .flex_shrink_0()
                .w_full()
                // The bar floats over the page, so the tabs clear it here: the
                // transcript below runs under the bar, the tabs do not.
                .pt(move || px(top_bar_inset()))
                // Above the glass: the band blurs what passes under it, and
                // the tabs are controls that sit on it.
                .z_index(2)
                .child(
                    view()
                        .h(px(theme::ROUND_CONTROL))
                        .px(px(theme::SPACING_MD))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(each(
                            move || members.get(),
                            String::clone,
                            move |member, _| {
                                let on_select = on_select.clone();
                                let id = member.get_untracked();
                                let selected = move || {
                                    active.with(|active| {
                                        active.as_ref() == Some(&member.get_untracked())
                                    })
                                };
                                let session = computed(move || {
                                    sessions.with(|sessions| {
                                        sessions
                                            .iter()
                                            .find(|session| session.id == member.get_untracked())
                                            .cloned()
                                    })
                                });
                                button()
                                    .h(px(theme::CHIP_HEIGHT))
                                    .max_w(px(170.0))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .flex_row()
                                    .items_center()
                                    .px(px(theme::SPACING_MD))
                                    .gap(px(6.0))
                                    .rounded_full()
                                    .bg(move || {
                                        if selected() {
                                            theme::fill_strong()
                                        } else {
                                            theme::fill()
                                        }
                                    })
                                    .active(|style| style.opacity(0.6))
                                    .on_press(move || on_select(&id))
                                    .child(dynamic(move || {
                                        svg(icon(agent_icon(&session.with(|session| {
                                            session.as_ref().map_or_else(String::new, |session| {
                                                session.agent.clone()
                                            })
                                        }))))
                                        .size(px(14.0))
                                        .flex_shrink_0()
                                        .text_color(theme::text_secondary)
                                    }))
                                    .child(
                                        text(move || {
                                            session.with(|session| {
                                                session
                                                    .as_ref()
                                                    .map_or_else(String::new, |session| {
                                                        session.title.clone()
                                                    })
                                            })
                                        })
                                        .truncate()
                                        .min_w(px(0.0))
                                        .flex_shrink(1.0)
                                        .overflow_hidden()
                                        .text_size(px(theme::font_micro()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(
                                            move || {
                                                if selected() {
                                                    theme::foreground()
                                                } else {
                                                    theme::text_secondary()
                                                }
                                            },
                                        ),
                                    )
                            },
                        )),
                )
        },
    )
}

/// The strip under the header while the connection is being restored.
///
/// A transcript already on screen is the reader's, so a drop never replaces
/// it with the connecting page; the strip says what happened and offers the
/// retry the page would have.
fn connection_banner(
    connection: Signal<ConnectionState>,
    error: Signal<Option<SharedString>>,
    on_retry: Action,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_shrink_0()
        .px(px(theme::SPACING_MD))
        .pb(px(theme::SPACING_XS))
        .child(
            view()
                .w_full()
                .min_h(px(theme::ROUND_CONTROL))
                .pl(px(surface::ROW_INSET))
                .pr(px(theme::SPACING_XS))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .rounded(px(theme::RADIUS_BUTTON))
                .bg(theme::fill)
                .child(surface::status_dot(move || match connection.get() {
                    ConnectionState::Connecting => theme::accent_yellow(),
                    ConnectionState::Online => theme::accent_success(),
                    ConnectionState::Offline => theme::accent_red(),
                }))
                .child(
                    text(move || {
                        error.get().unwrap_or_else(|| {
                            match connection.get() {
                                ConnectionState::Connecting => {
                                    copy::text("Reconnecting...", "正在重新连接…", "正在重新連線…")
                                }
                                ConnectionState::Online => {
                                    copy::text("Connected", "已连接", "已連線")
                                }
                                ConnectionState::Offline => copy::text(
                                    "Desktop is unavailable",
                                    "桌面端不可用",
                                    "桌面版無法使用",
                                ),
                            }
                            .into()
                        })
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::text_secondary),
                )
                .child(
                    action::link(copy::text("Retry", "重试", "重試"), move || on_retry())
                        .disabled(move || connection.get() == ConnectionState::Connecting),
                ),
        )
}

fn notification_setup_banner(
    host: Option<NotificationSetupBannerHost>,
    visible: Memo<bool>,
    strip_above: Memo<bool>,
    bot_chat_active: Memo<bool>,
) -> AnyElement {
    let Some(notif) = host else {
        return view().into_element();
    };
    let missing_base = notif.missing_base_notifications;
    let supports_promoted = notif.supports_promoted;
    let on_open_setup = notif.on_open_setup;
    let on_dismiss = notif.on_dismiss_banner;
    when(
        move || visible.get(),
        move || {
            let on_open = on_open_setup.clone();
            let on_close = on_dismiss.clone();
            view()
                .test_id("notification-setup-banner")
                .z_index(2)
                .w_full()
                .flex_shrink_0()
                .pt(move || {
                    if strip_above.get() {
                        px(0.0)
                    } else {
                        px(top_bar_inset_for(bot_chat_active.get()))
                    }
                })
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_XS))
                .child(
                    view()
                        .w_full()
                        .min_h(px(theme::ROUND_CONTROL))
                        .pl(px(surface::ROW_INSET))
                        .pr(px(theme::SPACING_XS))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .rounded(px(theme::RADIUS_BUTTON))
                        .bg(theme::fill)
                        .child(surface::status_dot(theme::accent_yellow))
                        .child(
                            text(move || {
                                if missing_base.get() {
                                    copy::text(
                                        "Notifications are blocked — background approvals will not alert",
                                        "系统通知未授权，后台将收不到审批与完成提醒",
                                        "系統通知未授權，背景將收不到核准與完成提醒",
                                    )
                                } else if supports_promoted.get() {
                                    copy::text(
                                        "Enable Fluid Cloud & background sync to track live progress",
                                        "开启流体云与后台同步，息屏也能实时看 Agent 进度",
                                        "開啟流體雲與背景同步，息屏也能即時看 Agent 進度",
                                    )
                                } else {
                                    copy::text(
                                        "Allow background sync so lock screen live status stays updated",
                                        "开启后台实时同步，避免息屏后锁屏卡片滞后",
                                        "開啟背景即時同步，避免息屏後鎖定畫面卡片延遲",
                                    )
                                }
                            })
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::text_secondary),
                        )
                        .child(
                            action::link(
                                move || {
                                    if missing_base.get() {
                                        copy::text("Enable", "去开启", "去開啟")
                                    } else {
                                        copy::text("Setup", "去配置", "去設定")
                                    }
                                },
                                move || on_open(),
                            )
                            .test_id("notification-setup-banner-action"),
                        )
                        .child(
                            button()
                                .test_id("notification-setup-banner-dismiss")
                                .size(px(28.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .hit_slop(px(6.0))
                                .active(|style| style.opacity(0.6))
                                .accessibility_label(copy::text("Dismiss", "关闭提示", "關閉提示"))
                                .on_press(move || on_close())
                                .child(
                                    svg(icon!("x"))
                                        .size(px(13.0))
                                        .text_color(theme::text_muted),
                                ),
                        ),
                )
        },
    )
    .into_element()
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn phone_control_banner_visible(
    state: &crate::screens::settings::PhoneControlUiState,
    active_session: Option<&str>,
) -> bool {
    if !state.display_active || state.control_state == "idle" {
        return false;
    }
    match (state.active_session_id.as_deref(), active_session) {
        (Some(control_sid), Some(current_sid)) => {
            !control_sid.is_empty() && control_sid == current_sid
        }
        _ => false,
    }
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn phone_control_banner(
    host: Option<PhoneControlBannerHost>,
    visible: Memo<bool>,
    strip_above: Memo<bool>,
) -> AnyElement {
    let Some(pc) = host else {
        return view().into_element();
    };
    let state = pc.state;
    let on_open_overlay = pc.on_open_overlay;
    let on_stop_ai = pc.on_stop_ai;
    let on_return_to_ai = pc.on_return_to_ai;
    when(
        move || visible.get(),
        move || {
            let on_open = on_open_overlay.clone();
            let on_stop = on_stop_ai.clone();
            let on_return = on_return_to_ai.clone();
            view()
                .z_index(2)
                .w_full()
                .flex_shrink_0()
                .pt(move || {
                    if strip_above.get() {
                        px(0.0)
                    } else {
                        px(top_bar_inset())
                    }
                })
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_XS))
                .child(
                    view()
                        .w_full()
                        .min_h(px(theme::ROUND_CONTROL))
                        .pl(px(surface::ROW_INSET))
                        .pr(px(theme::SPACING_XS))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .rounded(px(theme::RADIUS_BUTTON))
                        .bg(theme::fill)
                        .child(surface::status_dot(move || {
                            state.with(|s| match s.control_state.as_str() {
                                "user_takeover" => theme::accent_success(),
                                "user_stopped" => theme::accent_red(),
                                "ai_thinking" => theme::accent_yellow(),
                                _ => theme::color_token("chart-1"),
                            })
                        }))
                        .child(
                            text(move || {
                                state.with(|s| {
                                    let status = match s.control_state.as_str() {
                                        "user_takeover" => copy::text(
                                            "Virtual screen · Takeover",
                                            "副屏已接管",
                                            "副屏已接管",
                                        ),
                                        "user_stopped" => copy::text(
                                            "Virtual screen · Stopped",
                                            "副屏已急停",
                                            "副屏已急停",
                                        ),
                                        _ => copy::text(
                                            "Virtual screen active",
                                            "副屏运行中",
                                            "副屏執行中",
                                        ),
                                    };
                                    match s.foreground_app.as_deref() {
                                        Some(app) if !app.is_empty() => format!("{status} · {app}"),
                                        _ => status.to_owned(),
                                    }
                                })
                            })
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::text_secondary),
                        )
                        .child(action::link(
                            copy::text("View", "看副屏", "看副屏"),
                            move || on_open(),
                        ))
                        .child(when(
                            move || {
                                state.with(|s| {
                                    s.display_active && s.control_state == "user_takeover"
                                })
                            },
                            move || {
                                let on_return = on_return.clone();
                                action::link(
                                    copy::text("Return to AI", "交还 AI", "交還 AI"),
                                    move || on_return(),
                                )
                            },
                        ))
                        .child(
                            button()
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(10.0))
                                .bg(theme::accent_red().opacity(0.16))
                                .active(|style| style.opacity(0.75))
                                .on_press(move || on_stop())
                                .child(
                                    text(copy::text("Stop", "急停", "急停"))
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::accent_red),
                                ),
                        ),
                )
        },
    )
    .into_element()
}

/// The transcript: a row per entry, or what to do when there is none.
#[allow(clippy::too_many_arguments)]
fn timeline_view(
    host: SessionHost,
    jump_to_message: Signal<Option<i64>>,
    scroll_to_end_rev: Signal<u64>,
    pager: Pager,
    tab: Signal<WorkbenchTab>,
    smart_card_sheet_model: Signal<Option<crate::ui::smart_card::SmartCardModel>>,
    phone_control_above: Memo<bool>,
    connection_banner_visible: Signal<bool>,
) -> impl IntoElement {
    // The strips above take the bar's room when one of them is shown; the list
    // takes it only when none is (see its `content_padding_top`).
    let tabs_above = group_tabs_visible(&host);
    let find_open = host.find_open;
    let bot_banner = host.bot.chat.banner;
    let bot_chat_active = computed(move || bot_banner.with(Option::is_some));
    let banner_above = computed(move || {
        connection_banner_visible.get()
            || bot_banner.with(crate::screens::bot_chat::has_bot_chat_strip)
            || phone_control_above.get()
    });
    // The tabs and the connection/phone/bot strips are siblings of the list, so when
    // any is up it has already cleared the bar and the list starts under it.
    let sibling_strip_above = computed(move || tabs_above.get() || banner_above.get());
    let source = host.timeline;
    let pinned_cards = computed(move || {
        source.with(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    entry
                        .smart_card
                        .as_ref()
                        .filter(|card| card.pinned)
                        .cloned()
                })
                .collect::<Vec<_>>()
        })
    });
    let has_pinned_cards = computed(move || !pinned_cards.with(Vec::is_empty));
    // The find bar and pinned views strip sit inside the list's own column, under
    // those siblings: they clear the bar themselves only when neither sibling did.
    let strip_above =
        computed(move || sibling_strip_above.get() || find_open.get() || has_pinned_cards.get());
    let visible = computed(move || {
        let is_bot = bot_chat_active.get();
        source.with(|entries| {
            if is_bot {
                visible_bot_timeline(entries)
            } else {
                visible_timeline(entries)
            }
        })
    });
    let row_structure = computed(move || {
        visible.with(|indices| {
            source.with(|entries| {
                indices
                    .iter()
                    .map(|&index| {
                        entries.get(index).map_or((EntryKind::Notice, false), |e| {
                            (e.kind, e.parent_id.is_some() && !starts_prose(e))
                        })
                    })
                    .collect::<Vec<_>>()
            })
        })
    });
    let any_streaming = computed(move || {
        source.with(|entries| {
            entries.iter().any(|entry| {
                entry.streaming && matches!(entry.kind, EntryKind::Agent | EntryKind::Reasoning)
            })
        })
    });
    let position_for = move |predicate: &dyn Fn(&TimelineEntry) -> bool| {
        visible.with(|indices| {
            source.with(|entries| {
                indices
                    .iter()
                    .position(|&index| entries.get(index).is_some_and(predicate))
            })
        })
    };
    let reveal = signal(None::<String>);
    let reveal_row: RevealRow = Rc::new({
        let on_reveal_row = host.on_reveal_row.clone();
        move |id, detail| {
            on_reveal_row(id, detail);
            reveal.set(Some(id.to_owned()));
        }
    });
    let active = host.active;
    let status = host.conversation;
    let on_refresh = host.on_refresh.clone();
    let on_new = host.on_new_session.clone();
    let find_query = signal(String::new());
    let find_cursor = signal(0usize);
    let find_matches = computed(move || {
        let query = find_query.with(|query| query.trim().to_lowercase());
        if query.is_empty() {
            return Vec::new();
        }
        source.with(|entries| {
            entries
                .iter()
                .filter(|entry| searchable_match(entry, &query))
                .map(|entry| entry.id.clone())
                .collect::<Vec<_>>()
        })
    });
    // The row the bar is on: its own hits are painted stronger than the rest,
    // so the row it scrolled to is still identifiable among many.
    let find_active_row = computed(move || {
        find_matches.with(|matches| {
            matches
                .get(find_cursor.get().min(matches.len().saturating_sub(1)))
                .cloned()
        })
    });
    let has_older = host.has_older;
    let loading_older = host.loading_older;
    let timeline_syncing = host.timeline_syncing;
    let connection = host.connection;
    let on_load_older = host.on_load_older.clone();
    let show_older_row = computed(move || has_older.get() || loading_older.get());
    // The elapsed label on a running turn's fold counts, on the desktop, once a
    // second: its loader repaints the header and the number is rebuilt from
    // wall time. Nothing else here changes while an Agent works, so without a
    // tick of its own the phone's "worked for" only moved when some other event
    // happened to redraw the row — the reason it lagged seconds behind the
    // desktop. A finished fold keeps its settled span and never reads the tick.
    let seconds_tick = signal(0u64);
    {
        let running = computed(move || {
            source.with(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.kind == EntryKind::ProcessHeader && !entry.complete)
            })
        });
        // One loop runs while a turn is running, and every change of `running`
        // retires the loop that watched the previous answer: a settled
        // transcript does not keep waking the device once a second, and a turn
        // that stops and starts again never leaves two counters going.
        let generation = Rc::new(Cell::new(0u64));
        effect(move || {
            let mine = generation.get().wrapping_add(1);
            generation.set(mine);
            if !running.get() {
                return;
            }
            let generation = generation.clone();
            let tick = seconds_tick;
            drop(spawn(async move {
                loop {
                    timer(std::time::Duration::from_secs(1)).await;
                    if generation.get() != mine {
                        break;
                    }
                    tick.update(|tick| *tick = tick.wrapping_add(1));
                }
            }));
        });
    }
    let entrance_tracker = crate::motion::LiveRowEntranceTracker::new();
    let row_actions = TranscriptActions {
        find: FindMarking {
            query: find_query,
            active_row: find_active_row,
        },
        toggle_turn: host.on_toggle_turn.clone(),
        toggle_detail: host.on_toggle_detail.clone(),
        retry_activity_image: host.on_retry_activity_image.clone(),
        fork: host.on_fork.clone(),
        editable_sequence: host.editable_sequence,
        edit: host.on_edit_message.clone(),
        attachment: host.on_open_attachment.clone(),
        jump: jump_to_message,
        entries: source,
        visible,
        row_structure,
        tick: seconds_tick,
        reveal: reveal_row.clone(),
        clock: crate::ui::activity::ActivityClock::start(),
        entrance: entrance_tracker.clone(),
        open_file: {
            let open_files = host.on_open_files.clone();
            let open_file = host.on_open_file.clone();
            Rc::new(move |path| {
                if bot_chat_active.get_untracked() {
                    return;
                }
                open_files();
                open_file(path, None);
                tab.set(WorkbenchTab::Files);
                pager.open(ShellPage::Workbench);
            })
        },
        resolving: host.resolving,
        on_ui_surface: host.on_ui_surface.clone(),
        open_smart_card_sheet: Rc::new(move |card| smart_card_sheet_model.set(Some(card))),
        known_entities: known_inline_entities(&host),
        on_activate_inline_token: inline_token_activator(&host, pager, tab, smart_card_sheet_model),
        bot_chat_active,
    };
    let list_ref = element_ref();
    let away_from_end = signal(false);
    // Keep bottom-anchoring synchronous while a newly opened session measures
    // its initial rows, settles post-cache authoritative reloads, and settles
    // async composer/header chrome so `follow_end_animated` cannot leave an
    // animated pin mid-flight above the bottom.
    const SESSION_OPEN_SETTLE_MS: u64 = 800;
    let opening_settle = signal(true);
    let user_interacted_scroll: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let open_settle_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));
    let list_reload_epoch = signal(0u64);
    let platform_scrolled_node: Rc<Cell<Option<nsh_core::NodeId>>> = Rc::new(Cell::new(None));
    #[derive(Clone, Copy)]
    struct ScrollMetrics {
        node: nsh_core::NodeId,
        offset_y: f32,
        content_height: f32,
        viewport_height: f32,
    }
    let last_scroll_metrics: Rc<Cell<Option<ScrollMetrics>>> = Rc::new(Cell::new(None));
    let last_open_snap: Rc<Cell<Option<(nsh_core::NodeId, i32, i32)>>> = Rc::new(Cell::new(None));
    let open_bottom_rev = signal(0u64);
    let has_visible_rows = computed(move || !visible.with(Vec::is_empty));
    // Key the transcript virtual list by `(active_session, reload_epoch)` so
    // switching between cached sessions (or applying a disjoint full-window
    // reload before the reader scrolls) mounts a fresh `List` with
    // `anchored_end = NaN` instead of inheriting the prior session's scroll
    // offset and measured `anchored_end`.
    let list_session_key = computed(move || {
        if !has_visible_rows.get() {
            Vec::new()
        } else {
            vec![(active.get().unwrap_or_default(), list_reload_epoch.get())]
        }
    });
    {
        let user_interacted_scroll = user_interacted_scroll.clone();
        let open_settle_gen = open_settle_gen.clone();
        effect(move || {
            if let Some(id) = reveal.get()
                && position_for(&|entry| entry.id == id).is_some()
            {
                let user_interacted_scroll = user_interacted_scroll.clone();
                let open_settle_gen = open_settle_gen.clone();
                set_timeout(std::time::Duration::from_millis(16), move || {
                    if reveal.get_untracked().as_ref() == Some(&id)
                        && let Some(index) = position_for(&|entry| entry.id == id)
                    {
                        reveal.set(None);
                        user_interacted_scroll.set(true);
                        opening_settle.set(false);
                        open_settle_gen.set(open_settle_gen.get().wrapping_add(1));
                        // A find's match is aimed at, not centred: a row taller
                        // than the viewport cannot be shown whole, and the word
                        // the reader typed may sit anywhere inside it. Placing the
                        // match a quarter down the page puts it in view even in a
                        // long answer, which is the case the bar exists for.
                        let aim = find_query.with_untracked(|query| {
                            source.with_untracked(|entries| {
                                entries
                                    .iter()
                                    .find(|entry| entry.id == id)
                                    .map_or(0.0, |entry| {
                                        find::match_aim(&searchable_text(entry), query)
                                    })
                            })
                        });
                        let row_height = 72.0;
                        let view = window().height.0;
                        let offset = -(aim * row_height - view * 0.25).max(0.0);
                        list_ref.scroll_to_index(
                            index as u32,
                            Percentage(0.5),
                            px(offset),
                            !crate::motion::reduce_motion(),
                        );
                    }
                });
            }
        });
    }
    {
        let user_interacted_scroll = user_interacted_scroll.clone();
        let open_settle_gen = open_settle_gen.clone();
        effect(move || {
            if let Some(sequence) = jump_to_message.get() {
                if let Some(index) = position_for(&|entry| {
                    entry.kind == EntryKind::User && entry.last_sequence == sequence
                }) {
                    user_interacted_scroll.set(true);
                    opening_settle.set(false);
                    open_settle_gen.set(open_settle_gen.get().wrapping_add(1));
                    list_ref.scroll_to_index(
                        index as u32,
                        Percentage(0.0),
                        px(0.0),
                        !crate::motion::reduce_motion(),
                    );
                }
                jump_to_message.set(None);
            }
        });
    }
    effect(move || {
        if !find_open.get() {
            find_query.set(String::new());
            find_cursor.set(0);
        }
    });
    {
        let user_interacted_scroll = user_interacted_scroll.clone();
        let open_settle_gen = open_settle_gen.clone();
        let platform_scrolled_node = platform_scrolled_node.clone();
        let last_scroll_metrics = last_scroll_metrics.clone();
        let last_open_snap = last_open_snap.clone();
        effect(move || {
            active.get();
            find_query.set(String::new());
            find_cursor.set(0);
            reveal.set(None);
            away_from_end.set(false);
            user_interacted_scroll.set(false);
            platform_scrolled_node.set(None);
            last_scroll_metrics.set(None);
            last_open_snap.set(None);
            opening_settle.set(true);
            open_settle_gen.set(open_settle_gen.get().wrapping_add(1));
        });
    }
    {
        let prev_session_keys: Rc<RefCell<(Option<String>, std::collections::HashSet<String>)>> =
            Rc::new(RefCell::new((None, std::collections::HashSet::new())));
        let user_interacted_scroll = user_interacted_scroll.clone();
        let open_settle_gen = open_settle_gen.clone();
        let platform_scrolled_node = platform_scrolled_node.clone();
        let last_scroll_metrics = last_scroll_metrics.clone();
        let last_open_snap = last_open_snap.clone();
        effect(move || {
            let current_active = active.get();
            let current_keys: std::collections::HashSet<String> = visible.with(|indices| {
                source.with(|entries| {
                    indices
                        .iter()
                        .filter_map(|&index| entries.get(index))
                        .map(|entry| {
                            entry
                                .render_key
                                .as_deref()
                                .unwrap_or(entry.id.as_str())
                                .to_owned()
                        })
                        .collect()
                })
            });
            let mut prev = prev_session_keys.borrow_mut();
            let same_session = prev.0 == current_active;
            let disjoint_replacement = same_session
                && !prev.1.is_empty()
                && !current_keys.is_empty()
                && prev.1.is_disjoint(&current_keys);
            prev.0 = current_active;
            prev.1 = current_keys;
            drop(prev);
            if disjoint_replacement
                && !user_interacted_scroll.get()
                && !away_from_end.get_untracked()
            {
                platform_scrolled_node.set(None);
                last_scroll_metrics.set(None);
                last_open_snap.set(None);
                opening_settle.set(true);
                open_settle_gen.set(open_settle_gen.get().wrapping_add(1));
                list_reload_epoch.update(|epoch| *epoch = epoch.wrapping_add(1));
            }
        });
    }
    {
        let open_settle_gen = open_settle_gen.clone();
        let user_interacted_scroll = user_interacted_scroll.clone();
        effect(move || {
            let _active_id = active.get();
            let _epoch = list_reload_epoch.get();
            let ready = matches!(status.get(), ConversationState::Ready);
            let has_rows = has_visible_rows.get();
            if !opening_settle.get_untracked() || user_interacted_scroll.get() {
                return;
            }
            let generation = open_settle_gen.get().wrapping_add(1);
            open_settle_gen.set(generation);
            if !ready || !has_rows {
                return;
            }
            let open_settle_gen = open_settle_gen.clone();
            let user_interacted_scroll = user_interacted_scroll.clone();
            set_timeout(
                std::time::Duration::from_millis(SESSION_OPEN_SETTLE_MS),
                move || {
                    if open_settle_gen.get() == generation && !user_interacted_scroll.get() {
                        opening_settle.set(false);
                    }
                },
            );
        });
    }
    effect(move || {
        let rev = scroll_to_end_rev.get();
        if rev == 0 {
            return;
        }
        set_timeout(std::time::Duration::from_millis(16), move || {
            if scroll_to_end_rev.get_untracked() == rev {
                list_ref.scroll_to_end(!crate::motion::reduce_motion());
                away_from_end.set(false);
            }
        });
    });
    let find_reveal: Rc<dyn Fn(&str)> = Rc::new(move |id| {
        let query = find_query.with_untracked(|query| query.trim().to_lowercase());
        let open_detail = source.with_untracked(|entries| {
            entries
                .iter()
                .find(|entry| entry.id == id)
                .is_some_and(|entry| {
                    let matches = |value: &str| value.to_lowercase().contains(&query);
                    entry.kind == EntryKind::Reasoning && matches(&entry.body)
                        || entry.activity.as_ref().is_some_and(|activity| {
                            !matches(&entry.title)
                                && !matches(&activity.target)
                                && !activity.path.as_deref().is_some_and(matches)
                        })
                })
        });
        reveal_row(id, open_detail);
    });
    // A bottom-aligned transcript whose rendered rows fit inside the viewport
    // has zero scroll range (`content_size.height <= size.height`), so swiping
    // never fires `on_scroll` and `has_older` would be unreachable. Watch the
    // list's post-layout geometry and, once layout confirms the transcript
    // cannot scroll, fetch older pages automatically until either the list
    // overflows the viewport or history is exhausted.
    let last_scroll_unscrollable: Rc<Cell<Option<(nsh_core::NodeId, bool)>>> =
        Rc::new(Cell::new(None));
    let scroll_watch_rev = signal(0u64);
    {
        let last_scroll_unscrollable = last_scroll_unscrollable.clone();
        let last_scroll_metrics = last_scroll_metrics.clone();
        let user_interacted_scroll = user_interacted_scroll.clone();
        watch_scroll(
            move || list_ref.node(),
            move |event: &ScrollEvent| {
                let Some(node) = list_ref.node() else {
                    return;
                };
                let overflow = (event.content_size.height.0 - event.size.height.0).max(0.0);
                let gap = overflow - event.offset.y.0;
                last_scroll_metrics.set(Some(ScrollMetrics {
                    node,
                    offset_y: event.offset.y.0,
                    content_height: event.content_size.height.0,
                    viewport_height: event.size.height.0,
                }));
                if overflow <= 120.0 || gap <= 120.0 {
                    away_from_end.set(false);
                }
                let unscrollable = event.size.height.0 > 0.0
                    && event.content_size.height.0 - event.size.height.0 <= 1.0;
                if last_scroll_unscrollable.get() != Some((node, unscrollable)) {
                    last_scroll_unscrollable.set(Some((node, unscrollable)));
                    scroll_watch_rev.update(|rev| *rev = rev.wrapping_add(1));
                }
                if opening_settle.get_untracked()
                    && !user_interacted_scroll.get()
                    && event.size.height.0 > 0.0
                    && overflow > 0.0
                    && gap > 2.0
                {
                    open_bottom_rev.update(|rev| *rev = rev.wrapping_add(1));
                }
            },
        );
    }
    // Safety net during session-open settle: if an overlapping authoritative
    // reload or multi-pass measurement still leaves the platform scroll offset
    // short of `overflow` after layout settles (and the reader has not touched
    // the list), issue one non-animated `scroll_to_end(false)` to close the gap.
    {
        let open_bottom_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));
        let user_interacted_scroll = user_interacted_scroll.clone();
        let platform_scrolled_node = platform_scrolled_node.clone();
        let last_scroll_metrics = last_scroll_metrics.clone();
        let last_open_snap = last_open_snap.clone();
        effect(move || {
            let _rev = open_bottom_rev.get();
            if !opening_settle.get() || user_interacted_scroll.get() {
                open_bottom_gen.set(open_bottom_gen.get().wrapping_add(1));
                return;
            }
            let Some(node_at_schedule) = list_ref.node() else {
                return;
            };
            if platform_scrolled_node.get() != Some(node_at_schedule) {
                return;
            }
            let generation = open_bottom_gen.get().wrapping_add(1);
            open_bottom_gen.set(generation);
            let open_bottom_gen = open_bottom_gen.clone();
            let user_interacted_scroll = user_interacted_scroll.clone();
            let last_scroll_metrics = last_scroll_metrics.clone();
            let last_open_snap = last_open_snap.clone();
            spawn(async move {
                if list_ref.measure().await.is_none() {
                    return;
                }
                if open_bottom_gen.get() != generation
                    || !opening_settle.get_untracked()
                    || user_interacted_scroll.get()
                {
                    return;
                }
                let Some(current_node) = list_ref.node() else {
                    return;
                };
                if current_node != node_at_schedule {
                    return;
                }
                let Some(metrics) = last_scroll_metrics.get() else {
                    return;
                };
                if metrics.node != current_node || metrics.viewport_height <= 0.0 {
                    return;
                }
                let overflow = (metrics.content_height - metrics.viewport_height).max(0.0);
                let gap = overflow - metrics.offset_y;
                if overflow <= 0.0 || gap <= 2.0 {
                    return;
                }
                let snap_key = (
                    current_node,
                    overflow.round() as i32,
                    metrics.offset_y.round() as i32,
                );
                if last_open_snap.get() == Some(snap_key) {
                    return;
                }
                last_open_snap.set(Some(snap_key));
                list_ref.scroll_to_end(false);
                away_from_end.set(false);
            });
        });
    }
    let last_auto_older_snapshot: AutoOlderSnapshot = Rc::new(RefCell::new(None));
    let auto_older_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));
    {
        let component_owner = Owner::current();
        let on_load_older = on_load_older.clone();
        let last_scroll_unscrollable = last_scroll_unscrollable.clone();
        let last_auto_older_snapshot = last_auto_older_snapshot.clone();
        let auto_older_gen = auto_older_gen.clone();
        effect(move || {
            let _active_id = active.get();
            let more = has_older.get();
            let loading = loading_older.get();
            let syncing = timeline_syncing.get();
            let online = connection.get() == ConnectionState::Online;
            let _watch_rev = scroll_watch_rev.get();
            let visible_len = visible.with(|indices| {
                let _first_id = indices.first().and_then(|&index| {
                    source.with(|entries| entries.get(index).map(|entry| entry.id.clone()))
                });
                indices.len()
            });
            if !more || visible_len == 0 {
                *last_auto_older_snapshot.borrow_mut() = None;
                auto_older_gen.set(auto_older_gen.get().wrapping_add(1));
                return;
            }
            if loading || syncing || !online {
                auto_older_gen.set(auto_older_gen.get().wrapping_add(1));
                return;
            }
            let Some(node_at_schedule) = list_ref.node() else {
                return;
            };
            let generation = auto_older_gen.get().wrapping_add(1);
            auto_older_gen.set(generation);
            let on_load_older = on_load_older.clone();
            let last_scroll_unscrollable = last_scroll_unscrollable.clone();
            let last_auto_older_snapshot = last_auto_older_snapshot.clone();
            let auto_older_gen = auto_older_gen.clone();
            spawn(async move {
                // Wait for the current commit's layout and `sync_watches` to
                // settle so `last_scroll_unscrollable` reflects the rows now on
                // screen rather than a shorter previous render.
                if list_ref.measure().await.is_none() {
                    return;
                }
                if auto_older_gen.get() != generation {
                    return;
                }
                if !has_older.get_untracked()
                    || loading_older.get_untracked()
                    || timeline_syncing.get_untracked()
                    || connection.get_untracked() != ConnectionState::Online
                {
                    return;
                }
                let Some(current_node) = list_ref.node() else {
                    return;
                };
                if current_node != node_at_schedule {
                    return;
                }
                if last_scroll_unscrollable.get() != Some((current_node, true)) {
                    *last_auto_older_snapshot.borrow_mut() = None;
                    return;
                }
                let (cur_len, cur_first_id) = visible.with_untracked(|indices| {
                    let first_id = indices.first().and_then(|&index| {
                        source.with_untracked(|entries| {
                            entries.get(index).map(|entry| entry.id.clone())
                        })
                    });
                    (indices.len(), first_id)
                });
                if cur_len == 0 {
                    return;
                }
                let snapshot = (active.get_untracked(), cur_len, cur_first_id);
                if *last_auto_older_snapshot.borrow() == Some(snapshot.clone()) {
                    return;
                }
                *last_auto_older_snapshot.borrow_mut() = Some(snapshot);
                // Run the host callback under the component's owner rather than
                // this effect's ephemeral run owner: `on_load_older` sets
                // `loading_older`, which re-runs and disposes the effect run
                // and would otherwise cancel tasks spawned inside the callback.
                component_owner.run(|| on_load_older());
            });
        });
    }
    view()
        .flex_1()
        .min_h(px(0.0))
        .child(when(
            move || active.get().is_none(),
            move || {
                let on_new = on_new.clone();
                surface::empty_state(
                    icon!("message-square"),
                    copy::text("No session open", "没有打开的会话", "沒有開啟的工作階段"),
                    copy::text(
                        "Pick one from the sessions page, or start a new one.",
                        "从会话页选择一个，或者新建一个。",
                        "從工作階段頁選擇一個，或者新增一個。",
                    ),
                )
                .child(
                    action::tonal(
                        copy::text("New session", "新建会话", "新增工作階段"),
                        move || on_new(),
                    )
                    .mt(px(theme::SPACING_SM)),
                )
            },
        ))
        .child(when(
            move || active.get().is_some() && visible.with(Vec::is_empty),
            move || {
                dynamic({
                    let on_refresh = on_refresh.clone();
                    move || match status.get() {
                        ConversationState::Loading => {
                            conversation_loading_skeleton().into_element()
                        }
                        ConversationState::Ready if bot_chat_active.get() => {
                            // Rendered by `bot_chat_identity_overlay` so the centered
                            // Bot hero can spring smoothly into the top floating header.
                            view().flex_1().w_full().into_element()
                        }
                        ConversationState::Ready => surface::empty_state(
                            icon!("message-square"),
                            copy::text("No messages yet", "还没有消息", "還沒有訊息"),
                            copy::text(
                                "Write the first one below.",
                                "在下方写下第一条消息。",
                                "在下方寫下第一則訊息。",
                            ),
                        )
                        .into_element(),
                        ConversationState::Failed(error) => {
                            let on_refresh = on_refresh.clone();
                            surface::empty_state(
                                icon!("triangle-alert"),
                                error,
                                copy::text(
                                    "The conversation could not be read.",
                                    "无法读取这个会话。",
                                    "無法讀取這個工作階段。",
                                ),
                            )
                            .child(
                                action::tonal(copy::text("Retry", "重试", "重試"), move || {
                                    on_refresh()
                                })
                                .mt(px(theme::SPACING_SM)),
                            )
                            .into_element()
                        }
                    }
                })
            },
        ))
        .child(when(
            move || !visible.with(Vec::is_empty),
            move || {
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex_col()
                    .child(when(move || find_open.get(), {
                        let close = find_open;
                        let find_reveal = find_reveal.clone();
                        // The bar floats over the page, so the find bar clears
                        // it here unless a sibling strip above has already taken
                        // that room. It also sits above the glass: the band
                        // blurs what passes under it, and a field being typed
                        // into must not be under it.
                        move || {
                            view()
                                .z_index(2)
                                .w_full()
                                .flex_shrink_0()
                                .style_when(
                                    move || !sibling_strip_above.get(),
                                    move |style| {
                                        style.pt(px(top_bar_inset_for(bot_chat_active.get())))
                                    },
                                )
                                .child(find_bar(
                                    find_query,
                                    find_matches,
                                    find_cursor,
                                    find_reveal.clone(),
                                    close,
                                ))
                        }
                    }))
                    .child(when(move || has_pinned_cards.get(), {
                        let on_ui_surface = host.on_ui_surface.clone();
                        let on_open_sheet: Rc<dyn Fn(crate::ui::smart_card::SmartCardModel)> =
                            Rc::new(move |card| smart_card_sheet_model.set(Some(card)));
                        move || {
                            let clear_bar = move || !sibling_strip_above.get() && !find_open.get();
                            let on_ui_surface = on_ui_surface.clone();
                            let on_open_sheet = on_open_sheet.clone();
                            view()
                                .z_index(2)
                                .w_full()
                                .flex_shrink_0()
                                .style_when(clear_bar, move |style| {
                                    style.pt(px(top_bar_inset_for(bot_chat_active.get())))
                                })
                                .child(dynamic(move || {
                                    crate::ui::smart_card::pinned_smart_cards_strip(
                                        pinned_cards.get(),
                                        on_ui_surface.clone(),
                                        on_open_sheet.clone(),
                                    )
                                    .into_element()
                                }))
                        }
                    }))
                    // The older messages come by themselves: scrolling near the
                    // top of what is loaded asks for the next page, and the
                    // list's dedicated header slot holds the loading animation
                    // directly below `content_padding_top`. Keeping the loader
                    // in the header (outside the keyed item array) and opting
                    // into `on_load_more_at_start` lets `nsh-core` anchor the
                    // first message row even at `offset == 0` when older pages
                    // are prepended above it.
                    .child({
                        let actions = row_actions.clone();
                        let entrance_tracker = entrance_tracker.clone();
                        let on_load_older = on_load_older.clone();
                        let platform_scrolled_node = platform_scrolled_node.clone();
                        let user_interacted_scroll = user_interacted_scroll.clone();
                        let open_settle_gen = open_settle_gen.clone();
                        view()
                            .relative()
                            .flex_1()
                            .min_h(px(0.0))
                            .child(each(
                                list_session_key,
                                |key| key.clone(),
                                move |_, _| {
                                    let actions = actions.clone();
                                    let entrance_tracker = entrance_tracker.clone();
                                    let on_load_older_start = on_load_older.clone();
                                    let on_load_older_prefetch = on_load_older.clone();
                                    let on_load_older_scroll = on_load_older.clone();
                                    let on_load_older_drag = on_load_older.clone();
                                    let platform_scrolled_node = platform_scrolled_node.clone();
                                    let user_interacted_scroll_scroll =
                                        user_interacted_scroll.clone();
                                    let user_interacted_scroll_drag =
                                        user_interacted_scroll.clone();
                                    let open_settle_gen = open_settle_gen.clone();
                                    list(
                                        move || visible.with(Vec::len),
                                        move |at: Position| entry_row(at, actions.clone()),
                                    )
                                    .header(when(
                                        move || show_older_row.get(),
                                        move || older_history_row(loading_older),
                                    ))
                                    .keys(move || {
                                        let active_id = active.get_untracked();
                                        visible.with(|indices| {
                                            source.with(|entries| {
                                                let mut keys = Vec::with_capacity(indices.len());
                                                let mut observed =
                                                    Vec::with_capacity(indices.len());
                                                for &index in indices {
                                                    let Some(entry) = entries.get(index) else {
                                                        continue;
                                                    };
                                                    let key = entry
                                                        .render_key
                                                        .as_deref()
                                                        .unwrap_or(entry.id.as_str());
                                                    observed.push(crate::motion::ObservedRow {
                                                        key,
                                                        turn_id: entry.turn_id.as_str(),
                                                        is_agent: entry.kind == EntryKind::Agent,
                                                        streaming: entry.streaming,
                                                        is_generating: entry.kind
                                                            == EntryKind::Generating,
                                                    });
                                                    keys.push(key.to_owned());
                                                }
                                                entrance_tracker.observe_snapshot(
                                                    active_id.as_deref(),
                                                    &observed,
                                                );
                                                keys
                                            })
                                        })
                                    })
                                    .estimated_item_size(px(108.0))
                                    .element_ref(&list_ref)
                                    .test_id("transcript")
                                    .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
                                    .alignment(ListAlignment::Bottom)
                                    .follow_end(px(120.0))
                                    .follow_end_animated(move || {
                                        !crate::motion::reduce_motion()
                                            && !opening_settle.get()
                                            && !any_streaming.get()
                                    })
                                    .load_more_at_start_threshold(0.35)
                                    .on_load_more_at_start(move || {
                                        if has_older.get_untracked()
                                            && !loading_older.get_untracked()
                                            && !timeline_syncing.get_untracked()
                                            && connection.get_untracked() == ConnectionState::Online
                                        {
                                            on_load_older_start();
                                        }
                                    })
                                    // Proactive lookahead (`nsh 0.10.0`): while the
                                    // reader scrolls upward toward older history,
                                    // `on_prefetch` reports rows past the top of
                                    // the render window. Reaching index `0` only
                                    // occurs when traveling upward (`lead < 0`), so
                                    // starting the older-page fetch here loads the
                                    // next page before reaching `OLDER_TRIGGER`,
                                    // and upcoming remote Markdown images warm at
                                    // lowest priority before scrolling into view.
                                    .on_prefetch(move |range: &std::ops::RangeInclusive<usize>| {
                                        if *range.start() == 0
                                            && has_older.get_untracked()
                                            && !loading_older.get_untracked()
                                            && !timeline_syncing.get_untracked()
                                            && connection.get_untracked() == ConnectionState::Online
                                        {
                                            on_load_older_prefetch();
                                        }
                                        visible.with_untracked(|indices| {
                                            source.with_untracked(|entries| {
                                                for row_index in range.clone() {
                                                    let Some(&entry_index) = indices.get(row_index)
                                                    else {
                                                        continue;
                                                    };
                                                    let Some(entry) = entries.get(entry_index)
                                                    else {
                                                        continue;
                                                    };
                                                    if entry.kind != EntryKind::Agent
                                                        || !entry.body.contains("![")
                                                    {
                                                        continue;
                                                    }
                                                    for url in markdown_images(&entry.body) {
                                                        if url.starts_with("http") {
                                                            drop(
                                                                nsh_core::prelude::prefetch_image(
                                                                    url,
                                                                ),
                                                            );
                                                        }
                                                    }
                                                }
                                            });
                                        });
                                    })
                                    // The bar floats over the list rather than
                                    // sitting above it, so its height is the
                                    // list's own leading space: the first row
                                    // still clears the bar, while a message
                                    // scrolled up travels on under it. When the
                                    // group tabs or the connection strip are
                                    // shown they have taken that room already,
                                    // and the list starts under them.
                                    .content_padding_top(move || {
                                        if strip_above.get() {
                                            px(0.0)
                                        } else {
                                            px(top_bar_inset_for(bot_chat_active.get()))
                                        }
                                    })
                                    .content_padding_bottom(px(theme::SPACING_SM))
                                    .on_scroll(move |event: &ScrollEvent| {
                                        let overflow = (event.content_size.height.0
                                            - event.size.height.0)
                                            .max(0.0);
                                        let gap = overflow - event.offset.y.0;
                                        if let Some(node) = list_ref.node() {
                                            let first_for_node = platform_scrolled_node
                                                .replace(Some(node))
                                                != Some(node);
                                            if first_for_node
                                                && opening_settle.get_untracked()
                                                && !user_interacted_scroll_scroll.get()
                                                && event.size.height.0 > 0.0
                                                && overflow > 0.0
                                                && gap > 2.0
                                            {
                                                open_bottom_rev
                                                    .update(|rev| *rev = rev.wrapping_add(1));
                                            }
                                        }
                                        // Only a transcript with somewhere to go
                                        // offers the way back to its end. A page
                                        // holding one short message has no scroll
                                        // range at all, and the top padding alone
                                        // can make the arithmetic below come out
                                        // positive — which put a "jump to latest"
                                        // button on a page that was already at it.
                                        away_from_end.set(overflow > 120.0 && gap > 120.0);
                                        // Reading near the top is the ask: fetch the
                                        // next page then, not when a button is
                                        // pressed. `loading_older` is the guard, so
                                        // a scroll that keeps firing while the page
                                        // is in flight asks once.
                                        if event.offset.y.0 <= OLDER_TRIGGER
                                            && has_older.get_untracked()
                                            && !loading_older.get_untracked()
                                            && !timeline_syncing.get_untracked()
                                            && connection.get_untracked() == ConnectionState::Online
                                        {
                                            on_load_older_scroll();
                                        }
                                    })
                                    .on_scroll_drag_start(move |offset: &Point<Points>| {
                                        user_interacted_scroll_drag.set(true);
                                        if opening_settle.get_untracked() {
                                            opening_settle.set(false);
                                            open_settle_gen
                                                .set(open_settle_gen.get().wrapping_add(1));
                                        }
                                        if offset.y.0 <= OLDER_TRIGGER
                                            && has_older.get_untracked()
                                            && !loading_older.get_untracked()
                                            && !timeline_syncing.get_untracked()
                                            && connection.get_untracked() == ConnectionState::Online
                                        {
                                            on_load_older_drag();
                                        }
                                    })
                                    .flex_1()
                                },
                            ))
                            // The transcript runs out under the prompt card
                            // rather than being cut by it. The top needs no
                            // strip of its own: the glass over the page does
                            // that, and a second band would only darken it.
                            .child(edge_fade())
                            .child(when(
                                move || away_from_end.get() && !find_open.get(),
                                move || {
                                    crate::motion::bind_fade_rise(
                                        view()
                                            .absolute()
                                            .bottom(px(theme::SPACING_MD))
                                            .right(px(theme::SPACING_LG))
                                            .child(
                                                surface::round_button(
                                                    icon!("chevron-down"),
                                                    copy::text(
                                                        "Jump to latest",
                                                        "跳到最新消息",
                                                        "跳到最新訊息",
                                                    ),
                                                    move || {
                                                        list_ref.scroll_to_end(
                                                            !crate::motion::reduce_motion(),
                                                        );
                                                        away_from_end.set(false);
                                                    },
                                                )
                                                .bg(theme::block_surface)
                                                .border_1()
                                                .border_color(theme::hairline)
                                                .shadow_md(),
                                            ),
                                        crate::motion::JUMP_BUTTON_REVEAL_MS,
                                        crate::motion::JUMP_BUTTON_REVEAL_OFFSET_PT,
                                    )
                                },
                            ))
                    })
            },
        ))
}

fn visible_timeline(entries: &[TimelineEntry]) -> Vec<usize> {
    let mut headers = std::collections::HashMap::new();
    let mut visible = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let shown = entry
            .parent_id
            .as_deref()
            .is_none_or(|id| headers.get(id).copied().unwrap_or(false));
        if matches!(
            entry.kind,
            EntryKind::ProcessHeader | EntryKind::ActivityGroup
        ) {
            headers.insert(entry.id.as_str(), shown && entry.expanded);
        }
        if shown {
            visible.push(index);
        }
    }
    visible
}

fn is_visible_bot_entry(entry: &TimelineEntry) -> bool {
    matches!(
        entry.kind,
        EntryKind::User
            | EntryKind::Agent
            | EntryKind::Generating
            | EntryKind::Notice
            | EntryKind::Error
            | EntryKind::Permission
            | EntryKind::Question
            | EntryKind::UiSurface
    )
}

fn has_visible_bot_timeline(entries: &[TimelineEntry]) -> bool {
    entries.iter().any(is_visible_bot_entry)
}

/// Visible rows for a direct Bot chat: conversational messages, typing bubble,
/// structured system event pills, errors, approvals/questions, and smart cards.
/// Never surfaces project-session process headers, raw tool/activity folds,
/// reasoning blocks, or git diff summaries.
fn visible_bot_timeline(entries: &[TimelineEntry]) -> Vec<usize> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| is_visible_bot_entry(entry).then_some(index))
        .collect()
}

/// The text a find searches in one row: what the row actually shows, so a hit
/// is a word the reader can see.
fn searchable_text(entry: &TimelineEntry) -> String {
    let mut text = entry.title.clone();
    if !entry.body.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&entry.body);
    }
    if let Some(activity) = entry.activity.as_ref() {
        for part in std::iter::once(&activity.target)
            .chain(activity.path.as_ref())
            .chain(activity.details.iter().map(|detail| &detail.text))
        {
            if !part.is_empty() {
                text.push('\n');
                text.push_str(part);
            }
        }
    }
    text
}

fn searchable_match(entry: &TimelineEntry, query: &str) -> bool {
    let matches = |value: &str| value.to_lowercase().contains(query);
    !matches!(
        entry.kind,
        EntryKind::ProcessHeader
            | EntryKind::ActivityGroup
            | EntryKind::Generating
            | EntryKind::Changes
    ) && (matches(&entry.title)
        || matches(&entry.body)
        || entry.activity.as_ref().is_some_and(|activity| {
            matches(&activity.target)
                || activity.path.as_deref().is_some_and(matches)
                || activity.details.iter().any(|detail| matches(&detail.text))
        }))
}

fn find_bar(
    query: Signal<String>,
    matches: Memo<Vec<String>>,
    cursor: Signal<usize>,
    reveal: Rc<dyn Fn(&str)>,
    close: Signal<bool>,
) -> impl IntoElement {
    let count = computed(move || {
        let total = matches.with(|matches| matches.len());
        if total == 0 {
            "0/0".to_owned()
        } else {
            format!(
                "{}/{}",
                cursor.with(|cursor| (*cursor).min(total - 1)) + 1,
                total
            )
        }
    });
    view()
        .w_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .pl(px(theme::SPACING_MD))
        .pr(px(theme::SPACING_SM))
        .pb(px(theme::SPACING_SM))
        .child(
            surface::field_pill()
                .flex_1()
                .min_w(px(0.0))
                .pr(px(theme::SPACING_MD))
                .mr(px(theme::SPACING_XS))
                .child(surface::field_glyph(icon!("search")))
                .child(
                    field::text_field_bare_with(
                        query,
                        copy::text("Find in conversation", "在会话中查找", "在工作階段中尋找"),
                        {
                            let reveal = reveal.clone();
                            move |_| {
                                cursor.set(0);
                                if let Some(id) = matches.with(|matches| matches.first().cloned()) {
                                    reveal(&id);
                                }
                            }
                        },
                    )
                    .auto_focus(true)
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full(),
                )
                .child(
                    text(move || count.get())
                        .flex_shrink_0()
                        .text_size(px(theme::font_micro()))
                        .text_color(theme::text_muted),
                ),
        )
        .child(find_step(true, matches, cursor, reveal.clone()))
        .child(find_step(false, matches, cursor, reveal))
        .child(surface::ghost_button(
            icon!("x"),
            copy::text("Close", "关闭", "關閉"),
            move || {
                close.set(false);
                dismiss_keyboard();
            },
        ))
}

fn find_step(
    previous: bool,
    matches: Memo<Vec<String>>,
    cursor: Signal<usize>,
    reveal: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    surface::ghost_button(
        if previous {
            icon!("chevron-up")
        } else {
            icon!("chevron-down")
        },
        if previous {
            copy::text("Previous match", "上一个匹配", "上一個符合")
        } else {
            copy::text("Next match", "下一个匹配", "下一個符合")
        },
        move || {
            let total = matches.with(|matches| matches.len());
            if total == 0 {
                return;
            }
            let next = if previous {
                (cursor.get_untracked() + total - 1) % total
            } else {
                (cursor.get_untracked() + 1) % total
            };
            cursor.set(next);
            if let Some(id) = matches.with(|matches| matches.get(next).cloned()) {
                reveal(&id);
            }
        },
    )
    .disabled(move || matches.with(Vec::is_empty))
}

pub(super) fn empty_hint(message: &'static str) -> impl IntoElement {
    view().flex_1().items_center().justify_center().child(
        text(message)
            .text_size(px(theme::font_detail()))
            .text_color(theme::text_muted),
    )
}

/// Calm native conversation skeleton shown while a cold session's transcript
/// is loading, driven purely on the platform animation clock.
fn conversation_loading_skeleton() -> impl IntoElement {
    use nsh_core::element::{Animation, Timing};

    const PULSE_LAP_MS: f32 = 1400.0;
    const PULSE_STOPS: usize = 24;

    let moving = !crate::motion::reduce_motion();
    let phase = animated_value(0.0);
    if moving {
        Animation::timing(&phase, 1.0, Timing::new(PULSE_LAP_MS, Easing::Linear))
            .looped(None)
            .start();
    }
    let stops: Vec<f32> = (0..=PULSE_STOPS)
        .map(|step| step as f32 / PULSE_STOPS as f32)
        .collect();
    let shimmer_bar = move |bar: View, offset: f32| -> View {
        if moving {
            let levels: Vec<f32> = stops
                .iter()
                .map(|&stop| {
                    let p = (stop - offset).rem_euclid(1.0);
                    let wave = 0.5 + 0.5 * (p * std::f32::consts::TAU).cos();
                    0.38 + 0.46 * wave
                })
                .collect();
            bar.bind_opacity(&phase.interpolate(&stops, &levels))
        } else {
            bar.opacity(0.6)
        }
    };

    view()
        .test_id("conversation-loading-skeleton")
        .flex_1()
        .w_full()
        .px(px(theme::SPACING_LG))
        .pt(px(84.0))
        .pb(px(theme::SPACING_XL))
        .flex_col()
        .justify_between()
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(theme::SPACING_LG))
                .child(
                    view().w_full().flex_row().justify_end().child(shimmer_bar(
                        view()
                            .w(px(176.0))
                            .h(px(34.0))
                            .rounded(px(16.0))
                            .bg(theme::fill),
                        0.0,
                    )),
                )
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(theme::SPACING_SM))
                        .child(shimmer_bar(
                            view()
                                .w(px(96.0))
                                .h(px(14.0))
                                .rounded_full()
                                .bg(theme::fill),
                            0.12,
                        ))
                        .child(shimmer_bar(
                            view().w_full().h(px(12.0)).rounded_full().bg(theme::fill),
                            0.24,
                        ))
                        .child(shimmer_bar(
                            view()
                                .w(px(236.0))
                                .h(px(12.0))
                                .rounded_full()
                                .bg(theme::fill),
                            0.36,
                        ))
                        .child(shimmer_bar(
                            view()
                                .w(px(168.0))
                                .h(px(12.0))
                                .rounded_full()
                                .bg(theme::fill),
                            0.48,
                        )),
                )
                .child(
                    view().w_full().flex_row().justify_end().child(shimmer_bar(
                        view()
                            .w(px(132.0))
                            .h(px(30.0))
                            .rounded(px(16.0))
                            .bg(theme::fill),
                        0.60,
                    )),
                )
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(theme::SPACING_SM))
                        .child(shimmer_bar(
                            view()
                                .w(px(210.0))
                                .h(px(12.0))
                                .rounded_full()
                                .bg(theme::fill),
                            0.72,
                        ))
                        .child(shimmer_bar(
                            view()
                                .w(px(144.0))
                                .h(px(12.0))
                                .rounded_full()
                                .bg(theme::fill),
                            0.84,
                        )),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(theme::SPACING_SM))
                .child(crate::ui::activity::spinner(14.0, theme::text_muted))
                .child(
                    text(copy::text(
                        "Loading conversation…",
                        "正在加载会话…",
                        "正在載入工作階段…",
                    ))
                    .text_size(px(theme::font_detail()))
                    .text_color(theme::text_muted),
                ),
        )
}

fn known_inline_entities(
    host: &SessionHost,
) -> Memo<Vec<crate::ui::inline_token::KnownInlineEntity>> {
    let runtime_options = host.runtime_options;
    let sidebar_bots = host.bot.sidebar_bots;
    let sessions = host.sessions;
    computed(move || {
        use crate::ui::inline_token::{InlineTokenKind, KnownInlineEntity};
        let mut out = Vec::new();
        let mut seen_agents = std::collections::HashSet::<String>::new();
        runtime_options.with(|options| {
            for option in options {
                let name = option.agent.trim();
                let id = option.agent_id.trim();
                if !name.is_empty() && seen_agents.insert(name.to_ascii_lowercase()) {
                    out.push(KnownInlineEntity {
                        kind: InlineTokenKind::Agent,
                        name: name.to_string(),
                        target: format!("vibex://agent/{id}"),
                        agent_identity: Some(id.to_string()),
                        avatar_svg: None,
                    });
                }
                if !id.is_empty() && seen_agents.insert(id.to_ascii_lowercase()) {
                    out.push(KnownInlineEntity {
                        kind: InlineTokenKind::Agent,
                        name: id.to_string(),
                        target: format!("vibex://agent/{id}"),
                        agent_identity: Some(id.to_string()),
                        avatar_svg: None,
                    });
                }
            }
        });
        sidebar_bots.with(|bots| {
            for bot in bots {
                let name = bot.name.trim();
                if !name.is_empty() {
                    out.push(KnownInlineEntity {
                        kind: InlineTokenKind::Bot,
                        name: name.to_string(),
                        target: format!("vibex://bot/{}", bot.bot_id),
                        agent_identity: None,
                        avatar_svg: bot.avatar_svg.clone(),
                    });
                }
            }
        });
        sessions.with(|items| {
            for session in items {
                let title = session.title.trim();
                if !title.is_empty() {
                    out.push(KnownInlineEntity {
                        kind: InlineTokenKind::Session,
                        name: title.to_string(),
                        target: format!("vibex://session/{}", session.id),
                        agent_identity: None,
                        avatar_svg: None,
                    });
                }
            }
        });
        out
    })
}

fn inline_token_activator(
    host: &SessionHost,
    pager: Pager,
    tab: Signal<WorkbenchTab>,
    smart_card_sheet_model: Signal<Option<crate::ui::smart_card::SmartCardModel>>,
) -> crate::ui::inline_token::InlineTokenAction {
    let sessions = host.sessions;
    let timeline = host.timeline;
    let attachments = host.attachments;
    let sidebar_bots = host.bot.sidebar_bots;
    let bot_banner = host.bot.chat.banner;
    let draft = host.draft;
    let on_select = host.on_select.clone();
    let on_select_bot = host.bot.on_select_bot.clone();
    let on_open_files = host.on_open_files.clone();
    let on_open_file = host.on_open_file.clone();
    let on_open_attachment = host.on_open_attachment.clone();

    Rc::new(move |token| {
        use crate::ui::inline_token::InlineTokenKind;
        crate::motion::tick();
        match token.kind {
            InlineTokenKind::Image => {
                let target = token.target.trim();
                let label = token.label.trim();
                let image_index = target
                    .strip_prefix("vibex-image://")
                    .and_then(|s| s.parse::<usize>().ok())
                    .or_else(|| {
                        label
                            .strip_prefix("Image #")
                            .and_then(|s| s.parse::<usize>().ok())
                    });
                let found = attachments
                    .with_untracked(|items| {
                        items
                            .iter()
                            .find(|item| {
                                (!target.is_empty() && item.uri == target)
                                    || (!label.is_empty() && item.label == label)
                            })
                            .or_else(|| {
                                image_index
                                    .and_then(|idx| idx.checked_sub(1).and_then(|i| items.get(i)))
                            })
                            .cloned()
                    })
                    .or_else(|| {
                        timeline.with_untracked(|entries| {
                            entries
                                .iter()
                                .rev()
                                .flat_map(|entry| entry.attachments.iter())
                                .find(|item| {
                                    (!target.is_empty() && item.uri == target)
                                        || (!label.is_empty() && item.label == label)
                                })
                                .cloned()
                                .or_else(|| {
                                    let idx = image_index?.checked_sub(1)?;
                                    entries
                                        .iter()
                                        .rev()
                                        .find_map(|entry| entry.attachments.get(idx).cloned())
                                })
                        })
                    });
                if let Some(item) = found {
                    on_open_attachment(&item);
                } else if !bot_banner.with_untracked(Option::is_some)
                    && !target.is_empty()
                    && !target.starts_with("vibex-image://")
                    && !target.starts_with("http://")
                    && !target.starts_with("https://")
                {
                    let path = vibex_ui::decode_file_uri_or_str(target);
                    if !path.is_empty() {
                        on_open_files();
                        on_open_file(&path, None);
                        tab.set(WorkbenchTab::Files);
                        pager.open(ShellPage::Workbench);
                    }
                }
            }
            InlineTokenKind::File => {
                if bot_banner.with_untracked(Option::is_some) {
                    return;
                }
                let trimmed = token.target.trim();
                let path = vibex_ui::local_path_string_from_file_uri(trimmed)
                    .or_else(|| trimmed.strip_prefix("vibex://file/").map(str::to_string))
                    .unwrap_or_else(|| trimmed.to_string());
                if !path.is_empty() {
                    on_open_files();
                    on_open_file(&path, None);
                    tab.set(WorkbenchTab::Files);
                    pager.open(ShellPage::Workbench);
                }
            }
            InlineTokenKind::Session | InlineTokenKind::Task => {
                let session_id = token
                    .target
                    .trim()
                    .strip_prefix("vibex://session/")
                    .map(str::to_string)
                    .or_else(|| {
                        let needle = token.label.trim();
                        sessions.with_untracked(|items| {
                            items
                                .iter()
                                .find(|s| s.id == needle || s.title.eq_ignore_ascii_case(needle))
                                .map(|s| s.id.clone())
                        })
                    });
                if let Some(id) = session_id {
                    on_select(&id);
                }
            }
            InlineTokenKind::Bot => {
                let bot_id = token
                    .target
                    .trim()
                    .strip_prefix("vibex://bot/")
                    .map(str::to_string)
                    .or_else(|| {
                        let needle = token.label.trim();
                        sidebar_bots.with_untracked(|bots| {
                            bots.iter()
                                .find(|b| b.bot_id == needle || b.name.eq_ignore_ascii_case(needle))
                                .map(|b| b.bot_id.clone())
                        })
                    });
                if let Some(id) = bot_id {
                    on_select_bot(&id);
                }
            }
            InlineTokenKind::Agent => {
                let insertion = format!("@{} ", token.label.trim());
                draft.update(|text| {
                    if !text.ends_with(&insertion) {
                        if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                            text.push(' ');
                        }
                        text.push_str(&insertion);
                    }
                });
            }
            InlineTokenKind::Command | InlineTokenKind::Skill => {
                let raw = token.raw.trim();
                let insertion = if !raw.is_empty() {
                    format!("{raw} ")
                } else if token.kind == InlineTokenKind::Command {
                    format!("/{} ", token.label.trim())
                } else {
                    format!("${} ", token.label.trim())
                };
                draft.update(|text| {
                    if !text.ends_with(&insertion) {
                        if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                            text.push(' ');
                        }
                        text.push_str(&insertion);
                    }
                });
            }
            InlineTokenKind::UiSurface => {
                let surface_id = token
                    .target
                    .trim()
                    .strip_prefix("vibex://ui/")
                    .unwrap_or(token.target.trim());
                let card = timeline.with_untracked(|entries| {
                    entries
                        .iter()
                        .rev()
                        .filter_map(|e| e.smart_card.as_ref())
                        .find(|card| {
                            (!surface_id.is_empty() && card.surface_id == surface_id)
                                || card.title.eq_ignore_ascii_case(token.label.trim())
                        })
                        .cloned()
                });
                if let Some(card) = card {
                    smart_card_sheet_model.set(Some(card));
                }
            }
            InlineTokenKind::Paste => {
                let value = if !token.raw.trim().is_empty() {
                    token.raw.clone()
                } else {
                    token.label.clone()
                };
                drop(set_clipboard_text(value));
            }
        }
    })
}

#[derive(Clone)]
struct TranscriptActions {
    toggle_turn: Rc<dyn Fn(&str)>,
    toggle_detail: ToggleDetail,
    retry_activity_image: ToggleDetail,
    fork: Rc<dyn Fn(i64)>,
    editable_sequence: Signal<i64>,
    edit: EditMessage,
    attachment: OpenAttachment,
    jump: Signal<Option<i64>>,
    entries: Signal<Vec<TimelineEntry>>,
    visible: Memo<Vec<usize>>,
    row_structure: Memo<Vec<(EntryKind, bool)>>,
    reveal: RevealRow,
    open_file: Rc<dyn Fn(&str)>,
    /// The clock every working mark in the transcript turns by.
    clock: crate::ui::activity::ActivityClock,
    /// Tracks which newly arriving live rows qualify for a one-shot entrance.
    entrance: crate::motion::LiveRowEntranceTracker,
    /// A signal that changes once a second while a turn is running, so the
    /// elapsed label on a working fold is rebuilt while the Agent works
    /// instead of only when some other event redraws the row.
    tick: Signal<u64>,
    /// What the find bar is looking for, and which hit it is on. Every row
    /// reads it: the matched words are marked where they sit, and the row
    /// holding the current hit paints it stronger than the rest.
    find: FindMarking,
    resolving: Signal<bool>,
    on_ui_surface: crate::ui::smart_card::SmartCardAction,
    open_smart_card_sheet: Rc<dyn Fn(crate::ui::smart_card::SmartCardModel)>,
    known_entities: Memo<Vec<crate::ui::inline_token::KnownInlineEntity>>,
    on_activate_inline_token: crate::ui::inline_token::InlineTokenAction,
    bot_chat_active: Memo<bool>,
}

/// The find bar's query, as the rows read it.
#[derive(Clone, Copy)]
struct FindMarking {
    query: Signal<String>,
    /// The row the bar is on, so its own hits are painted stronger.
    active_row: Memo<Option<String>>,
}

/// The line a working row is named on.
/// How near the top of the transcript the reader scrolls before the older
/// messages are asked for. A few rows of lead, so the page is already there by
/// the time the finger reaches the first one.
const OLDER_TRIGGER: f32 = 240.0;

const STEP_HEIGHT: f32 = 38.0;
/// The column a turn's rail and its nodes take.
const RAIL_SLOT: f32 = 20.0;
/// A node on the rail: the glyph of one step.
const RAIL_NODE: f32 = 20.0;
/// The gap the rail keeps from a node.
const RAIL_GAP: f32 = 2.0;

/// How one working row hangs on its turn's rail. A turn's work is a fold and
/// the rows under it; the rail runs from the fold through each of them, so
/// they read as one run however many rows it takes.
#[derive(Clone, Copy)]
struct Rail {
    /// The row is inside a fold: the rail reaches it from above.
    above: Memo<bool>,
    /// The row after it is inside one too: the rail goes on below.
    below: Memo<bool>,
}

/// Whether a row opens prose rather than continuing a run of calls.
///
/// A fold's rows are its calls and the paragraphs between them; the rail is the
/// line that ties the calls together, so it ends where a paragraph starts and
/// picks up again after it.
fn starts_prose(entry: &TimelineEntry) -> bool {
    matches!(entry.kind, EntryKind::Agent | EntryKind::Reasoning)
}

/// The strip the transcript fades out in at its foot.
fn edge_fade() -> impl IntoElement {
    // The strip fades the page's own tone, which is the tone the conversation
    // is drawn on: a fade from the flat background left a paler band at the
    // end of the list wherever the page took its stepped tone.
    edge_fade_between(
        false,
        16.0,
        theme::page_adaptive,
        theme::page_clear_adaptive,
    )
}

/// The glass the conversation passes under at the top of the page.
///
/// The bar above is three floating panes, not a strip, so what a message meets
/// on its way up is this band: the page's tone over a blur of whatever lies
/// behind it, both thinning out downwards. A message runs into the blur, keeps
/// showing through it, and is gone only at the very top — where the page's own
/// tone alone would cut the transcript off on a hard line at the bar's edge.
///
/// The tone and the blur are one view, so the mask that fades the band fades
/// both together and there is no seam where one stops and the other goes on.
fn top_glass(bot_chat_active: Memo<bool>) -> impl IntoElement {
    // From the top of the page (the status bar included) past the bar's lower
    // edge, with room under it for the fade to run out: the band is taller than
    // the bar so the transition is a long one rather than a short edge.
    let height = move || px(top_bar_inset_for(bot_chat_active.get()) + theme::SPACING_LG * 3.0);
    view()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .h(height)
        // Over the transcript, under the bar's controls.
        .z_index(1)
        .bg(theme::block_page_veil_adaptive())
        .backdrop_blur(px(TOP_GLASS_BLUR))
        // The tone and the blur hold only through the status bar's band and
        // then let go slowly: the fade runs across most of the band's height,
        // so a message surfaces out of the glass gradually instead of crossing
        // a short edge, and is fully itself before the bar's lower rim.
        .mask_linear(
            deg(180.0),
            [
                (black(), percentage(0.0)),
                (black(), percentage(0.08)),
                (transparent_black(), percentage(0.86)),
            ],
        )
        .pointer_events(PointerEvents::None)
}

/// How much the top band blurs what passes under it.
const TOP_GLASS_BLUR: f32 = 18.0;

/// The space the bar takes at the top of the conversation: the status bar and
/// the floating controls over it.
fn top_bar_inset() -> f32 {
    top_bar_inset_for(false)
}

fn top_bar_inset_for(is_bot_chat: bool) -> f32 {
    safe_area().top.0
        + if is_bot_chat {
            crate::screens::bot_chat::BOT_HEADER_HEIGHT
        } else {
            theme::HEADER_HEIGHT
        }
}

/// A strip that fades `opaque` into `clear` at one edge of the surface it
/// overlays, so content runs out under the band above or below it instead of
/// being cut by a rule. `top` puts the opaque end at the top.
fn edge_fade_between(
    top: bool,
    height: f32,
    opaque: fn() -> AdaptiveColor,
    clear: fn() -> AdaptiveColor,
) -> impl IntoElement {
    let strip = view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .h(px(height))
        .gradient_from(opaque)
        .gradient_to(clear)
        .pointer_events(PointerEvents::None);
    if top {
        strip.top(px(0.0)).bg_linear_to_b()
    } else {
        strip.bottom(px(0.0)).bg_linear_to_t()
    }
}

/// A step of a turn's work: its node on the rail, the line that names it, and
/// what it opens under that line.
fn step(
    rail: Rail,
    node: impl IntoElement,
    line: impl IntoElement,
    body: impl IntoElement,
) -> impl IntoElement {
    let node_top = (STEP_HEIGHT - RAIL_NODE) / 2.0;
    let segment = |id: &'static str| {
        view()
            .test_id(id)
            .absolute()
            .left(px((RAIL_SLOT - 1.0) / 2.0))
            .w(px(1.0))
            .bg(theme::border_default)
    };
    view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .child(
            view()
                .w(px(RAIL_SLOT))
                .flex_shrink_0()
                .relative()
                .child(
                    segment("step-rail-above")
                        .top(px(0.0))
                        .h(px(node_top - RAIL_GAP))
                        .style_when(move || !rail.above.get(), |style| style.hidden()),
                )
                .child(
                    segment("step-rail-below")
                        .top(px(node_top + RAIL_NODE + RAIL_GAP))
                        .bottom(px(0.0))
                        .style_when(move || !rail.below.get(), |style| style.hidden()),
                )
                .child(
                    view()
                        .absolute()
                        .top(px(node_top))
                        .left(px(0.0))
                        .size(px(RAIL_NODE))
                        .items_center()
                        .justify_center()
                        .child(node),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .pl(px(theme::SPACING_SM))
                .child(line)
                .child(body),
        )
}

/// A step's node: the glyph of what it did, in the ink of how it went.
fn step_node(glyph: ImageSrc, ink: impl Fn() -> Hsla + 'static) -> impl IntoElement {
    svg(glyph).size(px(15.0)).text_color(ink)
}

/// The line a fold or a group is named on: its name, the working mark while
/// it runs, and the disclosure when it opens.
#[allow(clippy::too_many_arguments)]
fn step_line(
    title: Memo<String>,
    running: Memo<bool>,
    expanded: Memo<bool>,
    expandable: Memo<bool>,
    clock: crate::ui::activity::ActivityClock,
    query: Signal<String>,
    active: Memo<bool>,
    on_toggle: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .w_full()
        .min_h(px(STEP_HEIGHT))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_CONTROL))
        .accessibility_label(move || SharedString::from(title.get()))
        .active(|style| style.bg(theme::row_pressed_bg()))
        .disabled(move || !expandable.get())
        .on_press(on_toggle)
        .child(view().flex_1().min_w(px(0.0)).child(find::marked_line(
            title,
            query,
            active,
            |line| {
                line.truncate()
                    .text_size(px(theme::font_detail()))
                    .text_color(theme::text_secondary)
            },
        )))
        .child(when(
            move || running.get(),
            move || crate::ui::activity::activity_ring(clock, theme::primary),
        ))
        .child(when(
            move || expandable.get(),
            move || disclosure_chevron(expanded),
        ))
}

/// The line that says the Agent is at work before it has anything to show.
///
/// A V of dots leads it, one highlight walking the stroke: the mark the
/// desktop's timeline draws while a turn runs, so both clients say "still
/// working" with the same thing.
fn working_row(
    body: Memo<String>,
    _clock: crate::ui::activity::ActivityClock,
    query: Signal<String>,
    active: Memo<bool>,
) -> impl IntoElement {
    // The V walks its own, slower lap: the row's shared clock is timed for the
    // ring, and at that speed the highlight jumps along the stroke.
    let clock = crate::ui::activity::ActivityClock::with_lap(crate::ui::activity::V_LAP_MS);
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        // The row sits directly above the composer, and the prompt card is a
        // surface of its own: generous air under it keeps the status line clear
        // of the bottom fade and the prompt card below.
        .pt(px(theme::SPACING_MD))
        .pb(px(theme::SPACING_XL * 2.0))
        .child(crate::ui::activity::activity_v(clock, theme::text_muted))
        .child(view().flex_1().min_w(px(0.0)).child(find::marked_line(
            body,
            query,
            active,
            |line| {
                line.text_size(px(theme::font_detail()))
                    .text_color(theme::text_muted)
            },
        )))
}

/// A note from the system: said beside the conversation, not in it.
fn notice_row(body: Memo<String>, query: Signal<String>, active: Memo<bool>) -> impl IntoElement {
    view().w_full().py(px(theme::SPACING_XS)).child(
        view()
            .w_full()
            .rounded(px(theme::RADIUS_CHIP))
            .bg(theme::fill)
            .px(px(theme::SPACING_MD))
            .py(px(theme::SPACING_SM))
            .child(find::marked_line(body, query, active, |line| {
                line.text_size(px(theme::font_caption()))
                    .line_height(theme::line_height_for(theme::font_caption()))
                    .text_color(theme::text_secondary)
            })),
    )
}

fn older_history_row(loading_older: Signal<bool>) -> impl IntoElement {
    view()
        .test_id("transcript-loading-older")
        .w_full()
        .min_h(px(44.0))
        .px(px(theme::SPACING_LG))
        .pt(px(theme::SPACING_MD))
        .pb(px(theme::SPACING_SM))
        .items_center()
        .justify_center()
        .child(when(
            move || loading_older.get(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACING_SM))
                    .child(
                        crate::ui::activity::spinner(16.0, theme::primary)
                            .test_id("transcript-loading-older-spinner"),
                    )
                    .child(
                        text(copy::text(
                            "Loading earlier...",
                            "正在加载更早的消息…",
                            "正在載入更早的訊息…",
                        ))
                        .text_size(px(theme::font_micro()))
                        .text_color(theme::text_muted),
                    )
            },
        ))
}

#[derive(Clone, Copy)]
struct BotBubbleGroup {
    same_as_prev: Memo<bool>,
    same_as_next: Memo<bool>,
}

fn entry_row(at: Position, actions: TranscriptActions) -> impl IntoElement {
    let entries = actions.entries;
    let visible = actions.visible;
    let row_structure = actions.row_structure;
    let entry = computed(move || {
        let row = at.index();
        visible.with(|indices| {
            indices
                .get(row)
                .and_then(|&index| entries.with(|entries| entries.get(index).cloned()))
        })
    });
    // The rail ties a run of calls together, and only that: it is drawn
    // between two rows of the same fold that are both calls. Reading from
    // `row_structure` (which dedupes by `PartialEq`) ensures streaming text
    // deltas never wake historical rows' rail or bubble-grouping memos.
    let step_row = move |index: usize| {
        row_structure.with(|items| items.get(index).is_some_and(|&(_, is_step)| is_step))
    };
    let rail = Rail {
        above: computed(move || {
            let row = at.index();
            row > 0 && step_row(row - 1) && step_row(row)
        }),
        below: computed(move || {
            let row = at.index();
            step_row(row) && step_row(row + 1)
        }),
    };
    let kind_at =
        move |index: usize| row_structure.with(|items| items.get(index).map(|&(kind, _)| kind));
    let bot_group = BotBubbleGroup {
        same_as_prev: computed(move || {
            let row = at.index();
            if row == 0 {
                return false;
            }
            matches!(
                (kind_at(row - 1), kind_at(row)),
                (Some(EntryKind::User), Some(EntryKind::User))
                    | (
                        Some(EntryKind::Agent),
                        Some(EntryKind::Agent | EntryKind::Generating)
                    )
            )
        }),
        same_as_next: computed(move || {
            let row = at.index();
            matches!(
                (kind_at(row), kind_at(row + 1)),
                (Some(EntryKind::User), Some(EntryKind::User))
                    | (
                        Some(EntryKind::Agent),
                        Some(EntryKind::Agent | EntryKind::Generating)
                    )
            )
        }),
    };
    let initial_key = untracked(|| {
        let row = at.index();
        visible.with_untracked(|indices| {
            indices.get(row).and_then(|&index| {
                entries.with_untracked(|entries| {
                    entries.get(index).map(|entry| {
                        entry
                            .render_key
                            .as_deref()
                            .unwrap_or(entry.id.as_str())
                            .to_owned()
                    })
                })
            })
        })
    });
    let should_enter = initial_key
        .as_deref()
        .is_some_and(|key| actions.entrance.take_entrance(key));
    let row_view = view()
        .w_full()
        .pl(move || px(center_safe_left_now() + theme::SPACING_LG))
        .pr(move || px(center_safe_right_now() + theme::SPACING_LG))
        // No row-level tint: what a find marks is the word, not the message
        // around it. A whole row painted made the reader hunt for their own
        // query inside a highlighted paragraph, which is the opposite of what
        // a find is for. `entry_element` marks the matched text instead.
        .child(
            layout::centered_column(layout::PROSE_MAX_WIDTH)
                .child(entry_element(entry, rail, bot_group, actions)),
        );
    if should_enter {
        crate::motion::bind_fade_rise(
            row_view,
            crate::motion::LIVE_ROW_ENTRANCE_MS,
            crate::motion::LIVE_ROW_ENTRANCE_OFFSET_PT,
        )
    } else {
        row_view
    }
}

fn entry_element(
    entry: Memo<Option<TimelineEntry>>,
    rail: Rail,
    bot_group: BotBubbleGroup,
    actions: TranscriptActions,
) -> impl IntoElement {
    let TranscriptActions {
        toggle_turn: on_toggle_turn,
        toggle_detail: on_toggle_detail,
        retry_activity_image: on_retry_activity_image,
        fork: on_fork,
        editable_sequence,
        edit: on_edit_message,
        attachment: on_open_attachment,
        jump,
        entries,
        reveal,
        open_file,
        clock,
        tick,
        find,
        resolving,
        on_ui_surface,
        open_smart_card_sheet,
        known_entities,
        on_activate_inline_token,
        bot_chat_active,
        ..
    } = actions;

    let kind = computed(move || entry.with(|e| e.as_ref().map(|e| e.kind)));
    let body =
        computed(move || entry.with(|e| e.as_ref().map(|e| e.body.clone()).unwrap_or_default()));
    let title =
        computed(move || entry.with(|e| e.as_ref().map(|e| e.title.clone()).unwrap_or_default()));
    let meta =
        computed(move || entry.with(|e| e.as_ref().map(|e| e.meta.clone()).unwrap_or_default()));
    let agent =
        computed(move || entry.with(|e| e.as_ref().map(|e| e.agent.clone()).unwrap_or_default()));
    let conclusion = computed(move || entry.with(|e| e.as_ref().is_some_and(|e| e.conclusion)));
    let reaction = computed(move || entry.with(|e| e.as_ref().and_then(|e| e.reaction.clone())));
    let delivery = computed(move || entry.with(|e| e.as_ref().and_then(|e| e.delivery)));
    let streaming = computed(move || entry.with(|e| e.as_ref().is_some_and(|e| e.streaming)));
    let attachments = computed(move || {
        entry.with(|e| {
            e.as_ref()
                .map(|e| e.attachments.clone())
                .unwrap_or_default()
        })
    });
    let turn_id =
        computed(move || entry.with(|e| e.as_ref().map(|e| e.turn_id.clone()).unwrap_or_default()));
    let expanded = computed(move || entry.with(|e| e.as_ref().is_some_and(|e| e.expanded)));
    let sequence = computed(move || entry.with(|e| e.as_ref().map_or(0, |e| e.last_sequence)));
    let prompt = computed(move || {
        if !conclusion.get() || streaming.get() {
            return None;
        }
        let turn = turn_id.get();
        entries.with_untracked(|entries| {
            entries
                .iter()
                .find(|entry| entry.kind == EntryKind::User && entry.turn_id == turn)
                .map(|entry| entry.last_sequence)
        })
    });
    let started_at_ms = computed(move || entry.with(|e| e.as_ref().map_or(0, |e| e.started_at_ms)));
    let ended_at_ms = computed(move || entry.with(|e| e.as_ref().map_or(0, |e| e.ended_at_ms)));
    let complete = computed(move || entry.with(|e| e.as_ref().is_some_and(|e| e.complete)));
    let expandable = computed(move || entry.with(|e| e.as_ref().is_some_and(|e| e.expandable)));
    let row_id = computed(move || {
        entry.with(|entry| {
            entry
                .as_ref()
                .map(|entry| entry.id.clone())
                .unwrap_or_default()
        })
    });
    // The row the bar is on paints its own hits stronger; a row with no match
    // is drawn exactly as it was, so a find costs the reader nothing they were
    // not looking for.
    let find_active = computed(move || {
        find.active_row
            .with(|active| active.as_deref() == Some(row_id.get().as_str()))
    });
    let toggle_detail: Rc<dyn Fn()> =
        Rc::new(move || on_toggle_detail(&row_id.get_untracked(), sequence.get_untracked()));
    let retry_activity_image: Rc<dyn Fn()> =
        Rc::new(move || on_retry_activity_image(&row_id.get_untracked(), sequence.get_untracked()));
    view()
        .w_full()
        .flex_col()
        .child(when(
            move || !bot_chat_active.get() && kind.with(|kind| *kind == Some(EntryKind::User)),
            {
                let on_activate_inline_token = on_activate_inline_token.clone();
                let on_open_attachment = on_open_attachment.clone();
                move || {
                    user_bubble(
                        body,
                        meta,
                        attachments,
                        reaction,
                        delivery,
                        sequence,
                        editable_sequence,
                        on_edit_message.clone(),
                        on_open_attachment.clone(),
                        find.query,
                        find_active,
                        known_entities,
                        on_activate_inline_token.clone(),
                    )
                }
            },
        ))
        .child(when(
            move || bot_chat_active.get() && kind.with(|kind| *kind == Some(EntryKind::User)),
            {
                let on_activate_inline_token = on_activate_inline_token.clone();
                let on_open_attachment = on_open_attachment.clone();
                move || {
                    crate::screens::bot_chat::bot_user_bubble(
                        body,
                        attachments,
                        reaction,
                        delivery,
                        bot_group.same_as_prev,
                        bot_group.same_as_next,
                        on_open_attachment.clone(),
                        find.query,
                        find_active,
                        known_entities,
                        on_activate_inline_token.clone(),
                    )
                }
            },
        ))
        .child(when(
            move || {
                !bot_chat_active.get() && kind.with(|kind| *kind == Some(EntryKind::ProcessHeader))
            },
            {
                let on_toggle_turn = on_toggle_turn.clone();
                move || {
                    process_header_row(
                        started_at_ms,
                        ended_at_ms,
                        complete,
                        expanded,
                        expandable,
                        row_id,
                        agent,
                        rail,
                        clock,
                        tick,
                        on_toggle_turn.clone(),
                        find.query,
                        find_active,
                    )
                }
            },
        ))
        .child(when(
            move || !bot_chat_active.get() && kind.get() == Some(EntryKind::ActivityGroup),
            {
                let on_toggle_turn = on_toggle_turn.clone();
                move || {
                    let toggle = on_toggle_turn.clone();
                    step(
                        rail,
                        step_node(icon!("layers"), move || {
                            if streaming.get() {
                                theme::accent_blue()
                            } else {
                                theme::text_muted()
                            }
                        }),
                        step_line(
                            title,
                            streaming,
                            expanded,
                            expandable,
                            clock,
                            find.query,
                            find_active,
                            move || toggle(&row_id.get_untracked()),
                        ),
                        view(),
                    )
                }
            },
        ))
        .child(when(
            move || !bot_chat_active.get() && kind.with(|kind| *kind == Some(EntryKind::Agent)),
            {
                let on_fork = on_fork.clone();
                let on_activate_inline_token = on_activate_inline_token.clone();
                move || {
                    agent_prose(
                        row_id,
                        title,
                        body,
                        streaming,
                        sequence,
                        prompt,
                        jump,
                        conclusion,
                        on_fork.clone(),
                        find.query,
                        find_active,
                        known_entities,
                        on_activate_inline_token.clone(),
                    )
                }
            },
        ))
        .child(when(
            move || bot_chat_active.get() && kind.with(|kind| *kind == Some(EntryKind::Agent)),
            {
                let on_activate_inline_token = on_activate_inline_token.clone();
                move || {
                    crate::screens::bot_chat::bot_agent_bubble(
                        row_id,
                        body,
                        streaming,
                        bot_group.same_as_prev,
                        bot_group.same_as_next,
                        find.query,
                        find_active,
                        known_entities,
                        on_activate_inline_token.clone(),
                    )
                }
            },
        ))
        .child(when(
            move || !bot_chat_active.get() && kind.with(|kind| *kind == Some(EntryKind::Reasoning)),
            {
                let toggle = toggle_detail.clone();
                move || {
                    reasoning_row(
                        row_id,
                        body,
                        streaming,
                        expanded,
                        expandable,
                        rail,
                        clock,
                        toggle.clone(),
                        find.query,
                        find_active,
                    )
                }
            },
        ))
        .child(when(
            move || !bot_chat_active.get() && kind.get() == Some(EntryKind::Tool),
            {
                let on_open_attachment = on_open_attachment.clone();
                let retry_activity_image = retry_activity_image.clone();
                move || {
                    activity_row(
                        title,
                        body,
                        entry,
                        streaming,
                        expanded,
                        expandable,
                        rail,
                        toggle_detail.clone(),
                        on_open_attachment.clone(),
                        retry_activity_image.clone(),
                        find.query,
                        find_active,
                    )
                }
            },
        ))
        .child(when(
            move || !bot_chat_active.get() && kind.get() == Some(EntryKind::Generating),
            move || working_row(body, clock, find.query, find_active),
        ))
        .child(when(
            move || bot_chat_active.get() && kind.get() == Some(EntryKind::Generating),
            move || crate::screens::bot_chat::bot_typing_bubble(body, bot_group.same_as_prev),
        ))
        .child(when(
            move || !bot_chat_active.get() && kind.get() == Some(EntryKind::Notice),
            move || notice_row(body, find.query, find_active),
        ))
        .child(when(
            move || bot_chat_active.get() && kind.get() == Some(EntryKind::Notice),
            move || crate::screens::bot_chat::bot_event_pill(body, find.query, find_active),
        ))
        .child(when(
            move || kind.with(|kind| *kind == Some(EntryKind::Error)),
            move || error_card(body, find.query, find_active),
        ))
        .child(when(
            move || !bot_chat_active.get() && kind.with(|kind| *kind == Some(EntryKind::Changes)),
            {
                let open_file = open_file.clone();
                move || {
                    changes_card(
                        title,
                        entry,
                        reveal.clone(),
                        open_file.clone(),
                        find.query,
                        find_active,
                    )
                }
            },
        ))
        .child(when(
            move || {
                kind.with(|kind| matches!(kind, Some(EntryKind::Permission | EntryKind::Question)))
            },
            move || {
                let is_question = computed(move || kind.with(|k| *k == Some(EntryKind::Question)));
                decision_card(title, body, meta, is_question, find.query, find_active)
            },
        ))
        .child(when(
            move || kind.with(|kind| *kind == Some(EntryKind::UiSurface)),
            {
                let on_ui_surface = on_ui_surface.clone();
                let open_file = open_file.clone();
                let open_smart_card_sheet = open_smart_card_sheet.clone();
                move || {
                    let card_memo = computed(move || {
                        entry.with(|e| e.as_ref().and_then(|e| e.smart_card.clone()))
                    });
                    let on_ui_surface = on_ui_surface.clone();
                    let open_file = open_file.clone();
                    let open_smart_card_sheet = open_smart_card_sheet.clone();
                    dynamic(move || {
                        if let Some(model) = card_memo.get() {
                            crate::ui::smart_card::timeline_smart_card(
                                model,
                                resolving,
                                on_ui_surface.clone(),
                                open_file.clone(),
                                open_smart_card_sheet.clone(),
                            )
                            .into_element()
                        } else {
                            let render_markdown = computed(|| true);
                            decision_card(
                                title,
                                body,
                                meta,
                                render_markdown,
                                find.query,
                                find_active,
                            )
                            .into_element()
                        }
                    })
                }
            },
        ))
}

/// The mark a reaction pill stands at.
const REACTION_SIZE: f32 = 22.0;
/// How far a reaction hangs past the bubble's lower edge.
///
/// It overlaps the bubble rather than floating clear of it: the desktop anchors
/// its own reaction to the same corner, and a pill set apart reads as another
/// row's.
const REACTION_HANG: f32 = 6.0;

/// What the reader wrote: a bubble on their side of the page, its one sharp
/// corner pointing at it.
#[allow(clippy::too_many_arguments)]
fn user_bubble(
    body: Memo<String>,
    meta: Memo<String>,
    attachments: Memo<Vec<AttachmentItem>>,
    reaction: Memo<Option<SharedString>>,
    delivery: Memo<Option<MessageDelivery>>,
    sequence: Memo<i64>,
    editable_sequence: Signal<i64>,
    on_edit: EditMessage,
    on_open_attachment: OpenAttachment,
    query: Signal<String>,
    active: Memo<bool>,
    known_entities: Memo<Vec<crate::ui::inline_token::KnownInlineEntity>>,
    on_activate_inline_token: crate::ui::inline_token::InlineTokenAction,
) -> impl IntoElement {
    // The pill the bubble's lower edge carries: the Agent's reaction and, when
    // the message was not an ordinary prompt, the glyph for what it did. They
    // share one surface so the row does not grow a second one, as the desktop's
    // edge region does.
    let has_edge_marks =
        computed(move || reaction.with(Option::is_some) || delivery.with(Option::is_some));
    let show_text_bubble = computed(move || {
        !body.with(|text| text.trim().is_empty())
            || attachments.with(Vec::is_empty)
            || has_edge_marks.get()
    });
    view()
        .w_full()
        .flex_col()
        .items_end()
        .gap(px(theme::SPACING_XS))
        .pt(px(theme::SPACING_MD))
        .child(when(
            move || !meta.with(String::is_empty),
            move || {
                text(move || meta.get())
                    .pr(px(theme::SPACING_XS))
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted)
            },
        ))
        .child(when(
            move || attachments.with(|items| has_thumbnail_attachments(items)),
            {
                let on_open_attachment = on_open_attachment.clone();
                move || message_image_thumbnails(attachments, on_open_attachment.clone())
            },
        ))
        .child(when(move || show_text_bubble.get(), {
            let on_activate_inline_token = on_activate_inline_token.clone();
            move || {
                // The bubble and the marks it earned: both are anchored to the
                // bubble's own lower corner rather than stacked under it, so they
                // read as belonging to this message the way the desktop's do, and
                // the row does not grow a second surface.
                view()
                    .max_w(relative(0.86))
                    .relative()
                    .mb(move || {
                        if has_edge_marks.get()
                            && attachments.with(|items| has_chip_attachments(items))
                        {
                            px(REACTION_HANG)
                        } else {
                            px(0.0)
                        }
                    })
                    .child(
                        view()
                            .rounded(px(theme::RADIUS_BUBBLE))
                            .rounded_br(px(theme::RADIUS_BUBBLE_TAIL))
                            .bg(theme::bubble)
                            .px(px(surface::ROW_INSET))
                            .py(px(10.0))
                            .child(find::marked_user_message_view(
                                body,
                                query,
                                active,
                                known_entities,
                                on_activate_inline_token.clone(),
                            )),
                    )
                    .child(when(
                        move || has_edge_marks.get(),
                        move || {
                            view()
                                .absolute()
                                .bottom(px(-REACTION_HANG))
                                .right(px(theme::SPACING_XS))
                                .h(px(REACTION_SIZE))
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .px(px(theme::SPACING_SM))
                                .rounded_full()
                                .bg(theme::block_surface)
                                .border_1()
                                .border_color(theme::hairline)
                                .child(when(
                                    move || reaction.with(Option::is_some),
                                    move || {
                                        text(move || {
                                            reaction
                                                .with(|reaction| reaction.clone())
                                                .unwrap_or_default()
                                        })
                                        .text_size(px(theme::font_caption()))
                                    },
                                ))
                                .child(when(
                                    move || delivery.with(Option::is_some),
                                    move || {
                                        // The glyph the desktop uses for the same
                                        // fact: a message that went into a turn that
                                        // was already running, or one that cut it off
                                        // and took over. `icon!` takes a literal, so
                                        // each case names its own file.
                                        if delivery.get() == Some(MessageDelivery::Resend) {
                                            svg(icon!("rotate-ccw"))
                                                .size(px(13.0))
                                                .flex_shrink_0()
                                                .text_color(theme::accent_yellow())
                                        } else {
                                            svg(icon!("corner-down-right"))
                                                .size(px(13.0))
                                                .flex_shrink_0()
                                                .text_color(theme::accent_success())
                                        }
                                    },
                                ))
                        },
                    ))
            }
        }))
        .child(when(
            move || attachments.with(|items| has_chip_attachments(items)),
            move || message_attachments(attachments, on_open_attachment.clone()),
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .mr(px(-6.0))
                .child(when(
                    move || sequence.get() > 0 && editable_sequence.get() == sequence.get(),
                    move || {
                        let on_edit = on_edit.clone();
                        row_action(
                            icon!("pencil"),
                            copy::text("Edit", "编辑", "編輯"),
                            move || {
                                on_edit(sequence.get_untracked(), &body.get_untracked());
                            },
                        )
                    },
                ))
                .child(copy_message(body))
                .child(share_message(body)),
        )
}

/// Square size of each image thumbnail tile rendered above a user bubble
/// (desktop uses `64px`; mobile uses `68px` for comfortable touch targets while
/// fitting 4 tiles cleanly across a 390pt viewport).
const USER_MESSAGE_IMAGE_TILE_PX: f32 = 68.0;
const USER_MESSAGE_IMAGE_TILE_RADIUS_PX: f32 = 12.0;
const USER_MESSAGE_IMAGE_TILE_GAP_PX: f32 = 8.0;
const INLINE_ATTACHMENT_URI_PREFIX: &str = "vibex-inline-attachment://";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttachmentThumbnailState {
    Ready,
    Hydrating,
    None,
}

pub(crate) fn is_renderable_image_uri(uri: &str) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return false;
    }
    let bytes = trimmed.as_bytes();
    if bytes
        .get(..11)
        .is_some_and(|head| head.eq_ignore_ascii_case(b"data:image/"))
    {
        return trimmed
            .split_once(',')
            .is_some_and(|(_, payload)| !payload.trim().is_empty());
    }
    if bytes
        .get(..7)
        .is_some_and(|head| head.eq_ignore_ascii_case(b"file://"))
    {
        return !trimmed[7..].trim().is_empty();
    }
    if bytes
        .get(..7)
        .is_some_and(|head| head.eq_ignore_ascii_case(b"http://"))
        || bytes
            .get(..8)
            .is_some_and(|head| head.eq_ignore_ascii_case(b"https://"))
    {
        let rest = trimmed.split_once("://").map_or("", |(_, tail)| tail);
        return !rest.trim().is_empty();
    }
    false
}

pub(crate) fn attachment_thumbnail_state(item: &AttachmentItem) -> AttachmentThumbnailState {
    let kind =
        crate::ui::inline_token::classify_attachment_item(&item.mime_type, &item.label, &item.uri);
    if kind != crate::ui::inline_token::InlineTokenKind::Image {
        return AttachmentThumbnailState::None;
    }
    let uri = item.uri.trim();
    if uri.starts_with(INLINE_ATTACHMENT_URI_PREFIX) {
        return AttachmentThumbnailState::Hydrating;
    }
    if is_renderable_image_uri(item.display_thumbnail_uri()) || is_renderable_image_uri(uri) {
        return AttachmentThumbnailState::Ready;
    }
    AttachmentThumbnailState::None
}

pub(crate) fn has_thumbnail_attachments(items: &[AttachmentItem]) -> bool {
    items
        .iter()
        .any(|item| attachment_thumbnail_state(item) != AttachmentThumbnailState::None)
}

/// Returns attachments that should render as pill chips below the user bubble.
///
/// Image attachments already rendered in the thumbnail strip above the bubble
/// (`Ready` or `Hydrating`) omit redundant filename pills below so the bubble
/// stays clean and never collides with hanging reactions; non-image files and
/// unpreviewable images remain visible as chips.
pub(crate) fn chip_attachments(items: &[AttachmentItem]) -> Vec<AttachmentItem> {
    items
        .iter()
        .filter(|item| attachment_thumbnail_state(item) == AttachmentThumbnailState::None)
        .cloned()
        .collect()
}

pub(crate) fn has_chip_attachments(items: &[AttachmentItem]) -> bool {
    items
        .iter()
        .any(|item| attachment_thumbnail_state(item) == AttachmentThumbnailState::None)
}

/// Right-aligned strip of rounded image thumbnails rendered above a user
/// message bubble, aligned with Desktop's project & Bot chat UX. Tapping any
/// thumbnail opens the full attachment preview sheet.
pub(crate) fn message_image_thumbnails(
    attachments: Memo<Vec<AttachmentItem>>,
    on_open: OpenAttachment,
) -> impl IntoElement {
    view()
        .test_id("user-message-image-thumbnails")
        .w_full()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap(px(USER_MESSAGE_IMAGE_TILE_GAP_PX))
        .child(each(
            move || {
                attachments.with(|items| {
                    items
                        .iter()
                        .filter(|item| {
                            attachment_thumbnail_state(item) != AttachmentThumbnailState::None
                        })
                        .cloned()
                        .collect::<Vec<_>>()
                })
            },
            |item| item.id.clone(),
            move |item, _| {
                let on_open = on_open.clone();
                let accessibility_label = item.with_untracked(|entry| entry.label.clone());
                let tile_test_id =
                    item.with_untracked(|entry| format!("user-message-image-tile:{}", entry.id));
                button()
                    .test_id(&tile_test_id)
                    .accessibility_label(accessibility_label)
                    .on_press(move || {
                        let entry = item.get_untracked();
                        on_open(&entry);
                    })
                    .size(px(USER_MESSAGE_IMAGE_TILE_PX))
                    .flex_shrink_0()
                    .rounded(px(USER_MESSAGE_IMAGE_TILE_RADIUS_PX))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme::hairline)
                    .bg(theme::fill)
                    .items_center()
                    .justify_center()
                    .active(|style| style.opacity(0.75))
                    .child(when(
                        move || {
                            item.with(|entry| {
                                attachment_thumbnail_state(entry) == AttachmentThumbnailState::Ready
                            })
                        },
                        move || {
                            image(move || {
                                ImageSrc::from(
                                    item.with(|entry| entry.display_thumbnail_uri().to_owned()),
                                )
                            })
                            .size_full()
                            .object_fit(nsh_core::ResizeMode::Cover)
                        },
                    ))
                    .child(when(
                        move || {
                            item.with(|entry| {
                                attachment_thumbnail_state(entry)
                                    == AttachmentThumbnailState::Hydrating
                            })
                        },
                        move || {
                            svg(icon!("image"))
                                .size(px(20.0))
                                .text_color(theme::text_muted)
                        },
                    ))
            },
        ))
}

pub(crate) fn message_attachments(
    attachments: Memo<Vec<AttachmentItem>>,
    on_open: OpenAttachment,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap(px(theme::SPACING_XS))
        .child(each(
            move || attachments.with(|items| chip_attachments(items)),
            |item| item.id.clone(),
            move |item, _| {
                let on_open = on_open.clone();
                let (kind, file_icon_kind) = item.with_untracked(|entry| {
                    let kind = crate::ui::inline_token::classify_attachment_item(
                        &entry.mime_type,
                        &entry.label,
                        &entry.uri,
                    );
                    let file_icon_kind = (kind == crate::ui::inline_token::InlineTokenKind::File)
                        .then(|| {
                            crate::ui::inline_token::resolve_file_icon_kind(
                                Some(&entry.uri),
                                Some(&entry.label),
                            )
                        })
                        .flatten();
                    (kind, file_icon_kind)
                });
                let icon_src = file_icon_kind
                    .map(crate::ui::inline_token::FileIconKind::icon)
                    .unwrap_or_else(|| crate::ui::inline_token::token_icon_src(kind, None));
                button()
                    .on_press(move || {
                        let item = item.get_untracked();
                        on_open(&item);
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(30.0))
                    .max_w(relative(1.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(move || crate::ui::inline_token::token_color(kind).opacity(0.12))
                    .active(|style| style.opacity(0.6))
                    .child(
                        if file_icon_kind
                            .is_some_and(crate::ui::inline_token::FileIconKind::is_polychrome)
                        {
                            image(icon_src)
                                .size(px(13.0))
                                .flex_shrink_0()
                                .into_element()
                        } else {
                            svg(icon_src)
                                .size(px(13.0))
                                .flex_shrink_0()
                                .text_color(move || {
                                    file_icon_kind
                                        .map(crate::ui::inline_token::FileIconKind::color)
                                        .unwrap_or_else(|| {
                                            crate::ui::inline_token::token_color(kind)
                                        })
                                })
                                .into_element()
                        },
                    )
                    .child(
                        text(move || item.with(|item| item.label.clone()))
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .truncate()
                            .text_size(px(theme::font_micro()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || crate::ui::inline_token::token_color(kind)),
                    )
            },
        ))
}

#[allow(clippy::too_many_arguments)]
fn process_header_row(
    started_at_ms: Memo<i64>,
    ended_at_ms: Memo<i64>,
    complete: Memo<bool>,
    expanded: Memo<bool>,
    expandable: Memo<bool>,
    row_id: Memo<String>,
    agent: Memo<String>,
    rail: Rail,
    clock: crate::ui::activity::ActivityClock,
    // Counts once a second while the turn runs; reading it rebuilds the
    // duration from wall time, the way the desktop's timer does.
    tick: Signal<u64>,
    on_toggle: Rc<dyn Fn(&str)>,
    query: Signal<String>,
    active: Memo<bool>,
) -> impl IntoElement {
    let title = computed(move || {
        let label = if complete.get() {
            copy::text("Worked for", "工作了", "工作了")
        } else {
            copy::text("Working for", "工作了", "工作了")
        };
        // A running fold follows the second as it changes. A finished one must
        // not: its number is the turn's own span, so it reads the settled
        // timestamps and the tick is only there to keep a live row moving.
        let elapsed = if complete.get() {
            work_duration(started_at_ms.get(), ended_at_ms.get(), true)
        } else {
            let _second = tick.get();
            work_duration(started_at_ms.get(), ended_at_ms.get(), false)
        };
        format!("{label} {elapsed}")
    });
    let running = computed(move || !complete.get());
    // The mark is the Agent that ran the turn, as the desktop's header leads
    // with it: the fold is a summary of that Agent's work, so it says whose.
    view().w_full().pt(px(theme::SPACING_XS)).child(step(
        rail,
        // The mark reads the Agent when the row is built and again when the
        // row's Agent changes, so a turn that settles onto a named Agent draws
        // its logo rather than the default one it started with.
        //
        // `agent_icon` hands back the SVG's own markup, so it goes through
        // `icon` (`ImageSrc::svg_markup`) the way every other Agent mark does.
        // Handed to `svg` as a bare `&str` it was read as a URL, and the
        // header drew the failed-image placeholder instead of a logo.
        dynamic(move || {
            svg(icon(agent_icon(&agent.get())))
                .size(px(15.0))
                .text_color(theme::text_muted)
        }),
        step_line(
            title,
            running,
            expanded,
            expandable,
            clock,
            query,
            active,
            move || on_toggle(&row_id.get_untracked()),
        ),
        view(),
    ))
}

fn disclosure_chevron(expanded: Memo<bool>) -> impl IntoElement {
    dynamic(move || {
        svg(if expanded.get() {
            icon!("chevron-down")
        } else {
            icon!("chevron-right")
        })
        .size(px(14.0))
        .flex_shrink_0()
        .text_color(theme::text_muted)
    })
}

fn work_duration(started_at_ms: i64, ended_at_ms: i64, complete: bool) -> String {
    let end = if complete && ended_at_ms > 0 {
        ended_at_ms
    } else {
        nsh_core::time::unix_ms() as i64
    };
    let seconds = ((end - started_at_ms).max(0) / 1_000) as u64;
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3_599 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3_600, (seconds % 3_600) / 60),
    }
}

/// What the Agent answered: its name over the prose, and under it what the
/// reader can do with the answer.
#[allow(clippy::too_many_arguments)]
fn agent_prose(
    row_id: Memo<String>,
    _title: Memo<String>,
    body: Memo<String>,
    streaming: Memo<bool>,
    sequence: Memo<i64>,
    prompt: Memo<Option<i64>>,
    jump: Signal<Option<i64>>,
    conclusion: Memo<bool>,
    on_fork: Rc<dyn Fn(i64)>,
    query: Signal<String>,
    active: Memo<bool>,
    known_entities: Memo<Vec<crate::ui::inline_token::KnownInlineEntity>>,
    on_activate_inline_token: crate::ui::inline_token::InlineTokenAction,
) -> impl IntoElement {
    let images = computed(move || markdown_images(&body.get()));
    let paced_body = crate::motion::paced_streaming_body(row_id, body, streaming);
    view()
        .w_full()
        .flex_col()
        .gap(px(6.0))
        // Prose and the tool rows around it read as one run otherwise. The
        // step rows keep their own compact rhythm, so the room that separates
        // a paragraph from them belongs here.
        .pt(px(theme::SPACING_MD))
        .pb(px(theme::SPACING_SM))
        // The prose stands on its own. The Agent that wrote it is named by the
        // turn's fold above, so a mark and a name over every paragraph only
        // pushed the text the reader came for further down the page — and a
        // ring there, over a paragraph that is already arriving, only pushed
        // it further. The fold's header says the turn is still working.
        .child(find::marked_markdown_view_with_tokens(
            paced_body,
            query,
            active,
            streaming,
            known_entities,
            on_activate_inline_token,
            |view| {
                view.w_full()
                    .min_w(px(0.0))
                    .selectable(true)
                    .text_size(px(theme::font_body()))
                    .line_height(theme::line_height_for(theme::font_body()))
                    .text_color(theme::foreground)
            },
        ))
        .child(when(
            move || images.with(|images| !images.is_empty()),
            move || {
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(theme::SPACING_SM))
                    .child(each(
                        move || images.get(),
                        |source| source.clone(),
                        move |source, _| {
                            image(move || ImageSrc::from(source.get_untracked()))
                                .w_full()
                                .max_h(px(320.0))
                                .rounded(px(theme::RADIUS_CHIP))
                                .object_fit(nsh_core::ResizeMode::Contain)
                        },
                    ))
            },
        ))
        .child(when(
            move || conclusion.get() && !streaming.get() && !body.with(String::is_empty),
            move || {
                let fork = on_fork.clone();
                view()
                    .flex_row()
                    .items_center()
                    .ml(px(-8.0))
                    .child(copy_message(body))
                    .child(share_message(body))
                    .child(when(
                        move || prompt.with(Option::is_some),
                        move || {
                            row_action(
                                icon!("arrow-to-top"),
                                copy::text(
                                    "Scroll to user message",
                                    "滚动到用户消息",
                                    "捲動到使用者訊息",
                                ),
                                move || jump.set(prompt.get_untracked()),
                            )
                        },
                    ))
                    .child(row_action(
                        icon!("git-branch"),
                        copy::text("Fork", "分叉", "分叉"),
                        move || fork(sequence.get_untracked()),
                    ))
            },
        ))
}

pub(crate) fn markdown_images(text: &str) -> Vec<String> {
    let mut images = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("![") {
        rest = &rest[start + 2..];
        let Some(close) = rest.find(']') else {
            break;
        };
        let after = &rest[close + 1..];
        let Some(after) = after.strip_prefix('(') else {
            continue;
        };
        let Some(end) = after.find(')') else {
            break;
        };
        let source = after[..end].trim();
        if source.starts_with("http") || source.starts_with("data:image/") {
            images.push(source.to_owned());
            if images.len() >= 4 {
                break;
            }
        }
        rest = &after[end + 1..];
    }
    images
}

/// One of the quiet controls under a message.
fn row_action(icon: ImageSrc, label: &'static str, action: impl Fn() + 'static) -> ButtonElement {
    button()
        .accessibility_label(label)
        .on_press(action)
        .size(px(theme::CHIP_HEIGHT))
        .flex_shrink_0()
        .rounded_full()
        .items_center()
        .justify_center()
        .hit_slop(px(6.0))
        .active(|style| style.bg(theme::row_pressed_bg()))
        .disabled_style(|style| style.opacity(0.4))
        .child(svg(icon).size(px(15.0)).text_color(theme::text_muted))
}

fn copy_message(body: Memo<String>) -> ButtonElement {
    row_action(
        icon!("copy"),
        copy::text("Copy", "复制", "複製"),
        move || {
            crate::motion::tick();
            // 0.7 answers whether the clipboard took it; this row has no use
            // for the answer, so the future is dropped explicitly.
            drop(set_clipboard_text(body.get_untracked()));
        },
    )
    .disabled(move || body.with(String::is_empty))
}

fn share_message(body: Memo<String>) -> ButtonElement {
    row_action(
        icon!("upload"),
        copy::text("Share", "分享", "分享"),
        move || {
            let text = body.get_untracked();
            spawn(async move {
                let _ =
                    nsh_extra::share::show(nsh_extra::share::ShareRequest::new().text(text)).await;
            });
        },
    )
    .disabled(move || body.with(String::is_empty))
}

#[allow(clippy::too_many_arguments)]
fn reasoning_row(
    row_id: Memo<String>,
    body: Memo<String>,
    streaming: Memo<bool>,
    expanded: Memo<bool>,
    expandable: Memo<bool>,
    rail: Rail,
    clock: crate::ui::activity::ActivityClock,
    toggle: Rc<dyn Fn()>,
    query: Signal<String>,
    active: Memo<bool>,
) -> impl IntoElement {
    let title = computed(move || copy::text("Thought", "思考", "思考").to_owned());
    let paced_body = crate::motion::paced_streaming_body(row_id, body, streaming);
    // An opened thought hangs off its icon: the desktop draws a hairline from
    // under the brain down beside the body, so the prose reads as that row's
    // rather than as a paragraph that happens to sit below it. The fold's own
    // rail deliberately stops at a paragraph (`starts_prose`), so the line the
    // body needs is asked for here instead of being inherited.
    let opened_rail = Rail {
        above: rail.above,
        below: computed(move || rail.below.get() || expanded.get()),
    };
    step(
        opened_rail,
        step_node(icon!("brain"), move || {
            if streaming.get() {
                theme::accent_blue()
            } else {
                theme::text_muted()
            }
        }),
        step_line(
            title,
            streaming,
            expanded,
            expandable,
            clock,
            query,
            active,
            move || toggle(),
        ),
        when(
            move || expanded.get(),
            move || {
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .pb(px(theme::SPACING_SM))
                    .style_when(
                        move || streaming.get(),
                        |style| {
                            style
                                .max_h(theme::line_height_for(theme::font_detail()) * 6.0)
                                .overflow_hidden()
                                .justify_end()
                        },
                    )
                    .child(find::marked_markdown_view(
                        paced_body,
                        query,
                        active,
                        streaming,
                        |view| {
                            view.flex_shrink_0()
                                .selectable(true)
                                .text_size(px(theme::font_detail()))
                                .text_color(theme::text_muted)
                        },
                    ))
            },
        ),
    )
}

#[allow(clippy::too_many_arguments)]
fn activity_row(
    title: Memo<String>,
    body: Memo<String>,
    entry: Memo<Option<TimelineEntry>>,
    running: Memo<bool>,
    expanded: Memo<bool>,
    expandable: Memo<bool>,
    rail: Rail,
    on_toggle: Rc<dyn Fn()>,
    on_open_attachment: OpenAttachment,
    on_retry_image: Rc<dyn Fn()>,
    query: Signal<String>,
    active: Memo<bool>,
) -> impl IntoElement {
    // A row filed under a group steps in from the rows of the fold itself.
    let grouped = computed(move || {
        entry.with(|entry| {
            entry
                .as_ref()
                .and_then(|entry| entry.parent_id.as_deref())
                .is_some_and(|id| id.starts_with("activity-group:"))
        })
    });
    let activity = computed(move || {
        entry.with(|entry| entry.as_ref().and_then(|entry| entry.activity.clone()))
    });
    let failed = computed(move || {
        activity.with(|value| value.as_ref().is_some_and(|activity| activity.failed))
    });
    let target = computed(move || {
        activity.with(|value| {
            value
                .as_ref()
                .map(|activity| activity.target.clone())
                .unwrap_or_default()
        })
    });
    let label = move || {
        let mut label = title.get();
        activity.with(|value| {
            if let Some(activity) = value.as_ref() {
                let target = activity.path.as_deref().unwrap_or(&activity.target);
                if !target.is_empty() {
                    label.push(' ');
                    label.push_str(target);
                }
            }
        });
        SharedString::from(label)
    };
    let ink = move || {
        if failed.get() {
            theme::accent_red()
        } else if running.get() {
            theme::accent_blue()
        } else {
            theme::text_muted()
        }
    };
    step(
        rail,
        dynamic(move || {
            svg(activity_glyph_icon(activity.with(|value| {
                value
                    .as_ref()
                    .map(|activity| activity.glyph)
                    .unwrap_or(ActivityGlyph::Tool)
            })))
            .size(px(15.0))
            .text_color(ink)
        }),
        button()
            .w_full()
            .min_h(px(STEP_HEIGHT))
            .flex_row()
            .items_center()
            .gap(px(theme::SPACING_SM))
            .rounded(px(theme::RADIUS_CONTROL))
            .my(px(2.0))
            .style_when(
                move || grouped.get(),
                |style| style.pl(px(theme::SPACING_SM)),
            )
            .accessibility_label(label)
            .active(|style| style.bg(theme::row_pressed_bg()))
            .disabled(move || !expandable.get())
            .on_press(move || on_toggle())
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(find::marked_line(title, query, active, |line| {
                        line.min_w(px(0.0))
                            .truncate()
                            .text_size(px(theme::font_detail()))
                            .text_color(theme::text_secondary)
                    }))
                    .child(when(
                        move || !target.with(String::is_empty),
                        move || {
                            view().flex_1().min_w(px(0.0)).child(find::marked_line(
                                target,
                                query,
                                active,
                                |line| {
                                    line.truncate()
                                        .text_size(px(theme::font_detail()))
                                        .text_color(theme::text_muted)
                                },
                            ))
                        },
                    )),
            )
            // An edit's size, in the colours a diff uses: the reader can tell
            // a one-line touch from a rewrite without opening the row.
            .child(when(
                move || {
                    activity.with(|value| {
                        value
                            .as_ref()
                            .is_some_and(|activity| activity.added_lines.is_some())
                    })
                },
                move || {
                    let added = computed(move || {
                        activity.with(|value| {
                            value
                                .as_ref()
                                .and_then(|activity| activity.added_lines)
                                .unwrap_or(0)
                        })
                    });
                    let removed = computed(move || {
                        activity.with(|value| {
                            value
                                .as_ref()
                                .and_then(|activity| activity.removed_lines)
                                .unwrap_or(0)
                        })
                    });
                    view()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .gap(px(4.0))
                        .child(
                            text(move || format!("+{}", added.get()))
                                .text_size(px(theme::font_micro()))
                                .text_color(theme::accent_success()),
                        )
                        .child(
                            text(move || format!("-{}", removed.get()))
                                .text_size(px(theme::font_micro()))
                                .text_color(theme::accent_red()),
                        )
                },
            ))
            .child(dynamic(move || {
                if failed.get() {
                    text(copy::text("Failed", "失败", "失敗"))
                        .flex_shrink_0()
                        .text_size(px(theme::font_micro()))
                        .text_color(theme::accent_red)
                        .into_element()
                } else {
                    // A running row keeps its last reported duration rather
                    // than a spinner: a turn runs several calls at once, and a
                    // ring on every one of them turned the transcript into a
                    // column of blinking dots. The fold's own header already
                    // says the turn is still working.
                    text(activity.with(|value| {
                        value
                            .as_ref()
                            .and_then(|activity| activity.duration.clone())
                            .unwrap_or_default()
                    }))
                    .flex_shrink_0()
                    .text_size(px(theme::font_micro()))
                    .text_color(theme::text_muted)
                    .into_element()
                }
            }))
            .child(when(
                move || expandable.get(),
                move || disclosure_chevron(expanded),
            )),
        view()
            .w_full()
            .min_w(px(0.0))
            .child(when(
                move || failed.get() && !expanded.get(),
                move || {
                    text(move || {
                        activity.with(|value| {
                            value
                                .as_ref()
                                .and_then(|activity| activity.error.clone())
                                .unwrap_or_default()
                        })
                    })
                    .truncate()
                    .pb(px(theme::SPACING_XS))
                    .text_size(px(theme::font_micro()))
                    .text_color(theme::accent_red)
                },
            ))
            .child(when(move || expanded.get(), {
                let on_open_attachment = on_open_attachment.clone();
                let on_retry_image = on_retry_image.clone();
                move || {
                    activity_details_view(
                        activity,
                        body,
                        on_open_attachment.clone(),
                        on_retry_image.clone(),
                        query,
                        active,
                    )
                }
            })),
    )
}

fn activity_glyph_icon(glyph: ActivityGlyph) -> ImageSrc {
    match glyph {
        // The desktop's own marks for each kind of work, so a command or an
        // edit reads the same on both clients: a closed folder for a listing,
        // a pencil for an edit, a person for a hand-off, a signal for a retry,
        // and a spark for anything the others do not name.
        ActivityGlyph::Command => icon!("square-terminal"),
        ActivityGlyph::Search => icon!("search"),
        ActivityGlyph::Directory => icon!("folder"),
        ActivityGlyph::Read => icon!("file-text"),
        ActivityGlyph::Edit => icon!("pencil"),
        ActivityGlyph::Create => icon!("file-plus"),
        ActivityGlyph::Delete => icon!("trash-2"),
        ActivityGlyph::Plan => icon!("list-checks"),
        ActivityGlyph::Agent => icon!("user"),
        ActivityGlyph::Image => icon!("image"),
        ActivityGlyph::Integration => icon!("plug-zap"),
        ActivityGlyph::Web => icon!("globe"),
        ActivityGlyph::Retry => icon!("wifi-outlined"),
        ActivityGlyph::Tool => icon!("zap"),
    }
}

/// Maximum width of a viewed-image preview card inside the mobile timeline.
pub(crate) const VIEWED_IMAGE_MAX_WIDTH_PT: f32 = 260.0;
/// Maximum height of a viewed-image preview card inside the mobile timeline.
pub(crate) const VIEWED_IMAGE_MAX_HEIGHT_PT: f32 = 180.0;
/// Smallest edge length so tiny icons remain easy to tap on touch screens.
const VIEWED_IMAGE_MIN_EDGE_PT: f32 = 48.0;
/// Fallback 16:10 plate aspect ratio when image dimensions are unavailable.
const VIEWED_IMAGE_FALLBACK_ASPECT: f32 = 16.0 / 10.0;

/// Computes bounded, aspect-ratio-preserving preview card dimensions in logical
/// points: preserves intrinsic aspect ratio, never upscales small images past
/// their intrinsic pixels, shrinks cleanly on narrow mobile viewports, and
/// falls back to a clean 16:10 plate when dimensions are unknown.
pub(crate) fn viewed_image_card_size(
    intrinsic: Option<(u32, u32)>,
    available_width: f32,
) -> (f32, f32) {
    let max_width = VIEWED_IMAGE_MAX_WIDTH_PT
        .min(if available_width.is_finite() && available_width > 0.0 {
            available_width
        } else {
            VIEWED_IMAGE_MAX_WIDTH_PT
        })
        .max(VIEWED_IMAGE_MIN_EDGE_PT);
    let max_height = VIEWED_IMAGE_MAX_HEIGHT_PT;

    let Some((width, height)) = intrinsic
        .filter(|(w, h)| *w > 0 && *h > 0)
        .map(|(w, h)| (w as f32, h as f32))
    else {
        let card_w = max_width.min(max_height * VIEWED_IMAGE_FALLBACK_ASPECT);
        return (
            card_w.round(),
            (card_w / VIEWED_IMAGE_FALLBACK_ASPECT).round(),
        );
    };

    let scale = (max_width / width).min(max_height / height).min(1.0);
    let card_w = (width * scale)
        .clamp(VIEWED_IMAGE_MIN_EDGE_PT.min(max_width), max_width)
        .round();
    let card_h = (height * scale)
        .clamp(VIEWED_IMAGE_MIN_EDGE_PT.min(max_height), max_height)
        .round();
    (card_w, card_h)
}

fn viewed_image_preview_section(
    images: ActivityImageState,
    on_open_attachment: OpenAttachment,
    on_retry_image: Rc<dyn Fn()>,
) -> AnyElement {
    let available_width = (window().width.0 - 72.0).max(120.0);
    match images {
        ActivityImageState::None => view().into_element(),
        ActivityImageState::Loading => {
            let (card_w, card_h) = viewed_image_card_size(None, available_width);
            view()
                .test_id("activity-viewed-image-loading")
                .w(px(card_w))
                .h(px(card_h))
                .max_w_full()
                .rounded(px(theme::RADIUS_GROUP))
                .border_1()
                .border_color(theme::hairline)
                .bg(theme::fill)
                .items_center()
                .justify_center()
                .gap(px(theme::SPACING_XS))
                .child(
                    svg(icon!("image"))
                        .size(px(22.0))
                        .text_color(theme::text_muted),
                )
                .child(
                    text(copy::text(
                        "Loading image…",
                        "正在加载图片…",
                        "正在載入圖片…",
                    ))
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::text_muted),
                )
                .into_element()
        }
        ActivityImageState::Failed => {
            let (card_w, _) = viewed_image_card_size(None, available_width);
            let on_retry = on_retry_image;
            button()
                .test_id("activity-viewed-image-failed")
                .accessibility_label(copy::text(
                    "Retry loading image preview",
                    "重试加载图片预览",
                    "重試載入圖片預覽",
                ))
                .on_press(move || {
                    crate::motion::tick();
                    on_retry();
                })
                .w(px(card_w))
                .min_h(px(84.0))
                .max_w_full()
                .px(px(theme::SPACING_MD))
                .py(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_GROUP))
                .border_1()
                .border_color(theme::hairline)
                .bg(theme::fill)
                .items_center()
                .justify_center()
                .gap(px(theme::SPACING_XS))
                .active(|style| style.bg(theme::row_pressed_bg()))
                .child(
                    svg(icon!("image"))
                        .size(px(20.0))
                        .text_color(theme::text_muted),
                )
                .child(
                    text(copy::text(
                        "Image preview unavailable",
                        "无法加载图片预览",
                        "無法載入圖片預覽",
                    ))
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::text_secondary),
                )
                .child(
                    text(copy::text("Tap to retry", "轻点重试", "點選重試"))
                        .text_size(px(theme::font_micro()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::accent_blue),
                )
                .into_element()
        }
        ActivityImageState::Ready(previews) => view()
            .w_full()
            .min_w(px(0.0))
            .flex_col()
            .gap(px(theme::SPACING_SM))
            .children(previews.into_iter().map(move |preview| {
                let on_open = on_open_attachment.clone();
                let intrinsic = (preview.width > 0 && preview.height > 0)
                    .then_some((preview.width, preview.height));
                let (card_w, card_h) = viewed_image_card_size(intrinsic, available_width);
                let test_id = format!("activity-viewed-image:{}", preview.id);
                let accessibility_label = format!(
                    "{}: {}",
                    copy::text("Preview image", "预览图片", "預覽圖片"),
                    preview.label
                );
                let thumb_uri = preview.thumbnail_uri.clone();
                let attachment_for_preview = AttachmentItem {
                    id: preview.id,
                    label: preview.label,
                    mime_type: preview.mime_type,
                    uri: preview.full_uri,
                    thumbnail_uri: Some(preview.thumbnail_uri),
                };
                button()
                    .test_id(&test_id)
                    .accessibility_label(accessibility_label)
                    .on_press(move || {
                        crate::motion::tick();
                        on_open(&attachment_for_preview);
                    })
                    .w(px(card_w))
                    .h(px(card_h))
                    .max_w_full()
                    .rounded(px(theme::RADIUS_GROUP))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme::hairline)
                    .bg(theme::fill)
                    .items_center()
                    .justify_center()
                    .active(|style| style.opacity(0.8))
                    .child(
                        image(ImageSrc::from(thumb_uri))
                            .size_full()
                            .object_fit(nsh_core::ResizeMode::Contain),
                    )
            }))
            .into_element(),
    }
}

fn activity_details_view(
    activity: Memo<Option<ActivityView>>,
    body: Memo<String>,
    on_open_attachment: OpenAttachment,
    on_retry_image: Rc<dyn Fn()>,
    query: Signal<String>,
    active: Memo<bool>,
) -> impl IntoElement {
    dynamic(move || {
        let (details_loading, details_pending, images) = activity.with(|activity| {
            activity
                .as_ref()
                .map_or((false, false, ActivityImageState::None), |activity| {
                    (
                        activity.details_loading,
                        activity.details_pending,
                        activity.images.clone(),
                    )
                })
        });
        let has_image_section = images != ActivityImageState::None;
        let details = activity
            .with(|activity| activity.as_ref().map(|activity| activity.details.clone()))
            .unwrap_or_else(|| {
                let body = body.get();
                vec![ActivityDetail {
                    label: copy::text("Details", "详情", "詳細資料").to_owned(),
                    text: body.clone(),
                    copy: body,
                }]
            });
        view()
            .w_full()
            .min_w(px(0.0))
            .gap(px(theme::SPACING_SM))
            .pb(px(theme::SPACING_SM))
            .when(has_image_section, |body| {
                body.child(viewed_image_preview_section(
                    images,
                    on_open_attachment.clone(),
                    on_retry_image.clone(),
                ))
            })
            .when(details.is_empty() && !has_image_section, |body| {
                body.child(
                    text(if details_loading {
                        copy::text("Loading details…", "正在加载详情…", "正在載入詳細資料…")
                    } else if details_pending {
                        copy::text("Details unavailable", "详情不可用", "詳細資料無法使用")
                    } else {
                        copy::text("No details", "没有详情", "沒有詳細資料")
                    })
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::text_muted),
                )
            })
            .children(details.into_iter().map(|detail| {
                let label = copy::text("Copy {label}", "复制{label}", "複製{label}")
                    .replace("{label}", &detail.label);
                let text_of_detail = computed({
                    let text = detail.text.clone();
                    move || text.clone()
                });
                // One block of a step's detail: what it is, the way to take
                // it away, and the text itself in a well.
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .rounded(px(theme::RADIUS_CHIP))
                    .bg(theme::fill)
                    .pl(px(theme::SPACING_MD))
                    .pr(px(theme::SPACING_XS))
                    .pb(px(theme::SPACING_SM))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .child(
                                text(detail.label)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(theme::font_hint()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::text_muted),
                            )
                            .child(
                                row_action(
                                    icon!("copy"),
                                    copy::text("Copy detail", "复制详情", "複製詳細資料"),
                                    move || {
                                        crate::motion::tick();
                                        drop(set_clipboard_text(detail.copy.clone()));
                                    },
                                )
                                .accessibility_label(label),
                            ),
                    )
                    .child({
                        let selection = pager::track_text_selection();
                        scroll().max_h(px(192.0)).w_full().child(
                            view()
                                .w_full()
                                .pr(px(theme::SPACING_SM))
                                .selectable(true)
                                .on_text_selection_change(move |event: &TextSelectionEvent| {
                                    selection.set_active(!event.text.is_empty());
                                })
                                .child(find::marked_line(text_of_detail, query, active, |line| {
                                    line.w_full()
                                        .font_family("monospace")
                                        .select_text()
                                        .text_size(px(theme::font_micro()))
                                        .line_height(theme::line_height_for(theme::font_micro()))
                                        .text_color(theme::text_secondary)
                                })),
                        )
                    })
            }))
    })
}

/// The files a turn changed: a card with a row a file.
fn changes_card(
    title: Memo<String>,
    entry: Memo<Option<TimelineEntry>>,
    reveal: RevealRow,
    open_file: Rc<dyn Fn(&str)>,
    query: Signal<String>,
    active: Memo<bool>,
) -> impl IntoElement {
    const PREVIEW_FILES: usize = 3;
    let files = computed(move || {
        entry.with(|entry| {
            entry
                .as_ref()
                .map(|entry| entry.changed_files.clone())
                .unwrap_or_default()
        })
    });
    let expanded = signal(false);
    let expandable = computed(move || files.with(|files| files.len() > PREVIEW_FILES));
    view().w_full().py(px(theme::SPACING_SM)).child(
        surface::card()
            .child(
                button()
                    .w_full()
                    .min_h(px(theme::ROW_HEIGHT))
                    .px(px(surface::ROW_INSET))
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACING_MD))
                    .accessibility_label(move || SharedString::from(title.get()))
                    .active(|style| style.bg(theme::row_pressed_bg()))
                    .disabled(move || !expandable.get())
                    .on_press(move || expanded.update(|expanded| *expanded = !*expanded))
                    .child(surface::tile(icon!("file-code")))
                    .child(view().flex_1().min_w(px(0.0)).child(find::marked_line(
                        title,
                        query,
                        active,
                        |line| {
                            line.truncate()
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground)
                        },
                    )))
                    .child(when(
                        move || expandable.get(),
                        move || disclosure_chevron(computed(move || expanded.get())),
                    )),
            )
            .child(each(
                move || {
                    files.with(|files| {
                        files
                            .iter()
                            .take(if expanded.get() {
                                files.len()
                            } else {
                                PREVIEW_FILES
                            })
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                },
                |file| file.path.clone(),
                move |file, _| {
                    let open_file = open_file.clone();
                    let reveal = reveal.clone();
                    let name = move || {
                        file.with(|file| {
                            file.path
                                .rsplit('/')
                                .next()
                                .unwrap_or(&file.path)
                                .to_owned()
                        })
                    };
                    let folder = move || {
                        file.with(|file| {
                            file.path
                                .rsplit_once('/')
                                .map_or_else(String::new, |(folder, _)| folder.to_owned())
                        })
                    };
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .border_t_1()
                        .border_color(theme::hairline)
                        .pr(px(theme::SPACING_SM))
                        .child(
                            button()
                                .flex_1()
                                .min_w(px(0.0))
                                .min_h(px(theme::TOUCH_TARGET + 2.0))
                                .pl(px(surface::ROW_INSET))
                                .justify_center()
                                .items_start()
                                .accessibility_label(move || {
                                    file.with(|file| SharedString::from(file.path.clone()))
                                })
                                .disabled(move || file.with(|file| file.deleted))
                                .active(|style| style.bg(theme::row_pressed_bg()))
                                .child(
                                    text(name)
                                        .w_full()
                                        .truncate()
                                        .text_size(px(theme::font_caption()))
                                        .font_family("monospace")
                                        .text_color(move || {
                                            if file.with(|file| file.deleted) {
                                                theme::text_muted()
                                            } else {
                                                theme::foreground()
                                            }
                                        }),
                                )
                                .child(when(
                                    move || !folder().is_empty(),
                                    move || {
                                        text(folder)
                                            .w_full()
                                            .truncate()
                                            .text_size(px(theme::font_hint()))
                                            .text_color(theme::text_muted)
                                    },
                                ))
                                .on_press(move || {
                                    open_file(&file.with_untracked(|file| file.path.clone()))
                                }),
                        )
                        .child(surface::ghost_button(
                            icon!("chevrons-right-left"),
                            copy::text("View changes", "查看变更", "檢視變更"),
                            move || reveal(&file.with_untracked(|file| file.row_id.clone()), true),
                        ))
                },
            )),
    )
}

/// A question the Agent asked and how it was answered, kept in the record.
fn decision_card(
    title: Memo<String>,
    body: Memo<String>,
    meta: Memo<String>,
    is_question: Memo<bool>,
    query: Signal<String>,
    active: Memo<bool>,
) -> impl IntoElement {
    let settled = computed(|| false);
    view().w_full().py(px(6.0)).child(
        surface::card()
            .px(px(surface::ROW_INSET))
            .py(px(theme::SPACING_MD))
            .gap(px(theme::SPACING_XS))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACING_SM))
                    .child(
                        text(move || title.get())
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    )
                    .child(when(
                        move || !meta.with(String::is_empty),
                        move || {
                            surface::badge(
                                move || SharedString::from(meta.get()),
                                theme::text_secondary,
                            )
                        },
                    )),
            )
            .child(when(
                move || !body.with(|value| value.trim().is_empty()),
                move || {
                    dynamic(move || {
                        if is_question.get() {
                            find::marked_markdown_view(body, query, active, settled, |view| {
                                view.w_full()
                                    .min_w(px(0.0))
                                    .selectable(true)
                                    .text_size(px(theme::font_caption()))
                                    .line_height(theme::line_height_for(theme::font_caption()))
                                    .text_color(theme::text_secondary)
                            })
                            .into_element()
                        } else {
                            find::marked_line(body, query, active, |line| {
                                line.text_size(px(theme::font_caption()))
                                    .line_height(theme::line_height_for(theme::font_caption()))
                                    .text_color(theme::text_secondary)
                            })
                            .into_element()
                        }
                    })
                },
            )),
    )
}

/// A failure: what went wrong, on the tint failures are told by.
fn error_card(body: Memo<String>, query: Signal<String>, active: Memo<bool>) -> impl IntoElement {
    let selection = pager::track_text_selection();
    view().w_full().py(px(6.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(10.0))
            .rounded(px(theme::RADIUS_GROUP))
            .bg(move || theme::tint(theme::accent_red()))
            .px(px(surface::ROW_INSET))
            .py(px(theme::SPACING_MD))
            .child(surface::status_dot(theme::accent_red).mt(px(6.0)))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .selectable(true)
                    .on_text_selection_change(move |event: &TextSelectionEvent| {
                        selection.set_active(!event.text.is_empty());
                    })
                    .child(find::marked_line(body, query, active, |line| {
                        line.select_text()
                            .text_size(px(theme::font_detail()))
                            .line_height(theme::line_height_for(theme::font_detail()))
                            .text_color(theme::accent_red)
                    })),
            ),
    )
}

/// Dispatches `/`, `@`, and `$` composer trigger queries for the current draft.
#[allow(clippy::too_many_arguments)]
pub(crate) fn trigger_composer_palettes(
    text: &str,
    commands: Signal<Vec<CommandEntry>>,
    commands_status: Signal<PaletteStatus>,
    mentions: Signal<Vec<CommandEntry>>,
    mentions_status: Signal<PaletteStatus>,
    skills: Signal<Vec<CommandEntry>>,
    skills_status: Signal<PaletteStatus>,
    on_command: &CommandQuery,
    on_mention: &MentionQuery,
    on_skill: &MentionQuery,
) {
    match slash_query(text) {
        Some(query) => on_command(query),
        None => {
            commands.set(Vec::new());
            commands_status.set(PaletteStatus::Idle);
        }
    }
    match mention_query(text) {
        Some(query) => on_mention(&query),
        None => {
            mentions.set(Vec::new());
            mentions_status.set(PaletteStatus::Idle);
        }
    }
    match skill_query(text) {
        Some(query) => on_skill(&query),
        None => {
            skills.set(Vec::new());
            skills_status.set(PaletteStatus::Idle);
        }
    }
}

/// The `/`, `@`, and `$` palettes stacked above a composer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn composer_palettes(
    draft: Signal<String>,
    commands: Signal<Vec<CommandEntry>>,
    commands_status: Signal<PaletteStatus>,
    mentions: Signal<Vec<CommandEntry>>,
    mentions_status: Signal<PaletteStatus>,
    skills: Signal<Vec<CommandEntry>>,
    skills_status: Signal<PaletteStatus>,
    on_command: CommandQuery,
    on_mention: MentionQuery,
    on_skill: MentionQuery,
    on_arm: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_shrink_0()
        .flex_col()
        .child(when(
            move || palette_should_show(draft, commands, commands_status, PaletteKind::Slash),
            {
                let on_command = on_command.clone();
                let on_arm = on_arm.clone();
                move || {
                    command_palette(
                        commands,
                        commands_status,
                        draft,
                        PaletteKind::Slash,
                        on_command.clone(),
                        on_arm.clone(),
                    )
                }
            },
        ))
        .child(when(
            move || palette_should_show(draft, mentions, mentions_status, PaletteKind::Mention),
            {
                let on_mention = on_mention.clone();
                let on_arm = on_arm.clone();
                move || {
                    command_palette(
                        mentions,
                        mentions_status,
                        draft,
                        PaletteKind::Mention,
                        on_mention.clone(),
                        on_arm.clone(),
                    )
                }
            },
        ))
        .child(when(
            move || palette_should_show(draft, skills, skills_status, PaletteKind::Skill),
            move || {
                command_palette(
                    skills,
                    skills_status,
                    draft,
                    PaletteKind::Skill,
                    on_skill.clone(),
                    on_arm.clone(),
                )
            },
        ))
}

fn palette_query(draft: &str, kind: PaletteKind) -> Option<String> {
    match kind {
        PaletteKind::Slash => slash_query(draft).map(|query| query.trim().to_lowercase()),
        PaletteKind::Mention => mention_query(draft).map(|query| query.trim().to_lowercase()),
        PaletteKind::Skill => skill_query(draft).map(|query| query.trim().to_lowercase()),
    }
}

fn palette_entry_matches(entry: &CommandEntry, query: &str) -> bool {
    query.is_empty()
        || entry.label.to_lowercase().contains(query)
        || entry.insertion.to_lowercase().contains(query)
        || entry.description.to_lowercase().contains(query)
}

fn palette_should_show(
    draft: Signal<String>,
    entries: Signal<Vec<CommandEntry>>,
    status: Signal<PaletteStatus>,
    kind: PaletteKind,
) -> bool {
    let Some(query) = draft.with(|draft| palette_query(draft, kind)) else {
        return false;
    };
    if matches!(
        status.get(),
        PaletteStatus::Loading | PaletteStatus::Error(_)
    ) {
        return true;
    }
    entries.with(|entries| {
        entries
            .iter()
            .any(|entry| palette_entry_matches(entry, &query))
    })
}

fn palette_loading_label(kind: PaletteKind) -> &'static str {
    match kind {
        PaletteKind::Slash => copy::text("Loading commands…", "正在加载命令…", "正在載入命令…"),
        PaletteKind::Mention => copy::text(
            "Searching files & refs…",
            "正在搜索文件与引用…",
            "正在搜尋檔案與參照…",
        ),
        PaletteKind::Skill => copy::text("Loading skills…", "正在加载技能…", "正在載入技能…"),
    }
}

fn palette_error_label(kind: PaletteKind) -> &'static str {
    match kind {
        PaletteKind::Slash => copy::text("Couldn't load commands", "命令加载失败", "命令載入失敗"),
        PaletteKind::Mention => copy::text(
            "Couldn't search files & refs",
            "文件与引用加载失败",
            "檔案與參照載入失敗",
        ),
        PaletteKind::Skill => copy::text("Couldn't load skills", "技能加载失败", "技能載入失敗"),
    }
}

/// The `/`, `@`, or `$` command palette, above the composer.
///
/// The list is what the runtime offers, narrowed by the active trigger's
/// fragment; pressing a row writes its insertion into the composer.
fn command_palette(
    commands: Signal<Vec<CommandEntry>>,
    status: Signal<PaletteStatus>,
    draft: Signal<String>,
    kind: PaletteKind,
    on_query: Rc<dyn Fn(&str)>,
    on_arm: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let has_matches = computed(move || {
        let query = draft
            .with(|draft| palette_query(draft, kind))
            .unwrap_or_default();
        commands.with(|commands| {
            commands
                .iter()
                .any(|command| palette_entry_matches(command, &query))
        })
    });
    view()
        .w_full()
        .flex_shrink_0()
        .px(px(theme::SPACING_MD))
        .pb(px(theme::SPACING_XS))
        .child(
            surface::card().max_h(px(240.0)).shadow_md().child(
                scroll().max_h(px(240.0)).child(
                    view()
                        .flex_col()
                        .child(when(
                            move || status.get() == PaletteStatus::Loading,
                            move || {
                                view()
                                    .w_full()
                                    .min_h(px(theme::TOUCH_TARGET))
                                    .px(px(surface::ROW_INSET))
                                    .py(px(theme::SPACING_SM))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(theme::SPACING_SM))
                                    .style_when(
                                        move || has_matches.get(),
                                        |style| style.border_b_1().border_b_color(theme::hairline),
                                    )
                                    .child(crate::ui::activity::spinner(14.0, theme::text_muted))
                                    .child(
                                        text(palette_loading_label(kind))
                                            .text_size(px(theme::font_detail()))
                                            .text_color(theme::text_muted),
                                    )
                            },
                        ))
                        .child(when(
                            move || matches!(status.get(), PaletteStatus::Error(_)),
                            {
                                let on_query = on_query.clone();
                                move || {
                                    let on_query = on_query.clone();
                                    view()
                                        .w_full()
                                        .min_h(px(theme::TOUCH_TARGET))
                                        .px(px(surface::ROW_INSET))
                                        .py(px(theme::SPACING_SM))
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(theme::SPACING_SM))
                                        .style_when(
                                            move || has_matches.get(),
                                            |style| {
                                                style.border_b_1().border_b_color(theme::hairline)
                                            },
                                        )
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .flex_col()
                                                .gap(px(1.0))
                                                .child(
                                                    text(palette_error_label(kind))
                                                        .truncate()
                                                        .text_size(px(theme::font_detail()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::foreground),
                                                )
                                                .child(when(
                                                    move || {
                                                        matches!(
                                                            status.get(),
                                                            PaletteStatus::Error(ref message)
                                                                if !message.is_empty()
                                                        )
                                                    },
                                                    move || {
                                                        text(move || match status.get() {
                                                            PaletteStatus::Error(message) => {
                                                                message
                                                            }
                                                            _ => SharedString::default(),
                                                        })
                                                        .truncate()
                                                        .text_size(px(theme::font_micro()))
                                                        .text_color(theme::text_muted)
                                                    },
                                                )),
                                        )
                                        .child(
                                            button()
                                                .on_press(move || {
                                                    let text = draft.get_untracked();
                                                    let raw = match kind {
                                                        PaletteKind::Slash => {
                                                            slash_query(&text).map(str::to_owned)
                                                        }
                                                        PaletteKind::Mention => {
                                                            mention_query(&text)
                                                        }
                                                        PaletteKind::Skill => skill_query(&text),
                                                    };
                                                    if let Some(query) = raw {
                                                        on_query(&query);
                                                    }
                                                })
                                                .min_h(px(32.0))
                                                .px(px(theme::SPACING_SM))
                                                .rounded(px(theme::RADIUS_CONTROL))
                                                .bg(theme::fill)
                                                .items_center()
                                                .justify_center()
                                                .active(|style| style.opacity(0.6))
                                                .child(
                                                    text(copy::text("Retry", "重试", "重試"))
                                                        .text_size(px(theme::font_caption()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::primary),
                                                ),
                                        )
                                }
                            },
                        ))
                        .child(each(
                            move || {
                                let query = draft
                                    .with(|draft| palette_query(draft, kind))
                                    .unwrap_or_default();
                                commands.with(|commands| {
                                    commands
                                        .iter()
                                        .filter(|command| palette_entry_matches(command, &query))
                                        .cloned()
                                        .collect::<Vec<_>>()
                                })
                            },
                            |command| command.id.clone(),
                            {
                                let on_arm = on_arm.clone();
                                move |command, _| {
                                    command_row(command, draft, status, kind, on_arm.clone())
                                }
                            },
                        )),
                ),
            ),
        )
}

fn command_row(
    command: ReadSignal<CommandEntry>,
    draft: Signal<String>,
    status: Signal<PaletteStatus>,
    kind: PaletteKind,
    on_arm: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    button()
        .on_press(move || {
            let command = command.get_untracked();
            on_arm(&command.id);
            let insertion = command.insertion;
            draft.set(match kind {
                PaletteKind::Slash => insert_slash(&draft.get_untracked(), &insertion),
                PaletteKind::Mention => insert_mention(&draft.get_untracked(), &insertion),
                PaletteKind::Skill => insert_skill(&draft.get_untracked(), &insertion),
            });
            status.set(PaletteStatus::Idle);
        })
        .w_full()
        .min_h(px(theme::TOUCH_TARGET))
        .px(px(surface::ROW_INSET))
        .py(px(theme::SPACING_SM))
        .flex_col()
        .items_start()
        .justify_center()
        .gap(px(1.0))
        .border_b_1()
        .border_b_color(theme::hairline)
        .active(|style| style.bg(theme::row_pressed_bg()))
        .child(
            text(move || command.get().label)
                .truncate()
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        )
        .child(when(
            move || command.with(|command| !command.description.is_empty()),
            move || {
                text(move || command.get().description)
                    .truncate()
                    .text_size(px(theme::font_micro()))
                    .text_color(theme::text_muted)
            },
        ))
}

/// The permission card, above the composer.
///
/// The Agent is blocked while this shows, so it is a first-class action, not a
/// timeline row: the title says what is being asked, the lines say what it
/// would do, and every answer the runtime allows is a button.
fn permission_card(
    pending: Signal<Option<PendingPermission>>,
    resolving: Signal<bool>,
    on_permission: PermissionAction,
) -> impl IntoElement {
    let request = pending.get_untracked().expect("shown while pending");
    let request_id = request.request_id.clone();
    // Two answers stand side by side, the one that lets the Agent go on at
    // the trailing edge; more than two stack, in the runtime's order.
    let paired = request.options.len() == 2;
    let mut options = request.options;
    if paired {
        options.sort_by_key(|option| option.choice == PermissionChoice::Allow);
    }
    let buttons = options.into_iter().map({
        let on_permission = on_permission.clone();
        let request_id = request_id.clone();
        move |option| {
            let id = request_id.clone();
            let choice = option.choice;
            let label = option.label.clone();
            let on_permission = on_permission.clone();
            let answer = move || on_permission(&id, &option);
            let button = if choice == PermissionChoice::Allow {
                action::solid(label, answer)
            } else {
                action::tonal(label, answer)
            };
            let button = if paired {
                button.flex_1().min_w(px(0.0))
            } else {
                button.w_full()
            };
            button.disabled(move || resolving.get())
        }
    });
    let (headline, full_title) = permission_headline(&request.title);
    let caption = |line: String| {
        text(line)
            .text_size(px(theme::font_caption()))
            .line_height(theme::line_height_for(theme::font_caption()))
            .text_color(theme::text_secondary)
    };
    view()
        .w_full()
        .flex_shrink_0()
        .pl(move || px(center_safe_left_now() + theme::SPACING_MD))
        .pr(move || px(center_safe_right_now() + theme::SPACING_MD))
        .pb(px(theme::SPACING_XS))
        .child(
            waiting_card(headline)
                .max_w(px(layout::PROSE_MAX_WIDTH))
                .self_center()
                // A command, plan or diff can run to thousands of lines. It
                // scrolls in a bounded box, so the answers under it stay on
                // screen however long it is.
                .child(
                    scroll().max_h(px(280.0)).w_full().child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(theme::SPACING_XS))
                            .children(full_title.into_iter().map(caption))
                            .children(request.details.into_iter().map(caption)),
                    ),
                )
                .child(
                    view()
                        .w_full()
                        .gap(px(theme::SPACING_SM))
                        .pt(px(theme::SPACING_XS))
                        .when(paired, |row| row.flex_row())
                        .when(!paired, |column| column.flex_col())
                        .children(buttons),
                ),
        )
}

/// How much of a permission title the card's heading shows.
const PERMISSION_HEADLINE_CHARS: usize = 160;

/// A permission title as a heading: its first line, cut to
/// [`PERMISSION_HEADLINE_CHARS`]. When that cuts anything, the whole title
/// comes back too, to be shown in the card's scrolling body.
fn permission_headline(title: &str) -> (String, Option<String>) {
    let title = title.trim();
    let mut headline: String = title
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(PERMISSION_HEADLINE_CHARS)
        .collect();
    if headline.len() == title.len() {
        return (headline, None);
    }
    headline.push('…');
    (headline, Some(title.to_string()))
}

/// The question card, above the composer.
///
/// A question carries typed fields; the card draws a field per kind (a text
/// field, a row of choices, yes/no), checks the required ones, and submits or
/// declines. The Agent is blocked while it shows.
fn question_card(
    question: Signal<Option<PendingQuestion>>,
    resolving: Signal<bool>,
    on_question: QuestionAction,
) -> impl IntoElement {
    let request = question.get_untracked().expect("shown while pending");
    let request_id = request.request_id;
    let mut elements = Vec::new();
    let mut texts: Vec<(String, Signal<String>)> = Vec::new();
    let mut choices: Vec<(String, Signal<Option<String>>)> = Vec::new();
    let mut booleans: Vec<(String, Signal<Option<bool>>)> = Vec::new();
    let mut multis: Vec<(String, Signal<Vec<String>>)> = Vec::new();
    let mut required: Vec<(String, QuestionFieldKind)> = Vec::new();

    for field in request.fields {
        let QuestionField {
            id,
            title,
            description,
            required: is_required,
            kind,
        } = field;
        if is_required {
            required.push((id.clone(), kind.clone()));
        }
        let placeholder = title.clone();
        let mut column = view().w_full().gap(px(theme::SPACING_XS)).child(
            text(title)
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        );
        if let Some(description) = description.filter(|d| !d.trim().is_empty()) {
            column = column.child(markdown::static_block(
                description,
                theme::font_caption(),
                theme::text_muted,
            ));
        }
        match kind {
            QuestionFieldKind::Text { default } => {
                let value = signal(default.unwrap_or_default());
                texts.push((id.clone(), value));
                column = column.child(field::text_field_well(value, move || placeholder.clone()));
            }
            QuestionFieldKind::Choice { options, default } => {
                let selected = signal(default);
                choices.push((id.clone(), selected));
                let rows = options
                    .into_iter()
                    .map(move |option| choice_button(option.label, option.value, selected));
                column = column.child(view().flex_col().gap(px(theme::SPACING_XS)).children(rows));
            }
            QuestionFieldKind::Boolean { default } => {
                let selected = signal(default);
                booleans.push((id.clone(), selected));
                let yes = boolean_button(copy::text("Yes", "是", "是").to_owned(), true, selected);
                let no = boolean_button(copy::text("No", "否", "否").to_owned(), false, selected);
                column = column.child(
                    view()
                        .flex_row()
                        .gap(px(theme::SPACING_SM))
                        .child(yes)
                        .child(no),
                );
            }
            QuestionFieldKind::Multi { options, default } => {
                let chosen = signal(default);
                multis.push((id.clone(), chosen));
                let rows = options
                    .into_iter()
                    .map(move |option| multi_button(option.label, option.value, chosen));
                column = column.child(view().flex_col().gap(px(theme::SPACING_XS)).children(rows));
            }
        }
        elements.push(column.into_element());
    }

    let error = signal(None::<&'static str>);
    let texts_for_submit = texts.clone();
    let choices_for_submit = choices.clone();
    let booleans_for_submit = booleans.clone();
    let multis_for_submit = multis.clone();
    let required_for_submit = required.clone();
    let submit_request = request_id.clone();
    let submit = {
        let on_question = on_question.clone();
        move || {
            let mut answers = Vec::new();
            for (id, value) in &texts_for_submit {
                let text = value.get_untracked();
                if required_for_submit
                    .iter()
                    .any(|(required_id, _)| required_id == id)
                    && text.trim().is_empty()
                {
                    error.set(Some(copy::text(
                        "Fill in the required fields.",
                        "请填写必填项。",
                        "請填寫必填項目。",
                    )));
                    return;
                }
                answers.push((id.clone(), QuestionAnswer::Text(text)));
            }
            for (id, value) in &choices_for_submit {
                let Some(value) = value.get_untracked() else {
                    if required_for_submit
                        .iter()
                        .any(|(required_id, _)| required_id == id)
                    {
                        error.set(Some(copy::text(
                            "Choose an option for the required fields.",
                            "请为必填项选择一个选项。",
                            "請為必填項目選擇一個選項。",
                        )));
                        return;
                    }
                    continue;
                };
                answers.push((id.clone(), QuestionAnswer::Text(value)));
            }
            for (id, value) in &multis_for_submit {
                let values = value.get_untracked();
                if required_for_submit
                    .iter()
                    .any(|(required_id, _)| required_id == id)
                    && values.is_empty()
                {
                    error.set(Some(copy::text(
                        "Choose at least one option for the required fields.",
                        "请为必填项至少选择一个选项。",
                        "請為必填項目至少選擇一個選項。",
                    )));
                    return;
                }
                if !values.is_empty() {
                    answers.push((id.clone(), QuestionAnswer::Texts(values)));
                }
            }
            for (id, value) in &booleans_for_submit {
                let Some(value) = value.get_untracked() else {
                    if required_for_submit
                        .iter()
                        .any(|(required_id, _)| required_id == id)
                    {
                        error.set(Some(copy::text(
                            "Answer the required fields.",
                            "请回答必填项。",
                            "請回答必填項目。",
                        )));
                        return;
                    }
                    continue;
                };
                answers.push((id.clone(), QuestionAnswer::Boolean(value)));
            }
            error.set(None);
            on_question(&submit_request, QuestionResponse::Submit(answers));
        }
    };
    let decline = {
        let on_question = on_question.clone();
        let request_id = request_id.clone();
        move || on_question(&request_id, QuestionResponse::Decline)
    };

    view()
        .w_full()
        .flex_shrink_0()
        .pl(move || px(center_safe_left_now() + theme::SPACING_MD))
        .pr(move || px(center_safe_right_now() + theme::SPACING_MD))
        .pb(px(theme::SPACING_XS))
        .child(
            waiting_card(request.title)
                .max_w(px(layout::PROSE_MAX_WIDTH))
                .self_center()
                .children((!request.message.trim().is_empty()).then(|| {
                    markdown::static_block(
                        request.message,
                        theme::font_caption(),
                        theme::text_secondary,
                    )
                }))
                // A question can carry more fields than a phone's card can
                // show at once; the fields scroll while the title and the
                // submit stay put.
                .child(
                    scroll().max_h(px(280.0)).child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(theme::SPACING_MD))
                            .children(elements),
                    ),
                )
                .child(when(
                    move || error.get().is_some(),
                    move || {
                        text(move || error.get().unwrap_or_default())
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::accent_red)
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .w_full()
                        .gap(px(theme::SPACING_SM))
                        .pt(px(theme::SPACING_XS))
                        .child(
                            action::tonal(copy::text("Decline", "拒绝", "拒絕"), decline)
                                .flex_1()
                                .min_w(px(0.0))
                                .disabled(move || resolving.get()),
                        )
                        .child(
                            action::solid(copy::text("Submit", "提交", "提交"), submit)
                                .flex_1()
                                .min_w(px(0.0))
                                .disabled(move || resolving.get()),
                        ),
                ),
        )
}

/// One selectable row of a choice field.
fn choice_button(label: String, value: String, selected: Signal<Option<String>>) -> ButtonElement {
    let pressed = value.clone();
    let chosen = computed(move || selected.with(|selected| selected.as_deref() == Some(&value)));
    option_row(
        label,
        move || chosen.get(),
        move || selected.set(Some(pressed.clone())),
    )
    .w_full()
}

/// One toggle row of a multi-select field.
fn multi_button(label: String, value: String, chosen: Signal<Vec<String>>) -> ButtonElement {
    let pressed = value.clone();
    let ticked = computed(move || chosen.with(|chosen| chosen.contains(&value)));
    option_row(
        label,
        move || ticked.get(),
        move || {
            chosen.update(|chosen| {
                if let Some(index) = chosen.iter().position(|item| item == &pressed) {
                    chosen.remove(index);
                } else {
                    chosen.push(pressed.clone());
                }
            });
        },
    )
    .w_full()
}

/// One side of a yes/no field.
fn boolean_button(label: String, value: bool, selected: Signal<Option<bool>>) -> ButtonElement {
    option_row(
        label,
        move || selected.with(|selected| *selected == Some(value)),
        move || selected.set(Some(value)),
    )
    .flex_1()
    .min_w(px(0.0))
}

/// The card the Agent waits on the reader in: what it needs, said once, and
/// the answers under it. It stands over the composer rather than in the
/// transcript, because nothing moves until it is answered.
fn waiting_card(title: String) -> View {
    surface::card()
        .px(px(surface::ROW_INSET))
        .py(px(surface::ROW_INSET))
        .gap(px(theme::SPACING_SM))
        .shadow_md()
        .child(
            view()
                .w_full()
                .flex_row()
                .items_start()
                .gap(px(theme::SPACING_SM))
                .child(surface::status_dot(theme::accent_yellow).mt(px(7.0)))
                .child(
                    text(title)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_body()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground),
                ),
        )
}

/// One answer among several: a line on a wash, marked once it is chosen.
fn option_row(
    label: String,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .on_press(on_press)
        .min_h(px(theme::TOUCH_TARGET))
        .px(px(surface::ROW_INSET))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_MD))
        .rounded(px(theme::RADIUS_BUTTON))
        .bg(move || {
            if selected() {
                theme::fill_strong()
            } else {
                theme::fill()
            }
        })
        .active(|style| style.opacity(0.7))
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(theme::font_detail()))
                .text_color(theme::foreground),
        )
        .child(surface::check_mark(move || selected().then_some(true)))
}

/// A line above the prompt card that says how the next message stands, with
/// the one thing to do about it.
fn composer_notice(
    message: &'static str,
    action_label: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .w_full()
        .min_h(px(theme::ROUND_CONTROL))
        .pl(px(surface::ROW_INSET))
        .pr(px(theme::SPACING_XS))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_BUTTON))
        .bg(theme::fill)
        .child(
            text(message)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(theme::font_caption()))
                .text_color(theme::text_secondary),
        )
        .child(action::link(action_label, on_press))
}

fn composer_loading_notice(message: &'static str) -> impl IntoElement {
    view()
        .test_id("composer-loading-notice")
        .w_full()
        .min_h(px(theme::ROUND_CONTROL))
        .px(px(surface::ROW_INSET))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_BUTTON))
        .bg(theme::fill)
        .child(crate::ui::activity::spinner(14.0, theme::text_muted))
        .child(
            text(message)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(theme::font_caption()))
                .text_color(theme::text_secondary),
        )
}

fn is_wide_glyph(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x3FFFF
    )
}

/// Estimates whether a predicted prompt would truncate on a single line in the
/// suggestion bar (or contains an explicit line break).
fn predicted_input_is_long(text: &str, available_width: f32, font_size: f32) -> bool {
    if text.contains('\n') {
        return true;
    }
    let narrow = font_size * 0.54;
    let wide = font_size;
    let estimated: f32 = text
        .chars()
        .map(|ch| if is_wide_glyph(ch) { wide } else { narrow })
        .sum();
    estimated > available_width
}

/// A compact suggestion bar above the empty composer for the Agent's predicted
/// next prompt. Short suggestions fill the draft on one tap; long suggestions
/// expand on tap so the full prompt can be read and accepted via a checkmark
/// button.
fn composer_predicted_input(
    prediction: Signal<Option<PredictedInputView>>,
    on_accept: impl Fn(SharedString) + 'static,
    on_dismiss: impl Fn(SharedString) + 'static,
) -> impl IntoElement {
    let on_accept: Rc<dyn Fn(SharedString)> = Rc::new(on_accept);
    let on_dismiss: Rc<dyn Fn(SharedString)> = Rc::new(on_dismiss);
    let expanded_item = signal(None::<SharedString>);
    let is_long = computed(move || {
        let pane_width = pager::current().map_or_else(|| window().width.0, Pager::center_width);
        let available =
            (layout::content_width_for(pane_width, layout::PROSE_MAX_WIDTH) - 104.0).max(160.0);
        let font_size = theme::font_caption();
        prediction.with(|current| {
            current
                .as_ref()
                .is_some_and(|item| predicted_input_is_long(&item.text, available, font_size))
        })
    });
    let is_expanded = computed(move || {
        is_long.get()
            && prediction.with(|current| {
                current.as_ref().is_some_and(|item| {
                    expanded_item.with(|expanded| expanded.as_ref() == Some(&item.item_id))
                })
            })
    });

    view()
        .test_id("composer-predicted-input")
        .w_full()
        .rounded(px(theme::RADIUS_BUTTON))
        .bg(theme::fill)
        .child(when(move || !is_expanded.get(), {
            let on_accept = on_accept.clone();
            let on_dismiss = on_dismiss.clone();
            move || {
                let on_accept = on_accept.clone();
                let on_dismiss = on_dismiss.clone();
                view()
                    .w_full()
                    .min_h(px(theme::ROUND_CONTROL))
                    .pl(px(surface::ROW_INSET))
                    .pr(px(theme::SPACING_XS))
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACING_XS))
                    .child(when(move || !is_long.get(), {
                        let on_accept = on_accept.clone();
                        move || {
                            let on_accept = on_accept.clone();
                            button()
                                .test_id("composer-predicted-input-accept")
                                .accessibility_label(copy::text(
                                    "Use suggested prompt",
                                    "填入建议提示词",
                                    "填入建議提示詞",
                                ))
                                .on_press(move || {
                                    if let Some(current) = prediction.get_untracked() {
                                        on_accept(current.text);
                                    }
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .py(px(theme::SPACING_XS))
                                .flex_row()
                                .items_center()
                                .active(|style| style.opacity(0.6))
                                .child(
                                    text(move || {
                                        prediction.with(|current| {
                                            current
                                                .as_ref()
                                                .map(|item| item.text.clone())
                                                .unwrap_or_default()
                                        })
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_secondary),
                                )
                        }
                    }))
                    .child(when(
                        move || is_long.get(),
                        move || {
                            button()
                                .test_id("composer-predicted-input-toggle")
                                .accessibility_label(copy::text(
                                    "Expand suggested prompt",
                                    "展开查看建议提示词",
                                    "展開檢視建議提示詞",
                                ))
                                .on_press(move || {
                                    if let Some(current) = prediction.get_untracked() {
                                        expanded_item.set(Some(current.item_id));
                                    }
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .py(px(theme::SPACING_XS))
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_XS))
                                .active(|style| style.opacity(0.6))
                                .child(
                                    text(move || {
                                        prediction.with(|current| {
                                            current
                                                .as_ref()
                                                .map(|item| item.text.clone())
                                                .unwrap_or_default()
                                        })
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_secondary),
                                )
                                .child(
                                    svg(icon!("chevron-down"))
                                        .size(px(13.0))
                                        .flex_shrink_0()
                                        .text_color(theme::text_muted),
                                )
                        },
                    ))
                    .child(
                        button()
                            .test_id("composer-predicted-input-dismiss")
                            .accessibility_label(copy::text(
                                "Dismiss suggestion",
                                "忽略建议",
                                "忽略建議",
                            ))
                            .on_press(move || {
                                expanded_item.set(None);
                                if let Some(current) = prediction.get_untracked() {
                                    on_dismiss(current.item_id);
                                }
                            })
                            .size(px(theme::ROUND_CONTROL - 6.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .active(|style| style.opacity(0.6))
                            .child(svg(icon!("x")).size(px(14.0)).text_color(theme::text_muted)),
                    )
            }
        }))
        .child(when(move || is_expanded.get(), {
            let on_accept = on_accept.clone();
            let on_dismiss = on_dismiss.clone();
            move || {
                let on_accept = on_accept.clone();
                let on_dismiss = on_dismiss.clone();
                view()
                    .w_full()
                    .flex_col()
                    .px(px(surface::ROW_INSET))
                    .pt(px(theme::SPACING_SM))
                    .pb(px(theme::SPACING_XS))
                    .gap(px(theme::SPACING_XS))
                    .child(
                        scroll().w_full().max_h(px(160.0)).child(
                            button()
                                .test_id("composer-predicted-input-expanded-body")
                                .accessibility_label(copy::text(
                                    "Collapse suggested prompt",
                                    "收起建议提示词",
                                    "收合建議提示詞",
                                ))
                                .on_press(move || expanded_item.set(None))
                                .w_full()
                                .items_start()
                                .justify_start()
                                .active(|style| style.opacity(0.75))
                                .child(
                                    text(move || {
                                        prediction.with(|current| {
                                            current
                                                .as_ref()
                                                .map(|item| item.text.clone())
                                                .unwrap_or_default()
                                        })
                                    })
                                    .w_full()
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::foreground),
                                ),
                        ),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(theme::SPACING_XS))
                            .child(
                                button()
                                    .test_id("composer-predicted-input-toggle")
                                    .accessibility_label(copy::text(
                                        "Collapse suggested prompt",
                                        "收起建议提示词",
                                        "收合建議提示詞",
                                    ))
                                    .on_press(move || expanded_item.set(None))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .min_h(px(theme::ROUND_CONTROL - 6.0))
                                    .flex_row()
                                    .items_center()
                                    .justify_start()
                                    .rounded_full()
                                    .active(|style| style.opacity(0.6))
                                    .child(
                                        view()
                                            .size(px(theme::ROUND_CONTROL - 8.0))
                                            .flex_shrink_0()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                svg(icon!("chevron-up"))
                                                    .size(px(14.0))
                                                    .text_color(theme::text_muted),
                                            ),
                                    ),
                            )
                            .child(
                                button()
                                    .test_id("composer-predicted-input-dismiss")
                                    .accessibility_label(copy::text(
                                        "Dismiss suggestion",
                                        "忽略建议",
                                        "忽略建議",
                                    ))
                                    .on_press(move || {
                                        expanded_item.set(None);
                                        if let Some(current) = prediction.get_untracked() {
                                            on_dismiss(current.item_id);
                                        }
                                    })
                                    .size(px(theme::ROUND_CONTROL - 6.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .active(|style| style.opacity(0.6))
                                    .child(
                                        svg(icon!("x"))
                                            .size(px(14.0))
                                            .text_color(theme::text_muted),
                                    ),
                            )
                            .child(
                                button()
                                    .test_id("composer-predicted-input-accept")
                                    .accessibility_label(copy::text(
                                        "Use suggested prompt",
                                        "填入建议提示词",
                                        "填入建議提示詞",
                                    ))
                                    .on_press(move || {
                                        expanded_item.set(None);
                                        if let Some(current) = prediction.get_untracked() {
                                            on_accept(current.text);
                                        }
                                    })
                                    .size(px(theme::ROUND_CONTROL - 8.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(theme::action_primary)
                                    .items_center()
                                    .justify_center()
                                    .active(|style| style.opacity(0.75))
                                    .child(
                                        svg(icon!("check"))
                                            .size(px(15.0))
                                            .text_color(theme::action_primary_label),
                                    ),
                            ),
                    )
            }
        }))
}

/// What can be added to the message being written: something attached to it,
/// or an hour to hold it until.
fn composer_add_sheet(
    open: Signal<bool>,
    photo: Action,
    camera: Action,
    file: Action,
    show_schedule: Memo<bool>,
    can_schedule: impl Fn() -> bool + 'static,
    on_schedule: Action,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header};
    let can_schedule: Rc<dyn Fn() -> bool> = Rc::new(can_schedule);
    let attach =
        move |icon: ImageSrc, label: &'static str, detail: &'static str, action: Action| {
            surface::row_captioned(icon, label, detail, move || {
                open.set(false);
                action();
            })
            .accessibility_label(label)
        };
    bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .w_full()
            .child(sheet_header(
                copy::text("Add to message", "添加到消息", "加入訊息"),
                move || open.set(false),
            ))
            .child(
                sheet_body()
                    .child(
                        sheet_card()
                            .child(attach(
                                icon!("image"),
                                copy::text("Photo", "图片", "圖片"),
                                copy::text(
                                    "Scaled down before it is sent",
                                    "发送前会先缩放",
                                    "傳送前會先縮放",
                                ),
                                photo,
                            ))
                            .child(surface::row_divider())
                            .child(attach(
                                icon!("file-video-camera"),
                                copy::text("Camera", "拍照", "拍照"),
                                copy::text(
                                    "Take a photograph now",
                                    "现在拍一张照片",
                                    "現在拍一張照片",
                                ),
                                camera,
                            ))
                            .child(surface::row_divider())
                            .child(attach(
                                icon!("file-plus"),
                                copy::text("File", "文件", "檔案"),
                                copy::text(
                                    "Sent as it is, up to 8 MB",
                                    "原样发送，最大 8 MB",
                                    "原樣傳送，最大 8 MB",
                                ),
                                file,
                            )),
                    )
                    .child(when(
                        move || show_schedule.get(),
                        move || {
                            let can_schedule = can_schedule.clone();
                            let on_schedule = on_schedule.clone();
                            sheet_card().child(
                                surface::row_captioned(
                                    icon!("clock"),
                                    copy::text("Send later", "稍后发送", "稍後傳送"),
                                    copy::text(
                                        "Hold what is written until a later hour",
                                        "把已写好的消息留到稍后再发",
                                        "把已寫好的訊息留到稍後再傳",
                                    ),
                                    move || {
                                        open.set(false);
                                        on_schedule();
                                    },
                                )
                                .accessibility_label(copy::text(
                                    "Schedule message",
                                    "定时发送",
                                    "定時傳送",
                                ))
                                .disabled(move || !can_schedule())
                                .child(surface::chevron()),
                            )
                        },
                    )),
            ),
    )
}

/// The composer, kept above the software keyboard.
fn composer(
    host: SessionHost,
    composer_input: ElementRef,
    runtime_panel: Signal<RuntimePanel>,
    scroll_to_end_rev: Signal<u64>,
    pager: Pager,
    tab: Signal<WorkbenchTab>,
    smart_card_sheet_model: Signal<Option<crate::ui::smart_card::SmartCardModel>>,
) -> impl IntoElement {
    let draft = host.draft;
    let bot_banner = host.bot.chat.banner;
    let bot_chat_active = computed(move || bot_banner.with(Option::is_some));
    let show_schedule = computed(move || !bot_chat_active.get());
    let known_entities = known_inline_entities(&host);
    let on_activate_inline_token =
        inline_token_activator(&host, pager, tab, smart_card_sheet_model);
    let on_open_attachment = host.on_open_attachment.clone();
    let draft_tokens = computed(move || {
        if bot_chat_active.get() {
            return Vec::new();
        }
        let text = draft.get();
        let entities = known_entities.get();
        crate::ui::inline_token::scan_inline_tokens(&text, &entities, true, false)
            .into_iter()
            .enumerate()
            .collect::<Vec<_>>()
    });
    let sending = host.sending;
    let timeline = host.timeline;
    let connection = host.connection;
    let timeline_syncing = host.timeline_syncing;
    let send = host.on_send.clone();
    let commands = host.commands;
    let commands_status = host.commands_status;
    let mentions = host.mentions;
    let mentions_status = host.mentions_status;
    let skills = host.skills;
    let skills_status = host.skills_status;
    let on_query = host.on_command_query.clone();
    let on_mention = host.on_mention_query.clone();
    let on_skill = host.on_skill_query.clone();
    let on_interrupt = host.on_interrupt.clone();
    let sessions = host.sessions;
    let active = host.active;
    let attachments = host.attachments;
    let on_remove_attachment = host.on_remove_attachment.clone();
    let runtime_summary = host.runtime_summary;
    let runtime_busy = host.runtime_busy;
    let token_usage = host.token_usage;
    let show_token_usage = host.show_token_usage;
    let show_plan_goal = host.show_plan_goal;
    let plan = host.plan;
    let goal = host.goal;
    let background_tasks = host.background_tasks;
    let predicted_input = host.predicted_input;
    let queued = host.queued;
    let queue_paused = host.queue_paused;
    let queue_manual = host.queue_manual;
    let on_toggle_queue_manual = host.on_toggle_queue_manual.clone();
    let on_send_queued = host.on_send_queued.clone();
    let on_remove_queued = host.on_remove_queued.clone();
    let on_move_queued = host.on_move_queued.clone();
    let on_edit_queued = host.on_edit_queued.clone();
    let on_schedule_queued = host.on_schedule_queued.clone();
    let editing_queued = signal(None::<QueuedMessageView>);
    let editing_queued_text = signal(String::new());
    let editing_queued_in_composer = signal(None::<QueuedMessageView>);
    let scheduling_queued = signal(None::<QueuedMessageView>);
    let scheduling_custom_minutes = signal(String::new());
    let queue_expanded = signal(true);
    effect(move || {
        let current_ids = queued.with(|list| list.iter().map(|item| item.id).collect::<Vec<_>>());
        if current_ids.is_empty() {
            queue_expanded.set(true);
        }
        if let Some(target) = editing_queued.get_untracked()
            && !current_ids.contains(&target.id)
        {
            editing_queued.set(None);
        }
        if let Some(target) = editing_queued_in_composer.get_untracked()
            && !current_ids.contains(&target.id)
        {
            editing_queued_in_composer.set(None);
        }
        if let Some(target) = scheduling_queued.get_untracked()
            && !current_ids.contains(&target.id)
        {
            scheduling_queued.set(None);
        }
    });
    let schedule_open = host.schedule_open;
    let scheduled = host.scheduled;
    let on_open_schedule = host.on_open_schedule.clone();
    let on_close_schedule = host.on_close_schedule.clone();
    let on_schedule = host.on_schedule.clone();
    let on_cancel_schedule = host.on_cancel_schedule.clone();
    let on_clear_queue = host.on_clear_queue.clone();
    let on_toggle_queue_paused = host.on_toggle_queue_paused.clone();
    let editing = host.editing;
    let on_cancel_edit = host.on_cancel_edit.clone();
    let on_replace_message = host.on_replace_message.clone();
    let on_goal_control = host.on_goal_control.clone();
    let needs_continue = host.needs_continue;
    let on_continue_turn = host.on_continue_turn.clone();
    let voice = host.voice.clone();
    let voice_holding = signal(false);
    let voice_zone = signal(VoiceGestureZone::FillDraft);
    let plan_open = signal(false);
    let background_tasks_open = signal(false);
    let dismissed_predicted = signal::<Option<SharedString>>(None);
    let on_open_runtime: Rc<dyn Fn(RuntimePanel)> = {
        let open = host.on_open_runtime.clone();
        Rc::new(move |panel| {
            dismiss_keyboard();
            runtime_panel.set(panel);
            open();
        })
    };
    let running = computed(move || {
        let Some(active) = active.get() else {
            return false;
        };
        sessions.with(|sessions| {
            sessions
                .iter()
                .find(|session| session.id == active)
                .is_some_and(|session| session.state == SessionState::Running)
        })
    });
    let composer_busy = move || sending.get() && !running.get();
    let composer_busy_untracked = move || sending.get_untracked() && !running.get_untracked();
    let bot_chat_banner_for_composer = host.bot.chat.banner;
    let bot_topic_archived = computed(move || {
        bot_chat_banner_for_composer
            .with(|b| b.as_ref().is_some_and(|v| v.active_topic_is_archived))
    });
    let submit: Rc<dyn Fn()> = {
        let send = send.clone();
        let on_edit_queued = on_edit_queued.clone();
        Rc::new(move || {
            if composer_busy_untracked() || bot_topic_archived.get_untracked() {
                return;
            }
            let text = draft.get_untracked();
            let text = text.trim();
            if let Some(target) = editing_queued_in_composer.get_untracked() {
                if text.is_empty() && target.attachment_count == 0 {
                    return;
                }
                on_edit_queued(target.id, text.to_owned());
                editing_queued_in_composer.set(None);
                draft.set(String::new());
                return;
            }
            // A picture or a file on its own is a prompt, the same way it is
            // on the GPUI client; the send action is enabled for it.
            if text.is_empty() && attachments.with(|items| items.is_empty()) {
                return;
            }
            // Keep the software keyboard up so follow-up prompts, Bot chats,
            // and queued instructions can be typed continuously without
            // collapsing and bouncing the viewport; scrolling the interactive
            // transcript dismisses the keyboard naturally whenever desired.
            if editing.get_untracked() {
                dismiss_keyboard();
                on_replace_message(text);
            } else {
                send(text);
            }
            scroll_to_end_rev.update(|rev| *rev = rev.wrapping_add(1));
        })
    };
    {
        let submit_hotkey = submit.clone();
        let creating_sig = host.new_session_open;
        let forge_sig = host.forge.open;
        let management_sig = host.management.open;
        let usage_sig = host.usage.open;
        let workflow_sig = host.workflow.open;
        let bot_room_sig = host.bot.room.active_room;
        let session_term_sig = host.session_terminal.visible;
        on_key_with(
            "mod+enter",
            KeyOptions {
                when: When::Always,
                over_focused: OverFocused::Always,
                ..Default::default()
            },
            move |_| {
                if pager.home_visible()
                    && !creating_sig.get_untracked()
                    && !forge_sig.get_untracked()
                    && !management_sig.get_untracked()
                    && !usage_sig.get_untracked()
                    && !workflow_sig.get_untracked()
                    && bot_room_sig.with_untracked(Option::is_none)
                    && !session_term_sig.get_untracked()
                {
                    submit_hotkey();
                }
            },
        );
    }
    let add_open = signal(false);
    effect(move || {
        active.get();
        plan_open.set(false);
        background_tasks_open.set(false);
        queue_expanded.set(true);
        add_open.set(false);
        editing_queued_in_composer.set(None);
    });
    effect(move || {
        if background_tasks.with(Vec::is_empty) {
            background_tasks_open.set(false);
        }
    });
    effect(move || {
        if editing.get() {
            editing_queued_in_composer.set(None);
        }
    });
    let has_content = computed(move || {
        !draft.with(|draft| draft.trim().is_empty())
            || !attachments.with(Vec::is_empty)
            || editing_queued_in_composer.with(|target| {
                target
                    .as_ref()
                    .is_some_and(|item| item.attachment_count > 0)
            })
    });
    let can_send = move || {
        !composer_busy()
            && !bot_topic_archived.get()
            && active.with(Option::is_some)
            && has_content.get()
    };
    let voice_for_overlay = voice.clone();
    let voice_for_button = voice.clone();
    let has_visible_cached_rows = computed(move || {
        let is_bot = bot_chat_active.get();
        timeline.with(|entries| {
            if is_bot {
                has_visible_bot_timeline(entries)
            } else {
                !visible_timeline(entries).is_empty()
            }
        })
    });
    let show_syncing_notice = computed(move || {
        active.with(Option::is_some)
            && timeline_syncing.get()
            && connection.get() != ConnectionState::Offline
            && !sending.get()
            && has_visible_cached_rows.get()
    });
    // The notices, the cards and the prompt card stand in one column. The
    // sheets the card raises are kept out of it: they take no room, and a gap
    // beside one would still be a gap.
    let column = layout::centered_column(layout::PROSE_MAX_WIDTH)
        .gap(px(theme::SPACING_SM))
        .child(when(
            {
                let v = voice_for_overlay.clone();
                move || {
                    voice_holding.get()
                        || v.as_ref()
                            .is_some_and(|host| host.listening.get() || host.transcribing.get())
                }
            },
            move || {
                let v = voice_for_overlay.clone();
                voice_listening_overlay(v, voice_holding, voice_zone)
            },
        ))
        .child(when(move || show_syncing_notice.get(), move || {
            composer_loading_notice(copy::text(
                "Loading conversation data…",
                "正在加载会话数据…",
                "正在載入工作階段資料…",
            ))
        }))
        .child(when(
            move || !bot_chat_active.get() && !show_syncing_notice.get() && needs_continue.get(),
            {
            let on_continue_turn = on_continue_turn.clone();
            move || {
                let on_continue_turn = on_continue_turn.clone();
                composer_notice(
                    copy::text(
                        "The last turn was paused.",
                        "上一回合已暂停。",
                        "上一回合已暫停。",
                    ),
                    copy::text("Continue", "继续", "繼續"),
                    move || on_continue_turn(),
                )
            }
        }))
        .child(when(move || !bot_chat_active.get() && editing.get(), {
            let on_cancel_edit = on_cancel_edit.clone();
            move || {
                let on_cancel_edit = on_cancel_edit.clone();
                composer_notice(
                    copy::text(
                        "Replacing the last message",
                        "正在替换上一条消息",
                        "正在取代上一則訊息",
                    ),
                    copy::text("Cancel", "取消", "取消"),
                    move || on_cancel_edit(),
                )
            }
        }))
        .child(when(
            move || !editing.get() && editing_queued_in_composer.with(Option::is_some),
            move || {
                composer_notice(
                    copy::text(
                        "Editing queued message",
                        "正在编辑队列消息",
                        "正在編輯佇列訊息",
                    ),
                    copy::text("Cancel", "取消", "取消"),
                    move || {
                        editing_queued_in_composer.set(None);
                        draft.set(String::new());
                    },
                )
            },
        ))
        .child(when(move || !bot_chat_active.get() && scheduled.get(), {
            let on_cancel_schedule = on_cancel_schedule.clone();
            move || {
                let on_cancel_schedule = on_cancel_schedule.clone();
                composer_notice(
                    copy::text("Message scheduled", "消息已定时", "訊息已定時"),
                    copy::text("Cancel", "取消", "取消"),
                    move || on_cancel_schedule(),
                )
            }
        }))
        .child(when(move || !queued.with(|queued| queued.is_empty()), {
            let on_open_edit: Rc<dyn Fn(QueuedMessageView)> = Rc::new(move |message| {
                if editing_queued_in_composer.with_untracked(|current| {
                    current.as_ref().is_some_and(|item| item.id == message.id)
                }) {
                    if draft.with_untracked(|text| text.trim().is_empty()) {
                        draft.set(message.text.clone());
                    }
                    composer_input.focus();
                    return;
                }
                let composer_empty = draft.with_untracked(|text| text.trim().is_empty())
                    && attachments.with_untracked(Vec::is_empty)
                    && !editing.get_untracked()
                    && editing_queued_in_composer.with_untracked(Option::is_none);
                if composer_empty {
                    draft.set(message.text.clone());
                    editing_queued_in_composer.set(Some(message));
                    composer_input.focus();
                } else {
                    editing_queued_text.set(message.text.clone());
                    editing_queued.set(Some(message));
                }
            });
            let on_open_schedule: Rc<dyn Fn(QueuedMessageView)> = Rc::new(move |message| {
                scheduling_custom_minutes.set(String::new());
                scheduling_queued.set(Some(message));
            });
            move || {
                queue_card(
                    queued,
                    queue_expanded,
                    queue_paused,
                    queue_manual,
                    on_toggle_queue_manual.clone(),
                    on_send_queued.clone(),
                    on_remove_queued.clone(),
                    on_move_queued.clone(),
                    on_open_edit.clone(),
                    on_open_schedule.clone(),
                    on_clear_queue.clone(),
                    on_toggle_queue_paused.clone(),
                )
            }
        }))
        .child(when(
            move || !bot_chat_active.get() && show_plan_goal.get() && goal.get().is_some(),
            {
                let on_goal_control = on_goal_control.clone();
                move || goal_bar(goal, on_goal_control.clone())
            },
        ))
        .child(when(
            move || !bot_chat_active.get() && show_plan_goal.get() && plan.get().is_some(),
            move || plan_bar(plan, plan_open),
        ))
        .child(when(
            move || !bot_chat_active.get() && !background_tasks.with(Vec::is_empty),
            move || background_tasks_bar(background_tasks, background_tasks_open),
        ))
        .child(when(
            move || {
                !running.get()
                    && !sending.get()
                    && !editing.get()
                    && editing_queued_in_composer.with(Option::is_none)
                    && !needs_continue.get()
                    && !timeline_syncing.get()
                    && draft.with(String::is_empty)
                    && attachments.with(Vec::is_empty)
                    && predicted_input.with(|current| {
                        current.as_ref().is_some_and(|item| {
                            dismissed_predicted
                                .with(|dismissed| dismissed.as_ref() != Some(&item.item_id))
                        })
                    })
            },
            move || {
                composer_predicted_input(
                    predicted_input,
                    move |text| {
                        draft.set(text.to_string());
                        composer_input.focus();
                    },
                    move |item_id| {
                        dismissed_predicted.set(Some(item_id));
                    },
                )
            },
        ))
        .child(
            compose::card()
                .child(when(
                    move || !attachments.with(Vec::is_empty) || !draft_tokens.with(Vec::is_empty),
                    {
                        let on_remove_attachment = on_remove_attachment.clone();
                        let on_open_attachment = on_open_attachment.clone();
                        let on_activate_inline_token = on_activate_inline_token.clone();
                        move || {
                            let on_remove = on_remove_attachment.clone();
                            let on_open = on_open_attachment.clone();
                            let on_activate = on_activate_inline_token.clone();
                            compose::chips()
                                .child(each(
                                    move || attachments.get(),
                                    |item| item.id.clone(),
                                    move |item, _| {
                                        let on_remove = on_remove.clone();
                                        let on_open = on_open.clone();
                                        let (kind, file_icon_kind) =
                                            item.with_untracked(|entry| {
                                                let kind = crate::ui::inline_token::classify_attachment_item(
                                                    &entry.mime_type,
                                                    &entry.label,
                                                    &entry.uri,
                                                );
                                                let file_icon_kind = (kind
                                                    == crate::ui::inline_token::InlineTokenKind::File)
                                                    .then(|| {
                                                        crate::ui::inline_token::resolve_file_icon_kind(
                                                            Some(&entry.uri),
                                                            Some(&entry.label),
                                                        )
                                                    })
                                                    .flatten();
                                                (kind, file_icon_kind)
                                            });
                                        let on_press: Rc<dyn Fn()> = Rc::new(move || {
                                            let entry = item.get_untracked();
                                            on_open(&entry);
                                        });
                                        compose::typed_chip(
                                            kind,
                                            None,
                                            None,
                                            file_icon_kind,
                                            move || {
                                                SharedString::from(
                                                    item.with(|item| item.label.clone()),
                                                )
                                            },
                                            Some(on_press),
                                            move || {
                                                on_remove(
                                                    &item.with_untracked(|item| item.id.clone()),
                                                )
                                            },
                                        )
                                    },
                                ))
                                .child(each(
                                    move || draft_tokens.get(),
                                    |(idx, span)| {
                                        format!(
                                            "{}:{}:{}:{}",
                                            idx, span.range.start, span.range.end, span.token.raw
                                        )
                                    },
                                    move |entry, _| {
                                        let on_activate = on_activate.clone();
                                        let (kind, agent_identity, bot_avatar_svg, file_icon_kind) =
                                            entry.with_untracked(|(_, s)| {
                                                let avatar_svg = known_entities.with_untracked(
                                                    |entities| {
                                                        crate::ui::inline_token::resolve_bot_avatar_svg(
                                                            &s.token,
                                                            entities,
                                                        )
                                                        .map(str::to_string)
                                                    },
                                                );
                                                let file_icon_kind = (s.token.kind
                                                    == crate::ui::inline_token::InlineTokenKind::File)
                                                    .then(|| {
                                                        crate::ui::inline_token::resolve_file_icon_kind(
                                                            Some(&s.token.target),
                                                            Some(&s.token.label),
                                                        )
                                                    })
                                                    .flatten();
                                                (
                                                    s.token.kind,
                                                    s.token.agent_identity.clone(),
                                                    avatar_svg,
                                                    file_icon_kind,
                                                )
                                            });
                                        let on_press: Rc<dyn Fn()> = Rc::new(move || {
                                            let token =
                                                entry.with_untracked(|(_, s)| s.token.clone());
                                            on_activate(token);
                                        });
                                        compose::typed_chip(
                                            kind,
                                            agent_identity,
                                            bot_avatar_svg,
                                            file_icon_kind,
                                            move || {
                                                SharedString::from(
                                                    entry.with(|(_, s)| s.token.label.clone()),
                                                )
                                            },
                                            Some(on_press),
                                            move || {
                                                let (range, raw) =
                                                    entry.with_untracked(|(_, s)| {
                                                        (s.range.clone(), s.token.raw.clone())
                                                    });
                                                draft.update(|text| {
                                                    let remove_range = if range.end <= text.len()
                                                        && text.is_char_boundary(range.start)
                                                        && text.is_char_boundary(range.end)
                                                        && text[range.clone()] == raw
                                                    {
                                                        Some(range)
                                                    } else {
                                                        text.find(&raw).map(|s| s..s + raw.len())
                                                    };
                                                    if let Some(mut span) = remove_range {
                                                        if span.end < text.len()
                                                            && text.as_bytes()[span.end] == b' '
                                                        {
                                                            span.end += 1;
                                                        } else if span.start > 0
                                                            && text.as_bytes()[span.start - 1]
                                                                == b' '
                                                        {
                                                            span.start -= 1;
                                                        }
                                                        text.replace_range(span, "");
                                                    }
                                                });
                                            },
                                        )
                                    },
                                ))
                        }
                    },
                ))
                .child(
                    compose::field(
                        draft,
                        move || {
                            if bot_chat_active.get() {
                                bot_banner.with(crate::screens::bot_chat::bot_composer_placeholder)
                            } else {
                                compose::placeholder().to_owned()
                            }
                        },
                        move |text: &str| {
                            if bot_chat_active.get_untracked() {
                                return;
                            }
                            trigger_composer_palettes(
                                text,
                                commands,
                                commands_status,
                                mentions,
                                mentions_status,
                                skills,
                                skills_status,
                                &on_query,
                                &on_mention,
                                &on_skill,
                            );
                        },
                    )
                    .element_ref(&composer_input),
                )
                .child(
                    compose::controls()
                        .child(
                            compose::add_button(
                                copy::text("Add to message", "添加到消息", "加入訊息"),
                                move || {
                                    dismiss_keyboard();
                                    add_open.set(true);
                                },
                            )
                            .disabled(move || composer_busy() || active.with(Option::is_none)),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .overflow_hidden()
                                .child(runtime_trigger(
                                    runtime_summary,
                                    move || sending.get() || runtime_busy.get(),
                                    move || on_open_runtime(RuntimePanel::Model),
                                )),
                        )
                        .child(when(
                            move || !bot_chat_active.get() && show_token_usage.get(),
                            move || token_chip(token_usage),
                        ))
                        .child(when(
                            {
                                let v = voice_for_button.clone();
                                move || {
                                    v.as_ref().is_some_and(|host| host.available.get())
                                        && !composer_busy()
                                        && active.with(Option::is_some)
                                }
                            },
                            move || {
                                let v = voice_for_button.clone();
                                voice_hold_button(v, voice_holding, voice_zone)
                            },
                        ))
                        .child(dynamic(move || {
                            if running.get()
                                && !has_content.get()
                                && editing_queued_in_composer.with(Option::is_none)
                            {
                                let stop = on_interrupt.clone();
                                compose::send_button(
                                    icon!("stop"),
                                    copy::text("Stop", "停止", "停止"),
                                    || true,
                                    move || stop(),
                                )
                            } else {
                                let submit = submit.clone();
                                compose::send_button(
                                    icon!("send"),
                                    if editing.get() {
                                        copy::text("Replace message", "替换消息", "取代訊息")
                                    } else if editing_queued_in_composer.with(Option::is_some) {
                                        copy::text(
                                            "Save queued message",
                                            "保存队列消息",
                                            "儲存佇列訊息",
                                        )
                                    } else if running.get() {
                                        copy::text(
                                            "Queue for the turn",
                                            "排入队列，回合结束后发送",
                                            "排入佇列，回合結束後傳送",
                                        )
                                    } else {
                                        copy::text("Send", "发送", "傳送")
                                    },
                                    can_send,
                                    move || submit(),
                                )
                            }
                        })),
                ),
        );
    view()
        .w_full()
        .flex_shrink_0()
        .flex_col()
        .pl(move || px(center_safe_left_now() + theme::SPACING_MD))
        .pr(move || px(center_safe_right_now() + theme::SPACING_MD))
        .pt(px(theme::SPACING_XS))
        .pb_keyboard_plus(px(theme::SPACING_SM))
        .child(column)
        .child(composer_add_sheet(
            add_open,
            host.on_attach_image,
            host.on_attach_camera,
            host.on_attach_file,
            show_schedule,
            move || {
                can_send() && !editing.get() && editing_queued_in_composer.with(Option::is_none)
            },
            on_open_schedule,
        ))
        .child(delay_sheet(
            move || schedule_open.get(),
            {
                let close = on_close_schedule.clone();
                move || close()
            },
            move |seconds| on_schedule(seconds),
        ))
        .child(queued_edit_sheet(
            editing_queued,
            editing_queued_text,
            on_edit_queued,
        ))
        .child(queued_schedule_sheet(
            scheduling_queued,
            scheduling_custom_minutes,
            on_schedule_queued,
        ))
        // `pb_keyboard` covers the keyboard while it is up; with it down the
        // composer still has to clear the home indicator.
        .child(when(
            move || keyboard_height().0 == 0.0,
            || view().h(safe_area().bottom),
        ))
}

/// Hold-to-talk microphone control with vertical swipe-up Send / Cancel gesture.
fn voice_hold_button(
    voice: Option<VoiceComposerHost>,
    holding: Signal<bool>,
    zone: Signal<VoiceGestureZone>,
) -> impl IntoElement {
    let Some(voice) = voice else {
        return view().w(px(0.0)).h(px(0.0)).into_element();
    };
    let on_start = voice.on_start.clone();
    let on_stop = voice.on_stop.clone();
    let on_cancel = voice.on_cancel.clone();
    let on_terminate_cancel = voice.on_cancel.clone();
    let listening = voice.listening;
    let transcribing = voice.transcribing;

    view()
        .role(AccessibilityRole::Button)
        .label(copy::text("Hold to talk", "按住说话", "按住說話"))
        .focusable(true)
        .size(px(theme::COMPOSER_OPTION_SIZE))
        .flex_shrink_0()
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(move || {
            if holding.get() || listening.get() {
                match zone.get() {
                    VoiceGestureZone::Cancel => theme::accent_red(),
                    VoiceGestureZone::Send => theme::accent_success(),
                    VoiceGestureZone::FillDraft => theme::action_primary(),
                }
            } else {
                theme::fill()
            }
        })
        .claim_touches(TouchClaim::on_start())
        .keep_touches(true)
        .on_responder_grant(move |_: &ResponderEvent| {
            if transcribing.get_untracked() {
                return;
            }
            dismiss_keyboard();
            holding.set(true);
            zone.set(VoiceGestureZone::FillDraft);
            on_start();
        })
        .on_responder_move(move |event: &ResponderEvent| {
            if !holding.get_untracked() {
                return;
            }
            let up_dy = -event.gesture.delta.y.0;
            zone.set(classify_voice_gesture(up_dy));
        })
        .on_responder_release(move |_: &ResponderEvent| {
            if !holding.get_untracked() {
                return;
            }
            holding.set(false);
            let final_zone = zone.get_untracked();
            zone.set(VoiceGestureZone::FillDraft);
            match final_zone {
                VoiceGestureZone::Cancel => on_cancel(),
                VoiceGestureZone::Send => on_stop(true),
                VoiceGestureZone::FillDraft => on_stop(false),
            }
        })
        .on_responder_terminate(move |_: &ResponderEvent| {
            if holding.get_untracked() {
                holding.set(false);
                zone.set(VoiceGestureZone::FillDraft);
                on_terminate_cancel();
            }
        })
        .child(
            svg(icon!("mic"))
                .size(px(theme::ICON_MD))
                .text_color(move || {
                    if holding.get() || listening.get() {
                        theme::action_primary_label()
                    } else if transcribing.get() {
                        theme::muted_foreground()
                    } else {
                        theme::foreground()
                    }
                }),
        )
        .into_element()
}

/// Floating feedback bar shown above the composer while voice input is active,
/// rendering a live audio waveform, elapsed timer, optional streaming transcript,
/// and compact swipe-up Send / Cancel zone badges.
fn voice_listening_overlay(
    voice: Option<VoiceComposerHost>,
    holding: Signal<bool>,
    zone: Signal<VoiceGestureZone>,
) -> impl IntoElement {
    let Some(voice) = voice else {
        return view().w(px(0.0)).h(px(0.0)).into_element();
    };
    let listening = voice.listening;
    let transcribing = voice.transcribing;
    let partial = voice.partial;
    let recording_ms = voice.recording_ms;
    let level = voice.level;
    let on_stop_send = voice.on_stop.clone();
    let on_stop_fill = voice.on_stop.clone();
    let on_cancel = voice.on_cancel.clone();

    let is_transcribing = move || transcribing.get() && !holding.get() && !listening.get();

    let bar_weights: [f32; 5] = [0.42, 0.78, 1.0, 0.72, 0.45];
    let mut waveform = view().flex_row().items_center().gap(px(2.5)).h(px(18.0));
    for (idx, weight) in bar_weights.into_iter().enumerate() {
        let phase_bias = if idx % 2 == 0 { 0.88 } else { 1.0 };
        waveform = waveform.child(
            view()
                .w(px(2.5))
                .rounded_full()
                .h(move || {
                    let norm = (f32::from(level.get()) / 100.0).clamp(0.0, 1.0);
                    let scaled = (4.5 + norm * 13.5 * weight * phase_bias).clamp(4.5, 18.0);
                    px(scaled)
                })
                .bg(move || theme::action_primary_label().opacity(0.92)),
        );
    }

    let gesture_chip = move |label: &'static str, active_zone: VoiceGestureZone| {
        view()
            .px(px(8.0))
            .py(px(3.0))
            .rounded_full()
            .bg(move || {
                if zone.get() == active_zone {
                    theme::action_primary_label().opacity(0.24)
                } else {
                    theme::action_primary_label().opacity(0.10)
                }
            })
            .child(
                text(label)
                    .text_size(px(theme::font_micro()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        if zone.get() == active_zone {
                            theme::action_primary_label()
                        } else {
                            theme::action_primary_label().opacity(0.72)
                        }
                    }),
            )
    };

    view()
        .w_full()
        .flex_col()
        .gap(px(6.0))
        .rounded(px(16.0))
        .px(px(14.0))
        .py(px(10.0))
        .shadow(theme::floating_pane_shadow())
        .bg(move || {
            if is_transcribing() {
                theme::action_primary()
            } else {
                match zone.get() {
                    VoiceGestureZone::Cancel => theme::accent_red(),
                    VoiceGestureZone::Send => theme::accent_success(),
                    VoiceGestureZone::FillDraft => theme::action_primary(),
                }
            }
        })
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(waveform)
                        .child(
                            text(move || {
                                if is_transcribing() {
                                    copy::text("Transcribing…", "正在转写…", "正在轉寫…")
                                } else {
                                    match zone.get() {
                                        VoiceGestureZone::Cancel => {
                                            copy::text("Release to cancel", "松开取消", "放開取消")
                                        }
                                        VoiceGestureZone::Send => {
                                            copy::text("Release to send", "松开发送", "放開發送")
                                        }
                                        VoiceGestureZone::FillDraft => {
                                            if holding.get() {
                                                copy::text(
                                                    "Release to fill",
                                                    "松开填入",
                                                    "放開填入",
                                                )
                                            } else {
                                                copy::text("Listening", "正在录音", "正在錄音")
                                            }
                                        }
                                    }
                                }
                            })
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::action_primary_label),
                        )
                        .child(when(
                            move || !is_transcribing() && recording_ms.get() > 0,
                            move || {
                                text(move || {
                                    let secs = recording_ms.get() / 1000;
                                    SharedString::from(format!("{}:{:02}", secs / 60, secs % 60))
                                })
                                .text_size(px(theme::font_micro()))
                                .text_color(move || theme::action_primary_label().opacity(0.76))
                            },
                        )),
                )
                .child(when(
                    move || holding.get(),
                    move || {
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(gesture_chip(
                                copy::text("↑ Send", "↑ 发送", "↑ 傳送"),
                                VoiceGestureZone::Send,
                            ))
                            .child(gesture_chip(
                                copy::text("↑↑ Cancel", "↑↑ 取消", "↑↑ 取消"),
                                VoiceGestureZone::Cancel,
                            ))
                    },
                )),
        )
        .child(when(
            move || !partial.get().trim().is_empty(),
            move || {
                text(move || SharedString::from(partial.get()))
                    .text_size(px(theme::font_detail()))
                    .text_color(move || theme::action_primary_label().opacity(0.92))
            },
        ))
        .child(when(
            move || !holding.get(),
            move || {
                let on_cancel = on_cancel.clone();
                let on_stop_fill = on_stop_fill.clone();
                let on_stop_send = on_stop_send.clone();
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .pt(px(2.0))
                    .child(
                        button()
                            .on_press(move || on_cancel())
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded_full()
                            .bg(move || theme::action_primary_label().opacity(0.12))
                            .child(
                                text(copy::text("Cancel", "取消", "取消"))
                                    .text_size(px(theme::font_micro()))
                                    .text_color(move || {
                                        theme::action_primary_label().opacity(0.84)
                                    }),
                            ),
                    )
                    .child(when(
                        move || !is_transcribing(),
                        move || {
                            let on_stop_fill = on_stop_fill.clone();
                            let on_stop_send = on_stop_send.clone();
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    button()
                                        .on_press(move || on_stop_fill(false))
                                        .px(px(10.0))
                                        .py(px(4.0))
                                        .rounded_full()
                                        .bg(move || theme::action_primary_label().opacity(0.16))
                                        .child(
                                            text(copy::text("Insert", "填入", "填入"))
                                                .text_size(px(theme::font_micro()))
                                                .text_color(theme::action_primary_label),
                                        ),
                                )
                                .child(
                                    button()
                                        .on_press(move || on_stop_send(true))
                                        .px(px(12.0))
                                        .py(px(4.0))
                                        .rounded_full()
                                        .bg(theme::accent_success)
                                        .child(
                                            text(copy::text("Send", "发送", "傳送"))
                                                .text_size(px(theme::font_micro()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::action_primary_label),
                                        ),
                                )
                        },
                    ))
            },
        ))
        .into_element()
}

fn queued_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

/// Compact remaining countdown for a scheduled queued message, matching
/// desktop's `format_schedule_countdown`.
fn format_queued_countdown(remaining_ms: i64) -> String {
    let seconds = remaining_ms.max(0).saturating_add(999) / 1_000;
    if seconds < 24 * 60 * 60 {
        return format!(
            "{:02}:{:02}:{:02}",
            seconds / 3_600,
            seconds / 60 % 60,
            seconds % 60
        );
    }
    format!(
        "{}d {:02}:{:02}",
        seconds / (24 * 60 * 60),
        seconds / 3_600 % 24,
        seconds / 60 % 60
    )
}

/// Parses a user-entered custom delay in minutes (1 minute to 365 days) into seconds.
fn parse_custom_schedule_minutes(raw: &str) -> Option<u64> {
    let minutes = raw.trim().parse::<u64>().ok()?;
    if !(1..=365 * 24 * 60).contains(&minutes) {
        return None;
    }
    minutes.checked_mul(60)
}

/// The prompts written ahead of the running turn.
#[allow(clippy::too_many_arguments)]
fn queue_card(
    queued: Signal<Vec<QueuedMessageView>>,
    expanded: Signal<bool>,
    paused: Signal<bool>,
    manual: Signal<bool>,
    on_toggle_manual: Action,
    on_send: Rc<dyn Fn(u64)>,
    on_remove: Rc<dyn Fn(u64)>,
    on_move: Rc<dyn Fn(u64, isize)>,
    on_edit: Rc<dyn Fn(QueuedMessageView)>,
    on_schedule: Rc<dyn Fn(QueuedMessageView)>,
    on_clear: Action,
    on_toggle_paused: Action,
) -> impl IntoElement {
    let clock = signal(queued_now_ms());
    let expanded_memo = computed(move || expanded.get());
    spawn(async move {
        loop {
            nsh_core::element::timer(std::time::Duration::from_secs(1)).await;
            if queued.with_untracked(|list| list.iter().any(|item| item.scheduled_at_ms.is_some()))
            {
                clock.set(queued_now_ms());
            }
        }
    });
    surface::card()
        .child(
            view()
                .w_full()
                .min_h(px(theme::TOUCH_TARGET))
                .pl(px(theme::SPACING_MD))
                .pr(px(theme::SPACING_XS))
                .flex_row()
                .items_center()
                .child(
                    button()
                        .test_id("queued-toggle-collapse")
                        .accessibility_label(move || {
                            SharedString::from(if expanded.get() {
                                copy::text("Collapse queue", "折叠队列", "摺疊佇列")
                            } else {
                                copy::text("Expand queue", "展开队列", "展開佇列")
                            })
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(theme::TOUCH_TARGET))
                        .pr(px(theme::SPACING_SM))
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_XS))
                        .active(|style| style.opacity(0.65))
                        .on_press(move || {
                            crate::motion::tick();
                            expanded.update(|open| *open = !*open);
                        })
                        .child(disclosure_chevron(expanded_memo))
                        .child(
                            text(move || {
                                format!(
                                    "{} · {}",
                                    copy::text("Queued", "队列", "佇列"),
                                    queued.with(|queued| queued.len())
                                )
                            })
                            .flex_shrink_0()
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_secondary),
                        )
                        .child(when(
                            move || !expanded.get(),
                            move || {
                                text(move || {
                                    queued.with(|list| {
                                        list.first()
                                            .map(|message| {
                                                if message.attachment_count > 0 {
                                                    format!(
                                                        "{} (+{})",
                                                        message.text, message.attachment_count
                                                    )
                                                } else {
                                                    message.text.clone()
                                                }
                                            })
                                            .unwrap_or_default()
                                    })
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_micro()))
                                .text_color(theme::text_muted)
                            },
                        )),
                )
                .child(action::link(
                    move || {
                        SharedString::from(if manual.get() {
                            copy::text("Manual", "手动发送", "手動傳送")
                        } else {
                            copy::text("Auto", "自动发送", "自動傳送")
                        })
                    },
                    move || on_toggle_manual(),
                ))
                .child(action::link(
                    move || {
                        SharedString::from(if paused.get() {
                            copy::text("Resume", "继续", "繼續")
                        } else {
                            copy::text("Pause", "暂停", "暫停")
                        })
                    },
                    move || on_toggle_paused(),
                ))
                .child(action::link(
                    copy::text("Clear", "清空", "清空"),
                    move || on_clear(),
                )),
        )
        .child(when(
            move || expanded.get(),
            move || {
                let on_send = on_send.clone();
                let on_remove = on_remove.clone();
                let on_move = on_move.clone();
                let on_edit = on_edit.clone();
                let on_schedule = on_schedule.clone();
                view().w_full().flex_col().child(each(
                    move || queued.get(),
                    |message| message.id,
                    move |message, _| {
                        let id = message.with(|message| message.id);
                        let send = on_send.clone();
                        let remove = on_remove.clone();
                        let edit_text = on_edit.clone();
                        let edit_button = on_edit.clone();
                        let schedule_badge = on_schedule.clone();
                        let schedule_button = on_schedule.clone();
                        let dragging = signal(false);
                        view()
                            .w_full()
                            .pl(px(surface::ROW_INSET))
                            .pr(px(theme::SPACING_XS))
                            .pt(px(theme::SPACING_SM))
                            .pb(px(theme::SPACING_XS))
                            .flex_col()
                            .gap(px(2.0))
                            .border_t_1()
                            .border_color(theme::hairline)
                            .style_when(move || dragging.get(), |style| style.bg(theme::fill()))
                            .on_long_press(move || {
                                if !message.with_untracked(|item| item.pending) {
                                    dragging.set(true);
                                }
                            })
                            .on_pan_end({
                                let on_move = on_move.clone();
                                move |event: &PanEvent| {
                                    if !dragging.get_untracked()
                                        || message.with_untracked(|item| item.pending)
                                    {
                                        dragging.set(false);
                                        return;
                                    }
                                    dragging.set(false);
                                    if event.translation.y.0 < -28.0 {
                                        on_move(id, -1);
                                    } else if event.translation.y.0 > 28.0 {
                                        on_move(id, 1);
                                    }
                                }
                            })
                            .child(
                                button()
                                    .disabled(move || message.with(|item| item.pending))
                                    .on_press(move || {
                                        let current = message.get_untracked();
                                        if !current.pending {
                                            edit_text(current);
                                        }
                                    })
                                    .w_full()
                                    .min_w(px(0.0))
                                    .pr(px(theme::SPACING_SM))
                                    .flex_row()
                                    .items_center()
                                    .active(|style| style.opacity(0.6))
                                    .child(
                                        text(move || {
                                            message.with(|message| {
                                                if message.attachment_count > 0 {
                                                    format!(
                                                        "{} (+{})",
                                                        message.text, message.attachment_count
                                                    )
                                                } else {
                                                    message.text.clone()
                                                }
                                            })
                                        })
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::foreground),
                                    ),
                            )
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(when(
                                        move || message.with(|message| message.pending),
                                        move || {
                                            view()
                                                .test_id(&format!("queued-syncing-badge-{id}"))
                                                .h(px(22.0))
                                                .px(px(theme::SPACING_SM))
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .rounded_full()
                                                .bg(theme::fill)
                                                .child(crate::ui::activity::spinner(
                                                    10.0,
                                                    theme::text_muted,
                                                ))
                                                .child(
                                                    text(copy::text(
                                                        "Syncing…",
                                                        "同步中…",
                                                        "同步中…",
                                                    ))
                                                    .text_size(px(theme::font_micro()))
                                                    .text_color(theme::text_muted),
                                                )
                                        },
                                    ))
                                    .child(when(
                                        move || {
                                            message
                                                .with(|message| message.scheduled_at_ms.is_some())
                                        },
                                        move || {
                                            let schedule_badge = schedule_badge.clone();
                                            button()
                                                .test_id(&format!("queued-schedule-badge-{id}"))
                                                .accessibility_label(copy::text(
                                                    "Change schedule",
                                                    "修改定时",
                                                    "修改定時",
                                                ))
                                                .disabled(move || message.with(|item| item.pending))
                                                .on_press(move || {
                                                    let current = message.get_untracked();
                                                    if !current.pending {
                                                        schedule_badge(current);
                                                    }
                                                })
                                                .h(px(22.0))
                                                .px(px(theme::SPACING_SM))
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .rounded_full()
                                                .bg(theme::fill)
                                                .active(|style| style.opacity(0.6))
                                                .child(
                                                    svg(icon!("clock"))
                                                        .size(px(12.0))
                                                        .flex_shrink_0()
                                                        .text_color(theme::primary),
                                                )
                                                .child(
                                                    text(move || {
                                                        let now = clock.get();
                                                        message.with(|message| {
                                                            message
                                                                .scheduled_at_ms
                                                                .map(|at_ms| {
                                                                    format_queued_countdown(
                                                                        at_ms - now,
                                                                    )
                                                                })
                                                                .unwrap_or_default()
                                                        })
                                                    })
                                                    .text_size(px(theme::font_micro()))
                                                    .text_color(theme::primary),
                                                )
                                        },
                                    ))
                                    .child(view().flex_1())
                                    .child(
                                        row_action(
                                            icon!("pencil"),
                                            copy::text("Edit", "编辑", "編輯"),
                                            move || {
                                                let current = message.get_untracked();
                                                if !current.pending {
                                                    edit_button(current);
                                                }
                                            },
                                        )
                                        .disabled(move || message.with(|item| item.pending))
                                        .style_when(
                                            move || message.with(|item| item.pending),
                                            |style| style.opacity(0.35),
                                        )
                                        .test_id(&format!("queued-edit-{id}")),
                                    )
                                    .child(
                                        button()
                                            .test_id(&format!("queued-schedule-{id}"))
                                            .accessibility_label(copy::text(
                                                "Schedule", "定时", "定時",
                                            ))
                                            .disabled(move || message.with(|item| item.pending))
                                            .style_when(
                                                move || message.with(|item| item.pending),
                                                |style| style.opacity(0.35),
                                            )
                                            .on_press(move || {
                                                let current = message.get_untracked();
                                                if !current.pending {
                                                    schedule_button(current);
                                                }
                                            })
                                            .size(px(theme::CHIP_HEIGHT))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .items_center()
                                            .justify_center()
                                            .hit_slop(px(6.0))
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .child(svg(icon!("clock")).size(px(15.0)).text_color(
                                                move || {
                                                    if message
                                                        .with(|item| item.scheduled_at_ms.is_some())
                                                    {
                                                        theme::primary()
                                                    } else {
                                                        theme::text_muted()
                                                    }
                                                },
                                            )),
                                    )
                                    .child({
                                        let on_move = on_move.clone();
                                        row_action(
                                            icon!("chevron-up"),
                                            copy::text("Move up", "上移", "上移"),
                                            move || {
                                                if !message.with_untracked(|item| item.pending) {
                                                    on_move(id, -1);
                                                }
                                            },
                                        )
                                        .disabled(move || message.with(|item| item.pending))
                                        .style_when(
                                            move || message.with(|item| item.pending),
                                            |style| style.opacity(0.35),
                                        )
                                    })
                                    .child({
                                        let on_move = on_move.clone();
                                        row_action(
                                            icon!("chevron-down"),
                                            copy::text("Move down", "下移", "下移"),
                                            move || {
                                                if !message.with_untracked(|item| item.pending) {
                                                    on_move(id, 1);
                                                }
                                            },
                                        )
                                        .disabled(move || message.with(|item| item.pending))
                                        .style_when(
                                            move || message.with(|item| item.pending),
                                            |style| style.opacity(0.35),
                                        )
                                    })
                                    .child(
                                        row_action(
                                            icon!("send"),
                                            copy::text("Send now", "立即发送", "立即傳送"),
                                            move || {
                                                if !message.with_untracked(|item| item.pending) {
                                                    send(id);
                                                }
                                            },
                                        )
                                        .disabled(move || message.with(|item| item.pending))
                                        .style_when(
                                            move || message.with(|item| item.pending),
                                            |style| style.opacity(0.35),
                                        ),
                                    )
                                    .child(
                                        row_action(
                                            icon!("x"),
                                            copy::text("Remove", "移除", "移除"),
                                            move || {
                                                if !message.with_untracked(|item| item.pending) {
                                                    remove(id);
                                                }
                                            },
                                        )
                                        .disabled(move || message.with(|item| item.pending))
                                        .style_when(
                                            move || message.with(|item| item.pending),
                                            |style| style.opacity(0.35),
                                        ),
                                    ),
                            )
                    },
                ))
            },
        ))
}

/// Edits one queued message's text in place, preserving attachments and any schedule.
fn queued_edit_sheet(
    target: Signal<Option<QueuedMessageView>>,
    draft_text: Signal<String>,
    on_save: Rc<dyn Fn(u64, String)>,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_header};
    let close = move || {
        dismiss_keyboard();
        target.set(None);
    };
    bottom_sheet(
        move || target.with(Option::is_some),
        close,
        view()
            .w_full()
            .child(sheet_header(
                copy::text("Edit queued message", "编辑队列消息", "編輯佇列訊息"),
                close,
            ))
            .child(
                sheet_body()
                    .child(
                        field::text_field_well(
                            draft_text,
                            copy::text("Message", "消息内容", "訊息內容"),
                        )
                        .test_id("queued-edit-input")
                        .multiline(true)
                        .h(nsh_core::geometry::Length::Auto)
                        .min_h(px(88.0))
                        .max_h(px(180.0)),
                    )
                    .child(
                        action::solid(copy::text("Save", "保存", "儲存"), move || {
                            let Some(message) = target.get_untracked() else {
                                return;
                            };
                            let text = draft_text.get_untracked();
                            if text.trim().is_empty() && message.attachment_count == 0 {
                                return;
                            }
                            dismiss_keyboard();
                            target.set(None);
                            on_save(message.id, text);
                        })
                        .test_id("queued-edit-save")
                        .w_full()
                        .disabled(move || {
                            let has_attachments = target
                                .with(|item| item.as_ref().is_some_and(|m| m.attachment_count > 0));
                            !has_attachments && draft_text.with(|text| text.trim().is_empty())
                        }),
                    ),
            ),
    )
}

/// Sets, reschedules, or cancels a deadline on one queued message.
fn queued_schedule_sheet(
    target: Signal<Option<QueuedMessageView>>,
    custom_minutes: Signal<String>,
    on_schedule: Rc<dyn Fn(u64, Option<u64>)>,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header};
    let close = move || {
        dismiss_keyboard();
        target.set(None);
    };
    let choices = [
        (
            copy::text("In 5 minutes", "5 分钟后", "5 分鐘後"),
            5 * 60u64,
        ),
        (
            copy::text("In 15 minutes", "15 分钟后", "15 分鐘後"),
            15 * 60u64,
        ),
        (
            copy::text("In 30 minutes", "30 分钟后", "30 分鐘後"),
            30 * 60u64,
        ),
        (copy::text("In 1 hour", "1 小时后", "1 小時後"), 60 * 60u64),
        (
            copy::text("In 2 hours", "2 小时后", "2 小時後"),
            2 * 60 * 60u64,
        ),
    ];
    let mut presets = sheet_card();
    for (index, (label, seconds)) in choices.into_iter().enumerate() {
        let on_schedule = on_schedule.clone();
        if index > 0 {
            presets = presets.child(surface::row_divider());
        }
        presets = presets.child(surface::row(icon!("clock"), label, move || {
            let Some(message) = target.get_untracked() else {
                return;
            };
            dismiss_keyboard();
            target.set(None);
            on_schedule(message.id, Some(seconds));
        }));
    }
    let on_custom = on_schedule.clone();
    let on_clear = on_schedule;
    bottom_sheet(
        move || target.with(Option::is_some),
        close,
        view()
            .w_full()
            .child(sheet_header(
                copy::text(
                    "Schedule queued message",
                    "定时发送队列消息",
                    "定時傳送佇列訊息",
                ),
                close,
            ))
            .child(
                sheet_body()
                    .child(presets)
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                field::text_field_well(
                                    custom_minutes,
                                    copy::text(
                                        "Custom minutes (e.g. 10)",
                                        "自定义分钟数（如 10）",
                                        "自訂分鐘數（如 10）",
                                    ),
                                )
                                .test_id("queued-schedule-custom-input")
                                .flex_1()
                                .min_w(px(0.0)),
                            )
                            .child(
                                action::solid(copy::text("Set", "设置", "設定"), move || {
                                    let Some(message) = target.get_untracked() else {
                                        return;
                                    };
                                    let Some(seconds) = parse_custom_schedule_minutes(
                                        &custom_minutes.get_untracked(),
                                    ) else {
                                        return;
                                    };
                                    dismiss_keyboard();
                                    target.set(None);
                                    on_custom(message.id, Some(seconds));
                                })
                                .test_id("queued-schedule-custom-submit")
                                .disabled(move || {
                                    custom_minutes
                                        .with(|raw| parse_custom_schedule_minutes(raw).is_none())
                                }),
                            ),
                    )
                    .child(when(
                        move || {
                            target.with(|item| {
                                item.as_ref().is_some_and(|m| m.scheduled_at_ms.is_some())
                            })
                        },
                        move || {
                            let on_clear = on_clear.clone();
                            sheet_card().child(
                                button()
                                    .test_id("queued-schedule-clear")
                                    .accessibility_label(copy::text(
                                        "Cancel schedule",
                                        "取消定时",
                                        "取消定時",
                                    ))
                                    .on_press(move || {
                                        let Some(message) = target.get_untracked() else {
                                            return;
                                        };
                                        dismiss_keyboard();
                                        target.set(None);
                                        on_clear(message.id, None);
                                    })
                                    .w_full()
                                    .min_h(px(theme::ROW_HEIGHT))
                                    .px(px(surface::ROW_INSET))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(theme::SPACING_MD))
                                    .active(|style| style.bg(theme::row_pressed_bg()))
                                    .child(
                                        svg(icon!("x"))
                                            .size(px(theme::ICON_MD))
                                            .flex_shrink_0()
                                            .text_color(theme::accent_red),
                                    )
                                    .child(
                                        text(copy::text("Cancel schedule", "取消定时", "取消定時"))
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .text_size(px(theme::font_body()))
                                            .text_color(theme::accent_red),
                                    ),
                            )
                        },
                    )),
            ),
    )
}

/// The session's standing objective, above the plan it is worked through.
fn goal_bar(
    goal: Signal<Option<GoalView>>,
    on_control: Rc<dyn Fn(GoalControl)>,
) -> impl IntoElement {
    let pause = on_control.clone();
    let resume = on_control.clone();
    let clear = on_control;
    surface::card()
        .pl(px(surface::ROW_INSET))
        .pr(px(theme::SPACING_XS))
        .py(px(theme::SPACING_SM))
        .gap(px(2.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    svg(icon!("crosshair"))
                        .size(px(theme::ICON_SM))
                        .flex_shrink_0()
                        .text_color(theme::text_muted),
                )
                .child(
                    text(move || {
                        goal.with(|goal| {
                            goal.as_ref()
                                .map(|goal| goal.objective.clone())
                                .unwrap_or_default()
                        })
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(theme::font_detail()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::foreground),
                )
                .child(
                    text(move || {
                        goal.with(|goal| goal.as_ref().map(goal_phase_label).unwrap_or_default())
                    })
                    .flex_shrink_0()
                    .pr(px(theme::SPACING_SM))
                    .text_size(px(theme::font_micro()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        goal.with(|goal| {
                            goal.as_ref()
                                .map(goal_phase_color)
                                .unwrap_or_else(theme::text_muted)
                        })
                    }),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .child(
                    text(move || {
                        goal.with(|goal| {
                            goal.as_ref()
                                .and_then(|goal| goal.progress.clone())
                                .unwrap_or_default()
                        })
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(theme::font_micro()))
                    .text_color(theme::text_muted),
                )
                .child(when(
                    move || goal.with(|goal| goal.as_ref().is_some_and(|goal| goal.can_pause)),
                    {
                        let pause = pause.clone();
                        move || {
                            let pause = pause.clone();
                            action::link(copy::text("Pause", "暂停", "暫停"), move || {
                                pause(GoalControl::Pause)
                            })
                        }
                    },
                ))
                .child(when(
                    move || goal.with(|goal| goal.as_ref().is_some_and(|goal| goal.can_resume)),
                    {
                        let resume = resume.clone();
                        move || {
                            let resume = resume.clone();
                            action::link(copy::text("Resume", "继续", "繼續"), move || {
                                resume(GoalControl::Resume)
                            })
                        }
                    },
                ))
                .child(when(
                    move || goal.with(|goal| goal.as_ref().is_some_and(|goal| goal.can_clear)),
                    {
                        let clear = clear.clone();
                        move || {
                            let clear = clear.clone();
                            action::link(copy::text("Clear", "清除", "清除"), move || {
                                clear(GoalControl::Clear)
                            })
                        }
                    },
                )),
        )
}

fn goal_phase_label(goal: &GoalView) -> String {
    match goal.phase {
        GoalPhaseView::Active => copy::text("Active", "进行中", "進行中"),
        GoalPhaseView::Paused => copy::text("Paused", "已暂停", "已暫停"),
        GoalPhaseView::Blocked => copy::text("Blocked", "受阻", "受阻"),
        GoalPhaseView::UsageLimited => copy::text("Limit reached", "已达限额", "已達限額"),
        GoalPhaseView::BudgetLimited => copy::text("Budget reached", "已达预算", "已達預算"),
        GoalPhaseView::Complete => copy::text("Complete", "已完成", "已完成"),
        GoalPhaseView::Unknown => copy::text("Unknown", "未知", "未知"),
    }
    .to_owned()
}

fn goal_phase_color(goal: &GoalView) -> Hsla {
    match goal.phase {
        GoalPhaseView::Active => theme::color_token("chart-1"),
        GoalPhaseView::Paused | GoalPhaseView::Blocked => theme::color_token("warning"),
        GoalPhaseView::UsageLimited | GoalPhaseView::BudgetLimited => theme::accent_red(),
        GoalPhaseView::Complete => theme::color_token("chart-2"),
        GoalPhaseView::Unknown => theme::text_muted(),
    }
}

/// The Agent's current plan, with its steps one tap away.
fn plan_bar(plan: Signal<Option<PlanView>>, open: Signal<bool>) -> impl IntoElement {
    let expanded = computed(move || open.get());
    surface::card()
        .child(
            button()
                .w_full()
                .min_h(px(theme::ROW_HEIGHT))
                .pl(px(surface::ROW_INSET))
                .pr(px(theme::SPACING_MD))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .accessibility_label(copy::text("Steps", "步骤", "步驟"))
                .active(|style| style.bg(theme::row_pressed_bg()))
                .on_press(move || open.update(|open| *open = !*open))
                .child(
                    svg(icon!("list-checks"))
                        .size(px(theme::ICON_SM))
                        .flex_shrink_0()
                        .text_color(theme::text_muted),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .child(
                            text(move || {
                                plan.with(|plan| {
                                    plan.as_ref()
                                        .map(|plan| plan.title.clone())
                                        .filter(|title| !title.trim().is_empty())
                                        .unwrap_or_else(|| {
                                            copy::text("Current plan", "当前计划", "目前計劃")
                                                .to_owned()
                                        })
                                })
                            })
                            .truncate()
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                        )
                        .child(
                            text(move || {
                                plan.with(|plan| {
                                    plan.as_ref()
                                        .and_then(|plan| plan.steps.get(plan.current))
                                        .map(|step| step.title.clone())
                                        .unwrap_or_default()
                                })
                            })
                            .truncate()
                            .text_size(px(theme::font_micro()))
                            .text_color(theme::text_muted),
                        ),
                )
                .child(
                    text(move || {
                        plan.with(|plan| {
                            plan.as_ref()
                                .map(|plan| format!("{}/{}", plan.completed, plan.steps.len()))
                                .unwrap_or_default()
                        })
                    })
                    .flex_shrink_0()
                    .text_size(px(theme::font_micro()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_muted),
                )
                .child(disclosure_chevron(expanded)),
        )
        .child(when(
            move || open.get(),
            move || {
                view()
                    .w_full()
                    .flex_col()
                    .px(px(surface::ROW_INSET))
                    .py(px(theme::SPACING_SM))
                    .gap(px(theme::SPACING_SM))
                    .border_t_1()
                    .border_color(theme::hairline)
                    .child(each(
                        move || {
                            plan.with(|plan| {
                                plan.as_ref()
                                    .map(|plan| plan.steps.clone())
                                    .unwrap_or_default()
                            })
                        },
                        |step| step.title.clone(),
                        move |step, _| {
                            let ink = move || match step.with(|step| step.state) {
                                PlanStepState::Completed => theme::accent_success(),
                                PlanStepState::Running => theme::accent_blue(),
                                PlanStepState::Failed => theme::accent_red(),
                                PlanStepState::Pending => theme::text_muted().opacity(0.5),
                            };
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .child(surface::status_dot(ink))
                                .child(
                                    text(move || step.with(|step| step.title.clone()))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_size(px(theme::font_caption()))
                                        .text_color(move || {
                                            if step.with(|step| step.state)
                                                == PlanStepState::Pending
                                            {
                                                theme::text_muted()
                                            } else {
                                                theme::text_secondary()
                                            }
                                        }),
                                )
                        },
                    ))
            },
        ))
}

fn background_task_default_label_for_locale(locale: vibex_locale::locale::Locale) -> &'static str {
    locale.text("Background work", "后台工作", "背景工作")
}

fn background_task_display_label_for_locale(
    task: &BackgroundTaskView,
    locale: vibex_locale::locale::Locale,
) -> String {
    let label = task.label.trim();
    if label.is_empty() {
        background_task_default_label_for_locale(locale).to_owned()
    } else {
        label.to_owned()
    }
}

fn background_task_display_label(task: &BackgroundTaskView) -> String {
    background_task_display_label_for_locale(task, copy::language().locale())
}

fn background_task_status_label_for_locale(
    status: BackgroundTaskStatus,
    locale: vibex_locale::locale::Locale,
) -> &'static str {
    match status {
        BackgroundTaskStatus::Started => locale.text("Started", "已开始", "已開始"),
        BackgroundTaskStatus::Running => locale.text("Running", "进行中", "進行中"),
    }
}

fn background_task_status_label(status: BackgroundTaskStatus) -> &'static str {
    background_task_status_label_for_locale(status, copy::language().locale())
}

fn background_task_status_meta_for_locale(
    task: &BackgroundTaskView,
    locale: vibex_locale::locale::Locale,
) -> String {
    let status = background_task_status_label_for_locale(task.status, locale);
    if task.started_at_ms > 0 {
        format!("{status} · {}", work_duration(task.started_at_ms, 0, false))
    } else {
        status.to_owned()
    }
}

fn background_task_status_meta(task: &BackgroundTaskView) -> String {
    background_task_status_meta_for_locale(task, copy::language().locale())
}

fn background_tasks_header_copy_for_locale(
    tasks: &[BackgroundTaskView],
    locale: vibex_locale::locale::Locale,
) -> (String, String) {
    let Some(latest) = tasks.last() else {
        return (String::new(), String::new());
    };
    let latest_label = background_task_display_label_for_locale(latest, locale);
    if tasks.len() == 1 {
        (latest_label, latest.summary.clone())
    } else {
        let title = format!(
            "{} · {}",
            background_task_default_label_for_locale(locale),
            tasks.len()
        );
        let summary = if latest.summary.trim().is_empty() {
            latest_label
        } else if latest.label.trim().is_empty() {
            latest.summary.clone()
        } else {
            format!("{latest_label}: {}", latest.summary)
        };
        (title, summary)
    }
}

fn background_tasks_header_copy(tasks: &[BackgroundTaskView]) -> (String, String) {
    background_tasks_header_copy_for_locale(tasks, copy::language().locale())
}

fn background_task_default_label() -> &'static str {
    background_task_default_label_for_locale(copy::language().locale())
}

/// Active background tasks and subagents running for the open session, aligned
/// with the desktop composer collaboration bar and TUI background-work band.
fn background_tasks_bar(
    tasks: Signal<Vec<BackgroundTaskView>>,
    open: Signal<bool>,
) -> impl IntoElement {
    let expanded = computed(move || open.get());
    surface::card()
        .test_id("mobile-session-background-work-bar")
        .child(
            button()
                .test_id("mobile-session-background-work-toggle")
                .w_full()
                .min_h(px(theme::ROW_HEIGHT))
                .pl(px(surface::ROW_INSET))
                .pr(px(theme::SPACING_MD))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .accessibility_label(background_task_default_label())
                .active(|style| style.bg(theme::row_pressed_bg()))
                .on_press(move || open.update(|open| *open = !*open))
                .child(crate::ui::activity::spinner(14.0, theme::primary))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .child(
                            text(move || tasks.with(|list| background_tasks_header_copy(list).0))
                                .truncate()
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground),
                        )
                        .child(
                            text(move || tasks.with(|list| background_tasks_header_copy(list).1))
                                .truncate()
                                .text_size(px(theme::font_micro()))
                                .text_color(theme::text_muted),
                        ),
                )
                .child(
                    text(move || {
                        tasks.with(|list| {
                            if list.len() > 1 {
                                list.len().to_string()
                            } else {
                                list.last()
                                    .map(|task| {
                                        background_task_status_label(task.status).to_owned()
                                    })
                                    .unwrap_or_default()
                            }
                        })
                    })
                    .flex_shrink_0()
                    .text_size(px(theme::font_micro()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_muted),
                )
                .child(disclosure_chevron(expanded)),
        )
        .child(when(
            move || open.get(),
            move || {
                view()
                    .test_id("mobile-session-background-work-list")
                    .w_full()
                    .flex_col()
                    .px(px(surface::ROW_INSET))
                    .py(px(theme::SPACING_SM))
                    .gap(px(theme::SPACING_SM))
                    .border_t_1()
                    .border_color(theme::hairline)
                    .child(each(
                        move || tasks.get(),
                        |task| task.id.clone(),
                        move |task, _| {
                            view()
                                .w_full()
                                .flex_row()
                                .items_start()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    view()
                                        .pt(px(5.0))
                                        .flex_shrink_0()
                                        .child(surface::status_dot(theme::accent_blue)),
                                )
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_col()
                                        .gap(px(1.0))
                                        .child(
                                            view()
                                                .w_full()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(theme::SPACING_SM))
                                                .child(
                                                    text(move || {
                                                        task.with(background_task_display_label)
                                                    })
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .truncate()
                                                    .text_size(px(theme::font_caption()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::text_secondary),
                                                )
                                                .child(
                                                    text(move || {
                                                        task.with(background_task_status_meta)
                                                    })
                                                    .flex_shrink_0()
                                                    .text_size(px(theme::font_micro()))
                                                    .text_color(theme::text_muted),
                                                ),
                                        )
                                        .child(
                                            text(move || task.with(|item| item.summary.clone()))
                                                .truncate()
                                                .text_size(px(theme::font_micro()))
                                                .text_color(theme::text_muted),
                                        ),
                                )
                        },
                    ))
            },
        ))
}

/// The panels of the runtime sheet: the model, and the Agent's own options.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimePanel {
    Model,
    Reasoning,
    Mode,
    Options,
}

impl RuntimePanel {
    /// The panel's name on the sheet's segmented control.
    fn label(self) -> &'static str {
        match self {
            Self::Model => copy::text("Model", "模型", "模型"),
            Self::Reasoning => copy::text("Reasoning", "推理", "推理"),
            Self::Mode => copy::text("Mode", "模式", "模式"),
            Self::Options => copy::text("Options", "选项", "選項"),
        }
    }
}

fn token_chip(usage: Signal<Option<TokenUsageView>>) -> impl IntoElement {
    let label = copy::text("Token usage", "Token 使用情况", "Token 使用情況");
    button()
        .accessibility_label(label)
        .on_press(move || {
            let usage = usage.get_untracked();
            dismiss_keyboard();
            spawn(async move {
                let body = token_usage_detail(usage.as_ref());
                let _ = nsh_base::alert_dialog()
                    .title(label)
                    .description(body)
                    .show()
                    .await;
            });
        })
        .size(px(theme::COMPOSER_OPTION_SIZE))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded_full()
        .active(|style| style.bg(theme::row_pressed_bg()))
        .child(
            canvas(move || {
                use std::f32::consts::{FRAC_PI_2, TAU};
                let percent = usage
                    .with(|usage| usage.as_ref().and_then(|usage| usage.percent))
                    .unwrap_or(0)
                    .min(100);
                let color = match percent {
                    91.. => theme::accent_red(),
                    70..=90 => theme::accent_yellow(),
                    _ => theme::text_muted(),
                };
                let ring = Painter::new()
                    .line_width(2.0)
                    .stroke_color(theme::text_muted().opacity(0.3))
                    .arc(10.0, 10.0, 8.0, 0.0, TAU)
                    .stroke();
                if percent == 0 {
                    ring
                } else {
                    ring.begin_path()
                        .stroke_color(color)
                        .arc(
                            10.0,
                            10.0,
                            8.0,
                            -FRAC_PI_2,
                            TAU * f32::from(percent) / 100.0 - FRAC_PI_2,
                        )
                        .stroke()
                }
            })
            .size(px(20.0)),
        )
}

fn token_usage_detail(usage: Option<&TokenUsageView>) -> String {
    let Some(usage) = usage else {
        return copy::text(
            "The runtime has not reported token usage yet.",
            "运行时尚未上报 token 使用情况。",
            "執行環境尚未回報 Token 使用情況。",
        )
        .to_owned();
    };
    if let Some(percent) = usage.percent.filter(|_| usage.size > 0) {
        format!(
            "{} {percent}% · {} / {}",
            copy::text("Context used", "上下文已用", "上下文已用"),
            compact_tokens(usage.used),
            compact_tokens(usage.size)
        )
    } else {
        format!(
            "{} {} · {} {}",
            copy::text("Input", "输入", "輸入"),
            compact_tokens(usage.input),
            copy::text("Output", "输出", "輸出"),
            compact_tokens(usage.output)
        )
    }
}

fn compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}m", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// The prompts already sent, one tap from the composer.
fn history_sheet(
    host: SessionHost,
    jump: Signal<Option<i64>>,
    composer_input: ElementRef,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header};
    let open = host.history_open;
    let history = host.history;
    let limit = signal(12usize);
    let close = host.on_close_history;
    let recall = host.on_recall_history;
    effect(move || {
        if !open.get() {
            limit.set(12);
        }
    });
    bottom_sheet(
        move || open.get(),
        {
            let close = close.clone();
            move || close()
        },
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.72))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Earlier messages", "历史消息", "歷史訊息"),
                {
                    let close = close.clone();
                    move || close()
                },
            ))
            .child(
                scroll().min_h(px(0.0)).flex_shrink(1.0).child(
                    sheet_body()
                        .child(sheet_card().child(each(
                            move || {
                                history.with(|history| {
                                    history
                                        .iter()
                                        .take(limit.get())
                                        .cloned()
                                        .collect::<Vec<_>>()
                                })
                            },
                            |entry| entry.id.clone(),
                            move |entry, _| {
                                let close = close.clone();
                                let recall = recall.clone();
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .pr(px(theme::SPACING_SM))
                                    .border_b_1()
                                    .border_b_color(theme::hairline)
                                    .child(
                                        button()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .min_h(px(theme::ROW_HEIGHT))
                                            .pl(px(surface::ROW_INSET))
                                            .pr(px(theme::SPACING_SM))
                                            .py(px(theme::SPACING_SM))
                                            .items_start()
                                            .justify_center()
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || {
                                                close();
                                                jump.set(Some(entry.with(|entry| entry.sequence)));
                                            })
                                            .child(
                                                text(move || {
                                                    entry.with(|entry| entry.text.clone())
                                                })
                                                .number_of_lines(2u32)
                                                .text_size(px(theme::font_detail()))
                                                .line_height(theme::line_height_for(
                                                    theme::font_detail(),
                                                ))
                                                .text_color(theme::foreground),
                                            ),
                                    )
                                    .child(surface::ghost_button(
                                        icon!("text-cursor-input"),
                                        copy::text("Use in composer", "带入输入框", "帶入輸入框"),
                                        move || {
                                            recall(&entry.with(|entry| entry.text.clone()));
                                            set_timeout(
                                                std::time::Duration::from_millis(220),
                                                move || composer_input.focus(),
                                            );
                                        },
                                    ))
                            },
                        )))
                        .child(when(
                            move || history.with(Vec::len) > limit.get(),
                            move || {
                                view().w_full().items_center().child(action::link(
                                    copy::text("Show older", "显示更早", "顯示更早"),
                                    move || limit.update(|limit| *limit += 12),
                                ))
                            },
                        )),
                ),
            ),
    )
}

/// The runtime sheet: what runs the session, and how. One sheet with a panel
/// a kind of choice: the model, and the Agent's own option groups.
pub(crate) fn runtime_sheet(
    host: RuntimePickerHost,
    panel: Signal<RuntimePanel>,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_header};
    let open = host.open;
    let close = host.on_close;
    let on_choose_agent = host.on_choose_agent;
    let query = signal(String::new());
    let agent = signal(None::<String>);
    let options = host.options;
    let readiness = host.readiness;
    let busy = host.busy;
    let reasoning = host.reasoning;
    let modes = host.modes;
    let features = host.features;
    effect(move || {
        if !open.get() {
            query.set(String::new());
            agent.set(None);
            panel.set(RuntimePanel::Model);
        }
    });
    // The panels the runtime has something to offer on.
    let panels = computed(move || {
        let mut panels = vec![RuntimePanel::Model];
        if !reasoning.with(Vec::is_empty) {
            panels.push(RuntimePanel::Reasoning);
        }
        if !modes.with(Vec::is_empty) {
            panels.push(RuntimePanel::Mode);
        }
        if !features.with(Vec::is_empty) {
            panels.push(RuntimePanel::Options);
        }
        panels
    });
    effect(move || {
        let current = panel.get_untracked();
        if !panels.with(|panels| panels.contains(&current)) {
            panel.set(RuntimePanel::Model);
        }
    });
    let agents = computed(move || {
        options.with(|options| {
            let mut seen = std::collections::HashSet::new();
            options
                .iter()
                .filter(|option| seen.insert(&option.agent_id))
                .map(|option| (option.agent_id.clone(), option.agent.clone()))
                .collect::<Vec<_>>()
        })
    });
    let active_agent = computed(move || {
        agent.get().or_else(|| {
            options.with(|options| {
                options
                    .iter()
                    .find(|option| option.selected)
                    .or_else(|| options.iter().find(|option| option.available))
                    .or_else(|| options.first())
                    .map(|option| option.agent_id.clone())
            })
        })
    });
    let filtered = computed(move || {
        let raw_query = query.get();
        let trimmed = raw_query.trim();
        let agent = active_agent.get();
        if trimmed.is_empty() {
            return options.with(|options| {
                options
                    .iter()
                    .filter(|option| agent.as_ref() == Some(&option.agent_id))
                    .cloned()
                    .collect::<Vec<_>>()
            });
        }
        let search = trimmed.to_lowercase();
        options.with(|options| {
            options
                .iter()
                .filter(|option| {
                    agent.as_ref() == Some(&option.agent_id)
                        && [
                            &option.model,
                            &option.model_id,
                            &option.source_label,
                            &option.detail,
                        ]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&search))
                })
                .cloned()
                .collect::<Vec<_>>()
        })
    });

    // One fold per source, in the order the sources first appear: a reader
    // choosing a model is choosing where it comes from too, and a flat list of
    // every model says nothing about that.
    let grouped = computed(move || {
        let mut groups: Vec<(String, String, Vec<RuntimeOptionView>)> = Vec::new();
        for option in filtered.get() {
            match groups
                .iter_mut()
                .find(|(key, _, _)| *key == option.source_key)
            {
                Some((_, _, options)) => options.push(option),
                None => {
                    // The provider, account or route's own name: a fold is
                    // titled by where its models come from, never by the Agent.
                    let label = if !option.source_label.is_empty() {
                        option.source_label.clone()
                    } else if !option.detail.is_empty() {
                        option.detail.clone()
                    } else {
                        option.agent.clone()
                    };
                    groups.push((option.source_key.clone(), label, vec![option]));
                }
            }
        }
        groups
    });
    // A fold starts closed unless it holds the current choice: a reader who
    // opens the picker to see what they are on should not have to open a fold
    // to find it, and every other source starts out of the way. While searching,
    // every matching fold opens so matches are immediately visible.
    let collapsed = signal(Vec::<String>::new());
    effect(move || {
        // Recomputed whenever the visible set changes — a new Agent, a new
        // search — because the folds that are worth opening change with it.
        let searching = !query.get().trim().is_empty();
        let groups = grouped.get();
        let has_selected = groups
            .iter()
            .any(|(_, _, options)| options.iter().any(|option| option.selected));
        let has_preferred = !has_selected
            && groups
                .iter()
                .any(|(_, _, options)| options.iter().any(|option| option.preferred));
        collapsed.set(if searching {
            Vec::new()
        } else if has_selected {
            groups
                .iter()
                .filter(|(_, _, options)| !options.iter().any(|option| option.selected))
                .map(|(key, _, _)| key.clone())
                .collect()
        } else if has_preferred {
            groups
                .iter()
                .filter(|(_, _, options)| !options.iter().any(|option| option.preferred))
                .map(|(key, _, _)| key.clone())
                .collect()
        } else {
            groups
                .iter()
                .skip(1)
                .map(|(key, _, _)| key.clone())
                .collect()
        });
    });
    bottom_sheet(
        move || open.get(),
        {
            let close = close.clone();
            move || close()
        },
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.78))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Session settings", "会话设置", "工作階段設定"),
                move || {
                    dismiss_keyboard();
                    close();
                },
            ))
            .child(when(
                move || panels.with(|panels| panels.len() > 1),
                move || {
                    view()
                        .w_full()
                        .flex_shrink_0()
                        .px(px(theme::SPACING_MD))
                        .pb(px(theme::SPACING_MD))
                        .child(dynamic(move || {
                            let mut track = surface::segment_track();
                            for candidate in panels.get() {
                                track = track.child(surface::segment(
                                    candidate.label(),
                                    move || panel.get() == candidate,
                                    move || {
                                        dismiss_keyboard();
                                        panel.set(candidate);
                                    },
                                ));
                            }
                            track
                        }))
                },
            ))
            .child(when(
                move || panel.get() == RuntimePanel::Model,
                {
                    let on_choose_agent = on_choose_agent.clone();
                    move || {
                        let on_choose_agent_for_each = on_choose_agent.clone();
                        let strip_initialized = stored(false);
                    effect(move || {
                        if !open.get() {
                            strip_initialized.replace(false);
                        }
                    });
                    view()
                        .w_full()
                        .flex_shrink_0()
                        .gap(px(theme::SPACING_SM))
                        .pb(px(theme::SPACING_SM))
                        .child(
                            pager::guard_horizontal_scroll(scroll().horizontal())
                                .scrollbar(false)
                                .fading_edge_length(|| nsh_core::FadingEdge::both(px(16.0)))
                                .w_full()
                                .child(
                                view()
                                    .flex_row()
                                    .px(px(theme::SPACING_MD))
                                    .gap(px(6.0))
                                    .child(each(
                                        move || agents.get(),
                                        |row| row.0.clone(),
                                        move |row, _| {
                                            let on_choose_agent = on_choose_agent_for_each.clone();
                                            let agent_id =
                                                row.with_untracked(|row| row.0.clone());
                                            let chip = element_ref();
                                            let laid_out = signal(false);
                                            let chosen = move || {
                                                active_agent.with(|id| {
                                                    row.with(|row| id.as_ref() == Some(&row.0))
                                                })
                                            };
                                            effect(move || {
                                                if laid_out.get()
                                                    && open.get()
                                                    && active_agent.with(|id| {
                                                        id.as_deref() == Some(agent_id.as_str())
                                                    })
                                                {
                                                    let animated =
                                                        strip_initialized.replace(true);
                                                    chip.reveal(
                                                        RevealOptions::default()
                                                            .horizontal(ScrollAlignment::Center)
                                                            .animated(animated),
                                                    );
                                                }
                                            });
                                            view()
                                                .flex_shrink_0()
                                                .element_ref(&chip)
                                                .on_layout(move |_: &Bounds<Points>| {
                                                    if !laid_out.get_untracked() {
                                                        laid_out.set(true);
                                                    }
                                                })
                                                .child(
                                                    button()
                                                        .h(px(theme::SEGMENT_HEIGHT))
                                                        .px(px(theme::SPACING_MD))
                                                        .flex_shrink_0()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .rounded_full()
                                                        .bg(move || {
                                                            if chosen() {
                                                                theme::action_primary()
                                                            } else {
                                                                theme::fill()
                                                            }
                                                        })
                                                        .active(|style| style.opacity(0.7))
                                                        .on_press({
                                                            let on_choose_agent =
                                                                on_choose_agent.clone();
                                                            move || {
                                                                let id = row.with_untracked(
                                                                    |row| row.0.clone(),
                                                                );
                                                                agent.set(Some(id.clone()));
                                                                if let Some(choose) =
                                                                    &on_choose_agent
                                                                {
                                                                    choose(&id);
                                                                }
                                                            }
                                                        })
                                                        .child(dynamic(move || {
                                                            svg(icon(agent_icon(
                                                                &row.with(|row| row.0.clone()),
                                                            )))
                                                            .size(px(14.0))
                                                            .flex_shrink_0()
                                                            .text_color(move || {
                                                                if chosen() {
                                                                    theme::action_primary_label()
                                                                } else {
                                                                    theme::text_secondary()
                                                                }
                                                            })
                                                        }))
                                                        .child(
                                                            text(move || {
                                                                row.with(|row| row.1.clone())
                                                            })
                                                            .text_size(px(theme::font_caption()))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(move || {
                                                                if chosen() {
                                                                    theme::action_primary_label()
                                                                } else {
                                                                    theme::text_secondary()
                                                                }
                                                            }),
                                                        ),
                                                )
                                        },
                                    )),
                            ),
                        )
                        .child(dynamic(move || {
                            let summary = active_agent.get().and_then(|id| {
                                readiness.with(|map| map.get(&id).cloned())
                            });
                            let Some(summary) = summary.filter(|s| !s.is_empty()) else {
                                return view();
                            };
                            let quota_color = match summary.quota_tone {
                                vibex_ui::AgentQuotaTone::Critical => theme::accent_red(),
                                vibex_ui::AgentQuotaTone::Warning => theme::accent_yellow(),
                                vibex_ui::AgentQuotaTone::Healthy => theme::accent_success(),
                                vibex_ui::AgentQuotaTone::Unknown => theme::text_secondary(),
                            };
                            let mut row = view()
                                .mx(px(theme::SPACING_MD))
                                .px(px(10.0))
                                .py(px(6.0))
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .rounded(px(theme::RADIUS_CONTROL))
                                .bg(theme::fill())
                                .border_1()
                                .border_color(theme::hairline);
                            if let Some(plan) = summary.plan_capsule {
                                row = row.child(
                                    view()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(theme::RADIUS_CHIP))
                                        .bg(theme::fill_strong())
                                        .child(
                                            text(plan)
                                                .text_size(px(theme::font_micro()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::foreground),
                                        ),
                                );
                            }
                            if let Some(remaining) = summary.remaining_label {
                                let label = match summary.reset_hint {
                                    Some(hint) => format!("{remaining} · {hint}"),
                                    None => remaining,
                                };
                                row = row.child(
                                    text(label)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_size(px(theme::font_micro()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(quota_color),
                                );
                            } else {
                                row = row.child(view().flex_1().min_w(px(0.0)));
                            }
                            if summary.needs_sign_in {
                                row = row.child(
                                    text(copy::text(
                                        "Sign in needed",
                                        "需登录",
                                        "需登入",
                                    ))
                                    .flex_shrink_0()
                                    .text_size(px(theme::font_micro()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::accent_yellow()),
                                );
                            } else if let Some(origin) = summary.origin_label {
                                row = row.child(
                                    text(origin)
                                        .flex_shrink_0()
                                        .text_size(px(theme::font_micro()))
                                        .text_color(theme::text_muted),
                                );
                            }
                            row
                        }))
                        .child(
                            surface::field_pill()
                                .mx(px(theme::SPACING_MD))
                                .child(surface::field_glyph(icon!("search")))
                                .child(
                                    field::text_field_bare(
                                        query,
                                        copy::text("Search models", "搜索模型", "搜尋模型"),
                                    )
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h_full(),
                                ),
                        )
                    }
                },
            ))
            .child(
                scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                    view()
                        .w_full()
                        .px(px(theme::SPACING_MD))
                        // This sheet has a search field above it: the
                        // keyboard's room comes out of the list, so a focused
                        // field is not pushed under the sheet's lip.
                        .pb_keyboard_plus(px(theme::SPACING_LG))
                        .child(when(move || panel.get() == RuntimePanel::Model, {
                            let choose = host.on_choose_runtime.clone();
                            move || {
                                let choose = choose.clone();
                                view()
                                    .w_full()
                                    .child(when(
                                        move || !filtered.with(Vec::is_empty),
                                        move || {
                                            let choose = choose.clone();
                                            let collapsed = collapsed;
                                            dynamic(move || {
                                            view().w_full().flex_col().gap(px(theme::SPACING_MD)).children(
                                                grouped.get().into_iter().map(
                                                    |(key, label, options)| {
                                                        let choose = choose.clone();
                                                        let fold_key = key.clone();
                                                        let open = move || {
                                                            !collapsed.with(|folded| {
                                                                folded.contains(&fold_key)
                                                            })
                                                        };
                                                        let toggle = {
                                                            let key = key.clone();
                                                            move || {
                                                                let key = key.clone();
                                                                collapsed.update(|folded| {
                                                                    if let Some(at) = folded
                                                                        .iter()
                                                                        .position(|folded| *folded == key)
                                                                    {
                                                                        folded.remove(at);
                                                                    } else {
                                                                        folded.push(key);
                                                                    }
                                                                });
                                                            }
                                                        };
                                                        // The source's own mark, so a fold says
                                                        // whose models are under it before the
                                                        // name is read.
                                                        let source_mark = source_mark_svg(
                                                            &key,
                                                            &label,
                                                            &options[0].agent_id,
                                                            options.iter().find_map(|option| {
                                                                (!option.model_id.is_empty())
                                                                    .then_some(option.model_id.as_str())
                                                            }),
                                                        );
                                                        let selected_here = options.iter().any(|o| o.selected);
                                                        view()
                                                            .w_full()
                                                            .flex_col()
                                                            .rounded(px(theme::RADIUS_GROUP))
                                                            .bg(theme::block_surface)
                                                            .overflow_hidden()
                                                            .child(
                                                                button()
                                                                    .w_full()
                                                                    .min_h(px(theme::ROW_HEIGHT))
                                                                    .px(px(surface::ROW_INSET))
                                                                    .flex_row()
                                                                    .items_center()
                                                                    .gap(px(theme::SPACING_MD))
                                                                    .active(|style| {
                                                                        style.bg(theme::row_pressed_bg())
                                                                    })
                                                                    .on_press(toggle)
                                                                    .child(
                                                                        view()
                                                                            .flex_shrink_0()
                                                                            .child(
                                                                                svg(source_mark)
                                                                                    .size(px(theme::ICON_MD))
                                                                                    .text_color(theme::foreground),
                                                                            ),
                                                                    )
                                                                    .child(
                                                                        text(label)
                                                                            .flex_1()
                                                                            .min_w(px(0.0))
                                                                            .truncate()
                                                                            .text_size(px(theme::font_caption()))
                                                                            .font_weight(FontWeight::MEDIUM)
                                                                            .text_color(theme::text_secondary),
                                                                    )
                                                                    .child(when(
                                                                        move || selected_here,
                                                                        || {
                                                                            svg(icon!("check"))
                                                                                .size(px(theme::ICON_SM))
                                                                                .flex_shrink_0()
                                                                                .text_color(theme::text_muted)
                                                                        },
                                                                    ))
                                                                    .child({
                                                                        // `icon!` takes a
                                                                        // literal, so the two
                                                                        // faces are two calls.
                                                                        if open() {
                                                                            svg(icon!("chevron-up"))
                                                                                .size(px(theme::ICON_SM))
                                                                                .flex_shrink_0()
                                                                                .text_color(theme::text_muted)
                                                                                .into_element()
                                                                        } else {
                                                                            svg(icon!("chevron-down"))
                                                                                .size(px(theme::ICON_SM))
                                                                                .flex_shrink_0()
                                                                                .text_color(theme::text_muted)
                                                                                .into_element()
                                                                        }
                                                                    }),
                                                            )
                                                            .child(when(open, {
                                                                let choose = choose.clone();
                                                                let options = options.clone();
                                                                move || {
                                                                    let choose = choose.clone();
                                                                    view().w_full().flex_col().children(
                                                                        options.iter().map(|row| {
                                                                            let choose = choose.clone();
                                                                            let id = row.id.clone();
                                                                            let selected = row.selected;
                                                                            let available = row.available;
                                                                            let model = row.model.clone();
                                                                            let detail = row.detail.clone();
                                                                            let model_mark =
                                                                                model_mark_svg(&row.model_id);
                                                                            button()
                                                                                .w_full()
                                                                                .min_h(px(theme::ROW_HEIGHT))
                                                                                .pl(px(theme::SPACING_XL + theme::SPACING_MD))
                                                                                .pr(px(surface::ROW_INSET))
                                                                                .py(px(theme::SPACING_SM))
                                                                                .flex_row()
                                                                                .items_center()
                                                                                .gap(px(theme::SPACING_MD))
                                                                                .active(|style| {
                                                                                    style.bg(theme::row_pressed_bg())
                                                                                })
                                                                                .on_press(move || {
                                                                                    dismiss_keyboard();
                                                                                    choose(&id);
                                                                                })
                                                                                .disabled(move || busy.get() || !available)
                                                                                .disabled_style(|style| {
                                                                                    style.opacity(0.45)
                                                                                })
                                                                                .child(
                                                                                    svg(model_mark)
                                                                                        .size(px(theme::ICON_SM))
                                                                                        .flex_shrink_0()
                                                                                        .text_color(theme::text_secondary),
                                                                                )
                                                                                .child(
                                                                                    view()
                                                                                        .flex_1()
                                                                                        .min_w(px(0.0))
                                                                                        .flex_col()
                                                                                        .gap(px(1.0))
                                                                                        .child(
                                                                                            text(model)
                                                                                                .truncate()
                                                                                                .text_size(px(theme::font_detail()))
                                                                                                .text_color(theme::foreground),
                                                                                        )
                                                                                        .children(
                                                                                            (!detail.is_empty()).then(|| {
                                                                                                text(detail)
                                                                                                    .truncate()
                                                                                                    .text_size(px(theme::font_micro()))
                                                                                                    .text_color(theme::text_muted)
                                                                                            }),
                                                                                        ),
                                                                                )
                                                                                .child(when(
                                                                                    move || selected,
                                                                                    || {
                                                                                        svg(icon!("check"))
                                                                                            .size(px(theme::ICON_MD))
                                                                                            .flex_shrink_0()
                                                                                            .text_color(theme::foreground)
                                                                                    },
                                                                                ))
                                                                        }),
                                                                    )
                                                                }
                                                            }))
                                                    },
                                                ),
                                            )
                                            })
                                        },
                                    ))
                                    .child(when(
                                        move || filtered.with(Vec::is_empty),
                                        move || {
                                            text(move || {
                                                if busy.get() {
                                                    copy::text("Loading…", "正在加载…", "正在載入…")
                                                } else {
                                                    copy::text(
                                                        "No matching choices",
                                                        "没有匹配选项",
                                                        "沒有符合的選項",
                                                    )
                                                }
                                            })
                                            .p(px(theme::SPACING_SM))
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::text_muted)
                                        },
                                    ))
                            }
                        }))
                        .child(when(
                            move || panel.get() == RuntimePanel::Reasoning,
                            move || {
                                choice_section(
                                    reasoning,
                                    busy,
                                    host.on_choose_reasoning.clone(),
                                )
                            },
                        ))
                        .child(when(
                            move || panel.get() == RuntimePanel::Mode,
                            move || {
                                choice_section(
                                    modes,
                                    busy,
                                    host.on_choose_mode.clone(),
                                )
                            },
                        ))
                        .child(when(
                            move || panel.get() == RuntimePanel::Options,
                            move || {
                                feature_section(
                                    features,
                                    busy,
                                    host.on_choose_feature.clone(),
                                )
                            },
                        )),
                ),
            ),
    )
}

fn choice_section(
    choices: Signal<Vec<RuntimeChoiceView>>,
    busy: Signal<bool>,
    on_choose: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .gap(px(theme::SPACING_SM))
        .child(each(
            move || choices.get(),
            |choice| choice.value.clone(),
            move |choice, _| {
                let value = choice.with(|choice| choice.value.clone());
                let on_choose = on_choose.clone();
                surface::choice_pill(
                    move || choice.with(|choice| choice.label.clone()),
                    move || choice.with(|choice| choice.selected),
                    move || {
                        on_choose(&value);
                    },
                )
                .disabled(move || busy.get())
            },
        ))
}

fn feature_section(
    features: Signal<Vec<RuntimeFeatureView>>,
    busy: Signal<bool>,
    on_choose: ChooseFeature,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_col()
        .gap(px(theme::SPACING_LG))
        .child(each(
            move || features.get(),
            |feature| feature.id.clone(),
            move |feature, _| {
                let on_choose = on_choose.clone();
                view()
                    .w_full()
                    .gap(px(theme::SPACING_SM))
                    .child(
                        view()
                            .w_full()
                            .px(px(theme::SPACING_XS))
                            .gap(px(2.0))
                            .child(
                                text(move || feature.with(|feature| feature.label.clone()))
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                            )
                            .child(when(
                                move || feature.with(|feature| !feature.detail.is_empty()),
                                move || {
                                    text(move || feature.with(|feature| feature.detail.clone()))
                                        .text_size(px(theme::font_micro()))
                                        .line_height(theme::line_height_for(theme::font_micro()))
                                        .text_color(theme::text_muted)
                                },
                            )),
                    )
                    .child(dynamic(move || {
                        let snapshot = feature.get();
                        let mut choices =
                            vec![(None, copy::text("Default", "默认", "預設").to_owned())];
                        if snapshot.toggle {
                            choices.extend([
                                (
                                    Some("true".to_owned()),
                                    copy::text("On", "开", "開").to_owned(),
                                ),
                                (
                                    Some("false".to_owned()),
                                    copy::text("Off", "关", "關").to_owned(),
                                ),
                            ]);
                        } else {
                            choices.extend(
                                snapshot
                                    .values
                                    .into_iter()
                                    .map(|value| (Some(value.value), value.label)),
                            );
                        }
                        view()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(theme::SPACING_SM))
                            .children(choices.into_iter().map(|(value, label)| {
                                let selected = value == snapshot.explicit_value;
                                let id = snapshot.id.clone();
                                let on_choose = on_choose.clone();
                                surface::choice_pill(
                                    move || label.clone(),
                                    move || selected,
                                    move || {
                                        on_choose(&id, value.as_deref());
                                    },
                                )
                                .disabled(move || busy.get())
                            }))
                    }))
            },
        ))
}

/// What floats over the workspace's three pages: the menu a held row raises
/// and the sheets its commands lead to. One set serves every page, so a
/// session's commands read the same from its row and from its own header.
#[derive(Clone, Copy)]
struct Overlays {
    menu: Signal<Option<Menu>>,
    /// Whether the session the host's `session_actions` names is being
    /// renamed.
    rename: Signal<bool>,
    /// The held send being moved to another hour.
    reschedule: Signal<Option<(String, u64)>>,
    /// Bot whose direct-topics switcher/management sheet is open.
    bot_topics: Signal<Option<String>>,
    /// Whether the current-turn activity detail sheet for the active Bot is open.
    bot_turn_activity_open: Signal<bool>,
    /// Bot direct topic `(bot_id, session_id)` currently being renamed.
    bot_topic_rename: Signal<Option<(String, String)>>,
    /// Draft title for the Bot direct-topic rename sheet.
    bot_topic_rename_draft: Signal<String>,
    /// Bot group room `room_id` currently being renamed from sidebar context menu.
    bot_room_rename: Signal<Option<String>>,
    /// Draft title for the Bot group room rename sheet.
    bot_room_rename_draft: Signal<String>,
    /// Whether the "New Bot group" creation sheet is open.
    bot_group_create_open: Signal<bool>,
    /// Draft name for the "New Bot group" creation sheet.
    bot_group_create_draft: Signal<String>,
    /// Custom Bot group `group_id` currently being renamed.
    bot_group_rename: Signal<Option<String>>,
    /// Draft name for renaming a custom Bot group.
    bot_group_rename_draft: Signal<String>,
    /// Custom Bot group `group_id` whose Bot membership sheet is open.
    bot_group_members: Signal<Option<String>>,
    /// Bot `bot_id` whose "Move to group" picker sheet is open.
    bot_assign_group: Signal<Option<String>>,
    /// Bot `bot_id` whose custom short tag is being edited.
    bot_tag_edit: Signal<Option<String>>,
    /// Draft text for editing a Bot's short custom tag.
    bot_tag_draft: Signal<String>,
}

/// The sheets a folder's or a group's menu leads to.
#[derive(Clone, Copy)]
struct SectionSheets {
    /// The folder or group being renamed, and the name being written for it.
    rename_folder: Signal<Option<String>>,
    rename_group: Signal<Option<String>>,
    name: Signal<String>,
    /// The folder whose archive window is being chosen.
    archive: Signal<Option<String>>,
    /// The group whose members are being edited, and the ones ticked so far.
    members: Signal<Option<String>>,
    members_selected: Signal<Vec<String>>,
}

/// Asks before a command that cannot be taken back, then runs it.
///
/// The drawer's destructive commands all leave the same way: a native alert
/// that names what goes away, and the command only when its own button was
/// pressed. A long press followed by a tap is one slip away from losing a
/// session, so nothing here runs on a single tap.
fn confirm_destructive(
    title: &'static str,
    description: impl Into<SharedString> + 'static,
    action_id: &'static str,
    action_label: &'static str,
    run: impl FnOnce() + 'static,
) {
    // Under an owner of its own. The menu closes the instant its entry is
    // pressed, and a task spawned under that entry's owner is cancelled with
    // it — before its first poll, so the alert never appeared and the command
    // never ran. This is the same reason the drawer's service calls detach.
    Owner::detached().run(move || {
        spawn(async move {
            let answer = nsh_base::alert_dialog()
                .title(title)
                .description(description)
                .cancel("cancel", copy::text("Cancel", "取消", "取消"))
                .destructive(action_id, action_label)
                .show()
                .await;
            if matches!(answer, Ok(answer) if answer.action.as_deref() == Some(action_id)) {
                run();
            }
        });
    });
}

/// The commands of one session, as its row and its own header both raise
/// them. `lead` goes first: what only the place that raised the menu offers.
fn session_menu(
    host: &SessionHost,
    overlays: Overlays,
    id: &str,
    title: &str,
    place: (f32, MenuSide),
    lead: Vec<MenuEntry>,
) -> Menu {
    // The service's own commands (rename, move, archive, delete) act on the
    // session named here.
    (host.on_session_menu)(id, title);
    let listed =
        |list: Signal<Vec<String>>| list.with_untracked(|list| list.iter().any(|item| item == id));
    let pinned = listed(host.pinned);
    let auto_continue = listed(host.auto_continue_sessions);
    let paused = listed(host.auto_continue_paused);
    let send = host
        .scheduled_sends
        .with_untracked(|sends| sends.iter().find(|send| send.session_id == id).cloned());
    let summary = host
        .sessions
        .with_untracked(|sessions| sessions.iter().find(|session| session.id == id).cloned());
    let sections = host.sidebar_sections.get_untracked();
    // A session belongs to at most one group, so leaving it and joining one
    // are the two halves of one question.
    let group = sections
        .iter()
        .find(|section| {
            section.kind == SidebarSectionKind::Group
                && section.session_ids.iter().any(|member| member == id)
        })
        .cloned();
    // Groups the session could join: the same project and worktree, since a
    // group is a pane layout over one checkout.
    let joinable = summary.as_ref().map_or_else(Vec::new, |session| {
        sections
            .iter()
            .filter(|section| {
                section.kind == SidebarSectionKind::Group
                    && section.project_id.as_deref() == Some(session.project_id.as_str())
                    && section.workspace_id.as_deref() == Some(session.workspace_id.as_str())
                    && !section.session_ids.iter().any(|member| member == id)
            })
            .cloned()
            .collect()
    });
    let id = id.to_owned();
    // A command that needs no sheet lets go of the session once it ran.
    let done = host.on_close_session_actions.clone();

    let mut menu = Menu::at(place.0).side(place.1).on_dismiss({
        let done = done.clone();
        move || done()
    });
    for entry in lead {
        menu = menu.entry(entry);
    }
    menu = menu
        .entry(MenuEntry::new(
            icon!("pencil"),
            copy::text("Rename", "重命名", "重新命名"),
            move || overlays.rename.set(true),
        ))
        .entry(MenuEntry::new(
            icon!("pin"),
            if pinned {
                copy::text("Unpin", "取消置顶", "取消置頂")
            } else {
                copy::text("Pin", "置顶", "置頂")
            },
            {
                let toggle = host.on_toggle_pin.clone();
                let done = done.clone();
                let id = id.clone();
                move || {
                    toggle(&id);
                    done();
                }
            },
        ))
        .entry(MenuEntry::new(
            icon!("git-branch"),
            copy::text("Fork session", "分叉会话", "分支會話"),
            {
                let fork = host.on_fork_sessions.clone();
                let done = done.clone();
                let id = id.clone();
                move || {
                    fork(std::slice::from_ref(&id));
                    done();
                }
            },
        ))
        .entry(MenuEntry::new(
            icon!("zap"),
            if auto_continue {
                copy::text("Disable auto continue", "关闭自动继续", "關閉自動繼續")
            } else {
                copy::text("Auto continue", "自动继续", "自動繼續")
            },
            {
                let toggle = host.on_set_session_auto_continue.clone();
                let done = done.clone();
                let id = id.clone();
                move || {
                    toggle(&id, !auto_continue);
                    done();
                }
            },
        ))
        .entry_if(paused, || {
            let resume = host.on_resume_auto_continue.clone();
            let done = done.clone();
            let id = id.clone();
            MenuEntry::new(
                icon!("rotate-ccw"),
                copy::text("Resume auto continue", "恢复自动继续", "恢復自動繼續"),
                move || {
                    resume(&id);
                    done();
                },
            )
        });
    if let Some(send) = send {
        let cancel = host.on_cancel_scheduled_send.clone();
        let done = done.clone();
        let later = (send.session_id.clone(), send.message_id);
        menu = menu
            .entry(MenuEntry::new(
                icon!("clock"),
                copy::text("Send later instead", "改期发送", "改期傳送"),
                {
                    let done = done.clone();
                    move || {
                        // The sheet carries the send it moves.
                        overlays.reschedule.set(Some(later.clone()));
                        done();
                    }
                },
            ))
            .entry(
                MenuEntry::new(
                    icon!("x"),
                    copy::text("Cancel scheduled send", "取消定时发送", "取消定時傳送"),
                    move || {
                        cancel(&send.session_id, send.message_id);
                        done();
                    },
                )
                .danger(),
            );
    }
    if let Some(group) = group {
        let set_members = host.on_set_group_members.clone();
        let done = done.clone();
        let id = id.clone();
        menu = menu.entry(MenuEntry::new(
            icon!("layers"),
            copy::text("Remove from session group", "移出会话组", "移出會話組"),
            move || {
                let members = group
                    .session_ids
                    .iter()
                    .filter(|member| **member != id)
                    .cloned()
                    .collect::<Vec<_>>();
                set_members(&group.id, &members);
                done();
            },
        ));
    }
    for group in joinable {
        let set_members = host.on_set_group_members.clone();
        let done = done.clone();
        let id = id.clone();
        menu = menu.entry(MenuEntry::new(
            icon!("layers"),
            add_to_group_label(&group.name),
            move || {
                let mut members = group.session_ids.clone();
                members.push(id.clone());
                set_members(&group.id, &members);
                done();
            },
        ));
    }
    menu = menu.entry(MenuEntry::new(
        icon!("folder"),
        copy::text("Move to folder", "移动到文件夹", "移動到資料夾"),
        {
            let open = host.on_open_move.clone();
            let done = done.clone();
            move || {
                // The sheet takes the session with it.
                open();
                done();
            }
        },
    ));
    menu.entry(MenuEntry::new(
        icon!("package"),
        copy::text("Archive", "归档", "封存"),
        {
            let archive = host.on_archive_session.clone();
            move || archive()
        },
    ))
    .entry(
        MenuEntry::new(
            icon!("trash-2"),
            copy::text("Delete", "删除", "刪除"),
            {
                let delete = host.on_delete_session.clone();
                let title = title.to_owned();
                move || {
                    let delete = delete.clone();
                    let title = title.clone();
                    confirm_destructive(
                        copy::text("Delete this session?", "删除该会话？", "刪除該工作階段？"),
                        format!(
                            "“{title}” {}",
                            copy::text(
                                "and its timeline leave the workbench. The files it changed stay on disk.",
                                "及其时间线会一并移出工作台，它改动的文件会保留在磁盘上。",
                                "及其時間軸會一併移出工作台，它改動的檔案會保留在磁碟上。",
                            )
                        ),
                        "delete",
                        copy::text("Delete", "删除", "刪除"),
                        move || delete(),
                    );
                }
            },
        )
        .danger(),
    )
}

/// The commands of a project or of one of its worktrees.
fn scope_menu(
    host: &SessionHost,
    row: &SidebarRowView,
    anchor: f32,
    on_new_session: Rc<dyn Fn(&SidebarRowView)>,
) -> Menu {
    let project = row.kind == SidebarRowKind::Project;
    let menu = Menu::at(anchor)
        .entry(MenuEntry::new(
            icon!("plus"),
            copy::text("New session", "新建会话", "新增工作階段"),
            {
                let row = row.clone();
                move || on_new_session(&row)
            },
        ))
        .entry(MenuEntry::new(
            icon!("folder-plus"),
            copy::text("New folder", "新建文件夹", "新增資料夾"),
            {
                let create = host.sidebar.on_new_folder.clone();
                let row = row.clone();
                move || create(&row)
            },
        ));
    if !project {
        return menu;
    }
    let sessions = host.sessions;
    menu.entry(MenuEntry::new(
        icon!("git-branch"),
        if row.project_starts_in_worktree {
            copy::text(
                "Start sessions in the checkout",
                "默认在当前检出中开始",
                "預設在目前檢出中開始",
            )
        } else {
            copy::text(
                "Start sessions in a new worktree",
                "默认在新建 Worktree 中开始",
                "預設在新建 Worktree 中開始",
            )
        },
        {
            let toggle = host.on_toggle_project_new_session_location.clone();
            let id = row.id.clone();
            move || toggle(&id)
        },
    ))
    .entry(
        MenuEntry::new(
            icon!("trash-2"),
            copy::text("Remove project", "移除项目", "移除專案"),
            {
                let remove = host.on_remove_project.clone();
                let project_id = row.id.clone();
                move || {
                    let count = sessions.with_untracked(|sessions| {
                        sessions
                            .iter()
                            .filter(|session| session.project_id == project_id)
                            .count()
                    });
                    let remove = remove.clone();
                    let project_id = project_id.clone();
                    confirm_destructive(
                        copy::text("Remove this project?", "移除该项目？", "移除該專案？"),
                        format!(
                            "{} {}",
                            count,
                            copy::text(
                                "sessions leave the workbench with it. Nothing on disk is deleted.",
                                "个会话会一并移出工作台，磁盘上的文件不会被删除。",
                                "個工作階段會一併移出工作台，磁碟上的檔案不會被刪除。",
                            )
                        ),
                        "remove",
                        copy::text("Remove", "移除", "移除"),
                        move || remove(&project_id),
                    );
                }
            },
        )
        .danger(),
    )
}

/// The commands of a folder.
fn folder_menu(
    host: &SessionHost,
    row: &SidebarRowView,
    anchor: f32,
    sheets: SectionSheets,
    on_new_session: Rc<dyn Fn(&SidebarRowView)>,
) -> Menu {
    let id = row.id.clone();
    let section = host.sidebar_sections.with_untracked(|sections| {
        sections
            .iter()
            .find(|section| section.kind == SidebarSectionKind::Folder && section.id == id)
            .cloned()
    });
    let days = section
        .as_ref()
        .and_then(|section| section.auto_archive_after_days);
    let has_project_scope = section
        .as_ref()
        .is_some_and(|section| section.project_id.is_some())
        || row.project_id.is_some();
    let mut menu = Menu::at(anchor)
        .entry(MenuEntry::new(
            icon!("message-square"),
            new_chat_in_folder_label(&row.title),
            {
                let row = row.clone();
                move || on_new_session(&row)
            },
        ))
        .entry(MenuEntry::new(
            icon!("pencil"),
            copy::text("Rename", "重命名", "重新命名"),
            {
                let id = id.clone();
                let title = row.title.clone();
                move || {
                    sheets.name.set(title.clone());
                    sheets.rename_folder.set(Some(id.clone()));
                }
            },
        ))
        .entry(MenuEntry::new(
            icon!("folder-plus"),
            copy::text("New folder", "新建文件夹", "新增資料夾"),
            {
                let open = host.on_open_subfolder.clone();
                let id = id.clone();
                move || open(&id)
            },
        ))
        .entry(MenuEntry::new(
            icon!("clock"),
            format!(
                "{} · {}",
                copy::text("Scheduled archive", "定时归档", "定時封存"),
                folder_archive_label(days)
            ),
            {
                let id = id.clone();
                move || sheets.archive.set(Some(id.clone()))
            },
        ));
    if has_project_scope {
        let archive = host.on_archive_folder.clone();
        let archive_id = id.clone();
        menu = menu.entry(MenuEntry::new(
            icon!("package"),
            copy::text("Archive folder", "归档文件夹", "封存資料夾"),
            move || archive(&archive_id),
        ));
    }
    menu.entry(
        MenuEntry::new(
            icon!("trash-2"),
            copy::text("Delete", "删除", "刪除"),
            {
                let delete = host.on_delete_folder.clone();
                let title = row.title.clone();
                move || {
                    let delete = delete.clone();
                    let title = title.clone();
                    let id = id.clone();
                    confirm_destructive(
                        copy::text("Delete this folder?", "删除该文件夹？", "刪除該資料夾？"),
                        format!(
                            "“{title}” {}",
                            copy::text(
                                "and the folders inside it leave the drawer. Its sessions move up one level; nothing on disk is deleted.",
                                "及其中的文件夹会移出侧边栏，其中的会话会上移一级；磁盘上的文件不会被删除。",
                                "及其中的資料夾會移出側邊欄，其中的工作階段會上移一級；磁碟上的檔案不會被刪除。",
                            )
                        ),
                        "delete",
                        copy::text("Delete", "删除", "刪除"),
                        move || delete(&id),
                    );
                }
            },
        )
        .danger(),
    )
}

/// The commands of a session group.
fn group_menu(
    host: &SessionHost,
    row: &SidebarRowView,
    anchor: f32,
    sheets: SectionSheets,
    on_new_session: Rc<dyn Fn(&SidebarRowView)>,
) -> Menu {
    let id = row.id.clone();
    let section = host.sidebar_sections.with_untracked(|sections| {
        sections
            .iter()
            .find(|section| section.kind == SidebarSectionKind::Group && section.id == id)
            .cloned()
    });
    let pinned = section.as_ref().is_some_and(|section| section.pinned);
    let auto_continue = section
        .as_ref()
        .is_some_and(|section| section.auto_continue);
    let members = section
        .map(|section| section.session_ids)
        .unwrap_or_default();
    Menu::at(anchor)
        .entry(MenuEntry::new(
            icon!("message-square"),
            new_chat_in_group_label(&row.title),
            {
                let row = row.clone();
                move || on_new_session(&row)
            },
        ))
        .entry(MenuEntry::new(
            icon!("pencil"),
            copy::text("Rename", "重命名", "重新命名"),
            {
                let id = id.clone();
                let title = row.title.clone();
                move || {
                    sheets.name.set(title.clone());
                    sheets.rename_group.set(Some(id.clone()));
                }
            },
        ))
        .entry(MenuEntry::new(
            icon!("pin"),
            if pinned {
                copy::text("Unpin", "取消置顶", "取消置頂")
            } else {
                copy::text("Pin", "置顶", "置頂")
            },
            {
                let pin = host.on_set_group_pinned.clone();
                let id = id.clone();
                move || pin(&id, !pinned)
            },
        ))
        .entry(MenuEntry::new(
            icon!("zap"),
            if auto_continue {
                copy::text("Disable auto continue", "关闭自动继续", "關閉自動繼續")
            } else {
                copy::text("Auto continue", "自动继续", "自動繼續")
            },
            {
                let toggle = host.on_set_group_auto_continue.clone();
                let id = id.clone();
                move || toggle(&id, !auto_continue)
            },
        ))
        .entry(MenuEntry::new(
            icon!("user"),
            copy::text("Edit members", "编辑成员", "編輯成員"),
            {
                let id = id.clone();
                move || {
                    sheets.members_selected.set(members.clone());
                    sheets.members.set(Some(id.clone()));
                }
            },
        ))
        .entry(MenuEntry::new(
            icon!("package"),
            copy::text(
                "Archive group and its sessions",
                "归档会话组及其会话",
                "封存會話組及其會話",
            ),
            {
                let archive = host.on_archive_group.clone();
                let archive_id = id.clone();
                move || archive(&archive_id)
            },
        ))
        .entry(
            MenuEntry::new(
                icon!("layers"),
                copy::text("Dissolve group", "解散分组", "解散群組"),
                {
                    let dissolve = host.on_delete_group.clone();
                    let title = row.title.clone();
                    move || {
                        let dissolve = dissolve.clone();
                        let title = title.clone();
                        let id = id.clone();
                        confirm_destructive(
                            copy::text("Dissolve this group?", "解散该分组？", "解散該群組？"),
                            format!(
                                "“{title}” {}",
                                copy::text(
                                    "goes away and its sessions return to the drawer on their own.",
                                    "会被移除，其中的会话会各自回到侧边栏。",
                                    "會被移除，其中的工作階段會各自回到側邊欄。",
                                )
                            ),
                            "dissolve",
                            copy::text("Dissolve", "解散", "解散"),
                            move || dissolve(&id),
                        );
                    }
                },
            )
            .danger(),
        )
}

/// A sheet that asks for one name: the field, and the action that takes it.
#[allow(clippy::too_many_arguments)]
fn name_sheet(
    open: impl Fn() -> bool + 'static,
    title: &'static str,
    placeholder: &'static str,
    name: Signal<String>,
    action_label: &'static str,
    busy: impl Fn() -> bool + 'static,
    on_submit: impl Fn() + 'static,
    on_close: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_header};
    bottom_sheet(
        open,
        on_close.clone(),
        view()
            .w_full()
            .child(sheet_header(title, move || {
                dismiss_keyboard();
                on_close();
            }))
            .child(
                sheet_body()
                    .child(field::text_field_well(name, placeholder))
                    .child(
                        action::solid(action_label, move || {
                            dismiss_keyboard();
                            on_submit();
                        })
                        .w_full()
                        .disabled(move || busy() || name.with(|name| name.trim().is_empty())),
                    ),
            ),
    )
}

/// Renames the session the host's `session_actions` names.
fn rename_session_sheet(host: &SessionHost, open: Signal<bool>) -> impl IntoElement + use<> {
    let actions = host.session_actions;
    let busy = host.session_busy;
    let rename = host.on_rename_session.clone();
    let close = host.on_close_session_actions.clone();
    // The service lets go of the session once it carries its new name.
    effect(move || {
        if actions.get().is_none() {
            open.set(false);
        }
    });
    name_sheet(
        move || open.get(),
        copy::text("Rename session", "重命名会话", "重新命名工作階段"),
        copy::text("Session title", "会话标题", "工作階段標題"),
        host.session_rename,
        copy::text("Save", "保存", "儲存"),
        move || busy.get(),
        move || rename(),
        move || {
            if open.get_untracked() {
                open.set(false);
                close();
            }
        },
    )
}

/// Renames the Bot direct side topic stored in `overlays.bot_topic_rename`.
fn rename_bot_topic_sheet(host: &SessionHost, overlays: Overlays) -> impl IntoElement + use<> {
    let busy = host.bot.chat.busy;
    let on_rename_topic = host.bot.chat.on_rename_topic.clone();
    name_sheet(
        move || overlays.bot_topic_rename.with(Option::is_some),
        copy::text("Rename topic", "重命名旁聊", "重新命名旁聊"),
        copy::text("Topic title", "旁聊标题", "旁聊標題"),
        overlays.bot_topic_rename_draft,
        copy::text("Save", "保存", "儲存"),
        move || busy.get(),
        move || {
            let Some((bot_id, session_id)) = overlays.bot_topic_rename.get_untracked() else {
                return;
            };
            let title = overlays
                .bot_topic_rename_draft
                .with_untracked(|draft| draft.trim().to_owned());
            if title.is_empty() {
                return;
            }
            overlays.bot_topic_rename.set(None);
            on_rename_topic(&bot_id, &session_id, &title);
        },
        move || {
            overlays.bot_topic_rename.set(None);
        },
    )
}

/// Renames the Bot group room stored in `overlays.bot_room_rename`.
fn rename_bot_room_sheet(host: &SessionHost, overlays: Overlays) -> impl IntoElement + use<> {
    let busy = host.bot.room.sending;
    let on_rename_room = host.bot.room.on_rename.clone();
    name_sheet(
        move || overlays.bot_room_rename.with(Option::is_some),
        copy::text("Rename group chat", "重命名群聊", "重新命名群聊"),
        copy::text("Group name", "群聊名称", "群聊名稱"),
        overlays.bot_room_rename_draft,
        copy::text("Save", "保存", "儲存"),
        move || busy.get(),
        move || {
            let Some(room_id) = overlays.bot_room_rename.get_untracked() else {
                return;
            };
            let title = overlays
                .bot_room_rename_draft
                .with_untracked(|draft| draft.trim().to_owned());
            if title.is_empty() {
                return;
            }
            overlays.bot_room_rename.set(None);
            on_rename_room(&room_id, &title);
        },
        move || {
            overlays.bot_room_rename.set(None);
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn bot_group_name_sheet(
    sheet_test_id: &'static str,
    input_test_id: &'static str,
    submit_test_id: &'static str,
    open: impl Fn() -> bool + 'static,
    title: &'static str,
    placeholder: &'static str,
    name: Signal<String>,
    action_label: &'static str,
    on_submit: impl Fn() + 'static,
    on_close: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_header};
    bottom_sheet(
        open,
        on_close.clone(),
        view()
            .test_id(sheet_test_id)
            .w_full()
            .child(sheet_header(title, move || {
                dismiss_keyboard();
                on_close();
            }))
            .child(
                sheet_body()
                    .child(field::text_field_well(name, placeholder).test_id(input_test_id))
                    .child(
                        action::solid(action_label, move || {
                            dismiss_keyboard();
                            on_submit();
                        })
                        .test_id(submit_test_id)
                        .w_full()
                        .disabled(move || name.with(|draft| draft.trim().is_empty())),
                    ),
            ),
    )
}

/// Creates a new custom Bot sidebar group from `overlays.bot_group_create_open`.
fn create_bot_group_sheet(host: &SessionHost, overlays: Overlays) -> impl IntoElement + use<> {
    let on_create = host.bot.on_create_bot_group.clone();
    bot_group_name_sheet(
        "mobile-bot-group-create-sheet",
        "mobile-bot-group-create-input",
        "mobile-bot-group-create-submit",
        move || overlays.bot_group_create_open.get(),
        copy::text("New Bot group", "新建 Bot 分组", "新增 Bot 分組"),
        copy::text("Group name", "分组名称", "分組名稱"),
        overlays.bot_group_create_draft,
        copy::text("Create", "创建", "建立"),
        move || {
            let name = overlays
                .bot_group_create_draft
                .with_untracked(|draft| draft.trim().to_owned());
            if name.is_empty() {
                return;
            }
            overlays.bot_group_create_open.set(false);
            overlays.bot_group_create_draft.set(String::new());
            on_create(&name);
        },
        move || {
            overlays.bot_group_create_open.set(false);
        },
    )
}

/// Renames the custom Bot sidebar group stored in `overlays.bot_group_rename`.
fn rename_bot_group_sheet(host: &SessionHost, overlays: Overlays) -> impl IntoElement + use<> {
    let on_rename = host.bot.on_rename_bot_group.clone();
    bot_group_name_sheet(
        "mobile-bot-group-rename-sheet",
        "mobile-bot-group-rename-input",
        "mobile-bot-group-rename-submit",
        move || overlays.bot_group_rename.with(Option::is_some),
        copy::text("Rename group", "重命名分组", "重新命名分組"),
        copy::text("Group name", "分组名称", "分組名稱"),
        overlays.bot_group_rename_draft,
        copy::text("Save", "保存", "儲存"),
        move || {
            let Some(group_id) = overlays.bot_group_rename.get_untracked() else {
                return;
            };
            let name = overlays
                .bot_group_rename_draft
                .with_untracked(|draft| draft.trim().to_owned());
            if name.is_empty() {
                return;
            }
            overlays.bot_group_rename.set(None);
            on_rename(&group_id, &name);
        },
        move || {
            overlays.bot_group_rename.set(None);
        },
    )
}

/// Sets or clears a Bot's short custom display tag (max 24 chars), aligned with
/// Desktop `ui_state.bot_sidebar.bot_tags`.
fn edit_bot_tag_sheet(host: &SessionHost, overlays: Overlays) -> impl IntoElement + use<> {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_header};
    let bots_sig = host.bot.sidebar_bots;
    let on_set_tag = host.bot.on_set_bot_tag.clone();
    let on_clear_tag = host.bot.on_set_bot_tag.clone();
    let close = move || {
        dismiss_keyboard();
        overlays.bot_tag_edit.set(None);
    };
    let has_existing_tag = computed(move || {
        overlays.bot_tag_edit.with(|editing| {
            let Some(bot_id) = editing.as_deref() else {
                return false;
            };
            bots_sig.with(|list| {
                list.iter()
                    .find(|b| b.bot_id == bot_id)
                    .and_then(|b| b.tag.as_deref())
                    .is_some_and(|t| !t.trim().is_empty())
            })
        })
    });

    bottom_sheet(
        move || overlays.bot_tag_edit.with(Option::is_some),
        close,
        view()
            .test_id("mobile-bot-tag-sheet")
            .w_full()
            .child(sheet_header(
                copy::text("Bot tag", "Bot 短标签", "Bot 短標籤"),
                close,
            ))
            .child(
                sheet_body()
                    .child(
                        field::text_field_well(
                            overlays.bot_tag_draft,
                            copy::text(
                                "Short label (e.g. Ops, Frontend)",
                                "短标签（如 研发、运维、产品）",
                                "短標籤（如 研發、維運、產品）",
                            ),
                        )
                        .test_id("mobile-bot-tag-input"),
                    )
                    .child(
                        action::solid(copy::text("Save", "保存", "儲存"), move || {
                            dismiss_keyboard();
                            let Some(bot_id) = overlays.bot_tag_edit.get_untracked() else {
                                return;
                            };
                            let clean: String = overlays
                                .bot_tag_draft
                                .with_untracked(|d| d.trim().chars().take(24).collect());
                            overlays.bot_tag_edit.set(None);
                            if clean.is_empty() {
                                on_set_tag(&bot_id, None);
                            } else {
                                on_set_tag(&bot_id, Some(&clean));
                            }
                        })
                        .test_id("mobile-bot-tag-submit")
                        .w_full(),
                    )
                    .child(when(
                        move || has_existing_tag.get(),
                        move || {
                            let on_clear = on_clear_tag.clone();
                            action::tonal(
                                copy::text("Clear tag", "清除标签", "清除標籤"),
                                move || {
                                    dismiss_keyboard();
                                    let Some(bot_id) = overlays.bot_tag_edit.get_untracked() else {
                                        return;
                                    };
                                    overlays.bot_tag_edit.set(None);
                                    overlays.bot_tag_draft.set(String::new());
                                    on_clear(&bot_id, None);
                                },
                            )
                            .test_id("mobile-bot-tag-clear")
                            .w_full()
                        },
                    )),
            ),
    )
}

/// The three hours a message can be held until, as both the composer's
/// schedule and a held send's new deadline ask them: a deadline is a deadline
/// whichever side of the conversation set it.
fn delay_sheet(
    open: impl Fn() -> bool + 'static,
    on_close: impl Fn() + Clone + 'static,
    on_pick: impl Fn(u64) + Clone + 'static,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header};
    let choices = [
        (
            copy::text("In 5 minutes", "5 分钟后", "5 分鐘後"),
            5 * 60u64,
        ),
        (
            copy::text("In 30 minutes", "30 分钟后", "30 分鐘後"),
            30 * 60u64,
        ),
        (copy::text("In 1 hour", "1 小时后", "1 小時後"), 60 * 60u64),
    ];
    let mut card = sheet_card();
    for (index, (label, seconds)) in choices.into_iter().enumerate() {
        let on_pick = on_pick.clone();
        if index > 0 {
            card = card.child(surface::row_divider());
        }
        card = card.child(surface::row(icon!("clock"), label, move || {
            on_pick(seconds)
        }));
    }
    bottom_sheet(
        open,
        on_close.clone(),
        view()
            .w_full()
            .child(sheet_header(
                copy::text("Send later", "稍后发送", "稍後傳送"),
                on_close,
            ))
            .child(sheet_body().child(card)),
    )
}

/// Moves one held send to a new hour.
fn scheduled_send_sheet(
    open: Signal<Option<(String, u64)>>,
    on_reschedule: RescheduleScheduledAction,
) -> impl IntoElement {
    delay_sheet(
        move || open.with(Option::is_some),
        move || open.set(None),
        move |seconds| {
            let Some((session_id, message_id)) = open.get_untracked() else {
                return;
            };
            open.set(None);
            on_reschedule(&session_id, message_id, seconds);
        },
    )
}

fn move_session_sheet(
    open: Signal<Option<String>>,
    sections: Signal<Vec<SidebarSectionView>>,
    on_move: MoveSessionAction,
    on_close: Action,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header};
    let folders = computed(move || {
        sections.with(|sections| {
            sections
                .iter()
                .filter(|section| section.kind == SidebarSectionKind::Folder)
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    bottom_sheet(
        move || open.with(Option::is_some),
        {
            let on_close = on_close.clone();
            move || on_close()
        },
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.7))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Move to folder", "移动到文件夹", "移動到資料夾"),
                move || on_close(),
            ))
            .child(
                scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                    sheet_body().child(
                        sheet_card()
                            .child({
                                let on_move = on_move.clone();
                                surface::row(
                                    icon!("x"),
                                    copy::text("No folder", "不放入文件夹", "不放入資料夾"),
                                    move || {
                                        if let Some(id) = open.get_untracked() {
                                            on_move(&id, None);
                                        }
                                    },
                                )
                            })
                            .child(each(
                                move || folders.get(),
                                |folder| folder.id.clone(),
                                move |folder, _| {
                                    let on_move = on_move.clone();
                                    view().w_full().child(surface::row_divider()).child(
                                        surface::row(
                                            icon!("folder"),
                                            move || folder.with(|folder| folder.name.clone()),
                                            move || {
                                                if let Some(id) = open.get_untracked() {
                                                    on_move(
                                                        &id,
                                                        Some(&folder.with_untracked(|folder| {
                                                            folder.id.clone()
                                                        })),
                                                    );
                                                }
                                            },
                                        ),
                                    )
                                },
                            )),
                    ),
                ),
            ),
    )
}

fn attachment_preview_sheet(
    preview: Signal<Option<AttachmentItem>>,
    close: Action,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_header};
    let image_ready = move || {
        preview.with(|preview| {
            preview.as_ref().is_some_and(|item| {
                attachment_thumbnail_state(item) == AttachmentThumbnailState::Ready
            })
        })
    };
    let image_hydrating = move || {
        preview.with(|preview| {
            preview.as_ref().is_some_and(|item| {
                attachment_thumbnail_state(item) == AttachmentThumbnailState::Hydrating
            })
        })
    };
    bottom_sheet(
        move || preview.with(Option::is_some),
        {
            let close = close.clone();
            move || close()
        },
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.8))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Attachment", "附件", "附件"),
                move || close(),
            ))
            .child(
                sheet_body()
                    .child(when(image_ready, move || {
                        image(move || {
                            ImageSrc::from(preview.with(|preview| {
                                preview
                                    .as_ref()
                                    .map(|preview| preview.uri.clone())
                                    .unwrap_or_default()
                            }))
                        })
                        .w_full()
                        .max_h(move || px(window().height.0 * 0.56))
                        .rounded(px(theme::RADIUS_GROUP))
                        .object_fit(nsh_core::ResizeMode::Contain)
                    }))
                    .child(when(image_hydrating, move || {
                        view()
                            .w_full()
                            .h(px(180.0))
                            .rounded(px(theme::RADIUS_GROUP))
                            .bg(theme::fill)
                            .items_center()
                            .justify_center()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                svg(icon!("image"))
                                    .size(px(28.0))
                                    .text_color(theme::text_muted),
                            )
                            .child(
                                text(copy::text(
                                    "Loading image…",
                                    "正在加载图片…",
                                    "正在載入圖片…",
                                ))
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted),
                            )
                    }))
                    .child(
                        surface::card().child(
                            view()
                                .w_full()
                                .min_h(px(theme::ROW_HEIGHT))
                                .px(px(surface::ROW_INSET))
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_MD))
                                .child(surface::tile(icon!("paperclip")))
                                .child(
                                    text(move || {
                                        preview.with(|preview| {
                                            preview
                                                .as_ref()
                                                .map(|preview| preview.label.clone())
                                                .unwrap_or_default()
                                        })
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_body()))
                                    .text_color(theme::foreground),
                                ),
                        ),
                    ),
            ),
    )
}

/// The mark a model wears in the picker.
///
/// The model's own brand, from the same table the desktop reads; a model no
/// brand owns falls back to the generic sparkle the desktop uses for one.
fn model_mark_svg(model_id: &str) -> ImageSrc {
    vibex_brands::model_mark(model_id)
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(|| icon!("sparkles"))
}

fn runtime_mark_svg(model_id: &str, agent_id: &str) -> ImageSrc {
    vibex_brands::model_mark(model_id)
        .or_else(|| vibex_brands::agent_mark(agent_id))
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(|| icon!("sparkles"))
}

/// The Agent's own brand mark for the new-session hero, matching the desktop
/// slogan line: resolve by Agent identity first, then fall back to the chosen
/// model's brand mark and finally the generic Agent glyph.
pub(crate) fn agent_mark_svg(agent_id: &str, agent_label: &str, model_id: &str) -> ImageSrc {
    let identity = format!("{agent_id} {agent_label}");
    vibex_brands::agent_mark(&identity)
        .or_else(|| vibex_brands::model_mark(model_id))
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(|| ImageSrc::svg_markup(include_str!("../../../assets/icons/bot.svg")))
}

/// The unified composer trigger for Agent settings, shared between open
/// sessions and the new-session screen.
pub(crate) fn runtime_trigger(
    summary: Signal<Option<RuntimeSummaryView>>,
    disabled: impl Fn() -> bool + 'static,
    on_open: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    compose::runtime_pill(
        move || {
            summary.with(|summary| {
                summary.as_ref().map_or_else(
                    || icon!("sparkles"),
                    |summary| runtime_mark_svg(&summary.model_id, &summary.agent_id),
                )
            })
        },
        move || {
            SharedString::from(summary.with(|summary| {
                summary.as_ref().map_or_else(
                    || copy::text("Model", "模型", "模型").to_owned(),
                    |summary| summary.model.clone(),
                )
            }))
        },
        move || {
            summary.with(|summary| {
                summary
                    .as_ref()
                    .filter(|summary| summary.reasoning_set && !summary.reasoning.is_empty())
                    .map(|summary| SharedString::from(summary.reasoning.clone()))
            })
        },
        move || {
            if summary.with(|summary| summary.as_ref().is_some_and(|summary| !summary.available)) {
                theme::accent_yellow()
            } else {
                theme::foreground()
            }
        },
        on_open,
    )
    .disabled(disabled)
}

/// The mark a source fold wears in the runtime picker.
///
/// Matches desktop and GPUI mobile: an Agent account wears the Agent's own
/// mark, a route group wears the branch glyph, and a provider profile wears
/// its brand mark (resolved from the provider's name, then its first model id)
/// falling back to the database glyph when no brand owns it.
fn source_mark_svg(
    source_key: &str,
    source_label: &str,
    agent_id: &str,
    first_model_id: Option<&str>,
) -> ImageSrc {
    if source_key.starts_with("account:") {
        return ImageSrc::svg_markup(agent_icon(agent_id));
    }
    if source_key.starts_with("route:") {
        return icon!("git-branch");
    }
    [Some(source_label), first_model_id]
        .into_iter()
        .flatten()
        .find_map(|candidate| {
            vibex_brands::model_mark(candidate)
                .and_then(|mark| vibex_brands::mark_bytes(mark.path))
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .map(ImageSrc::svg_markup)
        })
        .unwrap_or_else(|| icon!("database"))
}

/// The mark a session's Agent wears in the drawer.
///
/// The same catalogue the desktop and the terminal read, so an Agent has one
/// logo across every client rather than a default glyph wherever a client
/// forgot to add it. The marks are themed: those drawn in the reader's own
/// colour follow the appearance, and the ones with brand colours keep them.
fn agent_icon(agent: &str) -> &'static str {
    vibex_brands::agent_mark(agent)
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .unwrap_or(include_str!("../../../assets/icons/bot.svg"))
}

/// A quiet action written out in words, with an optional glyph before them.
fn drawer_text_action(
    icon: Option<ImageSrc>,
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .on_press(on_press)
        .h(px(32.0))
        .px(px(theme::SPACING_SM))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_XS))
        .rounded(px(theme::SIDEBAR_ROW_RADIUS))
        .active(|style| style.bg(theme::row_pressed_bg()))
        .disabled_style(|style| style.opacity(0.4))
        .children(icon.into_iter().map(|icon| {
            svg(icon)
                .w(px(14.0))
                .h(px(14.0))
                .text_color(theme::text_secondary)
        }))
        .child(
            text(label)
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_secondary),
        )
}

/// One command of the selection bar: a glyph over the word for it.
fn drawer_batch_action(
    icon: ImageSrc,
    caption: &'static str,
    label: &'static str,
    danger: bool,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    let ink: fn() -> Hsla = if danger {
        theme::accent_red
    } else {
        theme::text_secondary
    };
    button()
        .accessibility_label(label)
        .on_press(on_press)
        .flex_1()
        .min_w(px(0.0))
        .h(px(52.0))
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .rounded(px(theme::SIDEBAR_ROW_RADIUS))
        .active(|style| style.bg(theme::row_pressed_bg()))
        .disabled_style(|style| style.opacity(0.4))
        .child(svg(icon).w(px(20.0)).h(px(20.0)).text_color(ink))
        .child(
            text(caption)
                .max_w(relative(1.0))
                .truncate()
                .text_size(px(theme::font_hint()))
                .text_color(ink),
        )
}

/// What a lifted row shows over the scrim: the mark it leads with, its title,
/// and what trails it in the list.
fn menu_row(row: &SidebarRowView, top: f32) -> menu::MenuRow {
    let mark = row.project_mark.clone().map(|(mark, _)| mark).or_else(|| {
        Some(match row.kind {
            SidebarRowKind::Project => icon!("boxes"),
            SidebarRowKind::Workspace => icon!("git-branch"),
            SidebarRowKind::Folder if row.collapsed => icon!("folder"),
            SidebarRowKind::Folder => icon!("folder-open"),
            SidebarRowKind::Group => icon!("layers"),
            SidebarRowKind::Session | SidebarRowKind::EmptyWorkspace => {
                icon(agent_icon(&row.detail))
            }
        })
    });
    let trailing = if !row.metadata.is_empty() {
        row.metadata.clone()
    } else if row.count > 0 {
        row.count.to_string()
    } else {
        String::new()
    };
    menu::MenuRow {
        key: row.key(),
        top,
        height: theme::sidebar_row_height(),
        mark,
        custom_mark: None,
        title: row.title.clone().into(),
        title_size: if matches!(
            row.kind,
            SidebarRowKind::Session | SidebarRowKind::EmptyWorkspace
        ) {
            theme::font_detail()
        } else {
            theme::font_sidebar_row()
        },
        trailing: trailing.into(),
    }
}

/// How far a tick of the list's edge scrolling moves it, and how often it
/// ticks while a carried row rests near an edge.
const DRAG_SCROLL_STEP: f32 = 8.0;
const DRAG_SCROLL_TICK_MS: u64 = 16;

fn drawer(host: SessionHost, pager: Pager, overlays: Overlays) -> impl IntoElement {
    let menu = overlays.menu;
    // The row a finger is carrying. Raising a row's menu and carrying the
    // row begin with the same hold, so the first travel puts the menu away.
    let drag = signal(None::<tree::DraggedRow>);
    // The nested row a drag has collapsed locally, so its children leave
    // the list at once without waiting for the backend. The row itself is
    // untouched, so the element holding the touch is not rebuilt.
    let drag_collapse = signal(None::<String>);
    // The row being carried belongs to the page rather than to a row: the
    // list rebuilds its rows while a gesture is in flight.
    let shifts = signal(std::collections::HashMap::new());
    // The list's viewport and scroll, so a carried row near an edge keeps
    // the list scrolling under it.
    let list = signal(None::<(f32, f32)>);
    let list_offset = signal(0.0f32);
    let scroll_travel = signal(0.0f32);
    let auto_scroll = signal(0.0f32);
    let list_ref = element_ref();
    {
        effect(move || {
            // One ticker per page: it runs only while a row is carried near
            // an edge, and moves the list a step at a time. The handle is
            // dropped because the ticker is bound to the owner, not to it.
            drop(set_interval(
                std::time::Duration::from_millis(DRAG_SCROLL_TICK_MS),
                move || {
                    if drag.with_untracked(Option::is_none) {
                        return;
                    }
                    let edge = auto_scroll.get_untracked();
                    if edge == 0.0 {
                        return;
                    }
                    let offset = (list_offset.get_untracked() + edge * DRAG_SCROLL_STEP).max(0.0);
                    list_offset.set(offset);
                    scroll_travel.update(|travel| *travel += edge * DRAG_SCROLL_STEP);
                    list_ref.scroll_to_offset(px(offset), false);
                },
            ));
        });
    }
    effect(move || {
        if drag.with(Option::is_some) {
            menu::dismiss(menu);
        }
    });
    let sessions = host.sessions;
    let active = host.active;
    let session_filters = host.sidebar.session_filters;
    let session_sort = host.sidebar.session_sort;
    let filter_open = signal(false);
    let bot_filter_open = signal(false);
    let bot_category = signal(crate::screens::bot_chat::BotSidebarCategory::All);
    let bot_filters = signal(crate::screens::bot_chat::BotSidebarFilters::default());
    let query = signal(String::new());
    let select_mode = signal(false);
    let selected = signal(Vec::<String>::new());
    pager.on_sessions_back(move || {
        if bot_filter_open.get_untracked() {
            bot_filter_open.set(false);
        } else if filter_open.get_untracked() {
            filter_open.set(false);
        } else if !query.with_untracked(String::is_empty) {
            query.set(String::new());
            dismiss_keyboard();
        } else if select_mode.get_untracked() {
            select_mode.set(false);
            selected.set(Vec::new());
        } else {
            return false;
        }
        true
    });
    let locate = signal(None::<String>);
    let sidebar_sections = host.sidebar_sections;
    let sheets = SectionSheets {
        rename_folder: signal(None),
        rename_group: signal(None),
        name: signal(String::new()),
        archive: signal(None),
        members: signal(None),
        members_selected: signal(Vec::new()),
    };
    let group_open = signal(false);
    let group_name = signal(String::new());
    let runtime = host.runtime;
    // A session is written on the conversation page. Asking for one while
    // another is already being written points that one at the place asked
    // for, so the page is turned to it either way.
    let writing = host.new_session_open;
    let to_writing = move || {
        if writing.get_untracked() {
            pager.focus_conversation();
        }
    };
    let on_new_session: Action = {
        let open = host.on_new_session.clone();
        Rc::new(move || {
            open();
            to_writing();
        })
    };
    let new_creation_mode = host.new_creation_mode;
    let on_new_session_in: Rc<dyn Fn(&SidebarRowView)> = {
        let open = host.sidebar.on_new_session.clone();
        Rc::new(move |row| {
            new_creation_mode.set(NewSessionMode::Session);
            open(row);
            to_writing();
        })
    };
    let on_switch_runtime = host.on_switch_runtime.clone();
    let on_open_settings = host.on_open_settings.clone();
    let settings_attention_badge = host.notification_setup.as_ref().map(|n| n.settings_badge);
    let connection = host.connection;
    let rows = computed({
        let rows = host.sidebar.rows.clone();
        move || rows(&query.get())
    });
    let matching = computed({
        let batch_scope = host.sidebar.batch_scope.clone();
        move || {
            let filters = session_filters.get();
            let query = query.get().trim().to_lowercase();
            let matches_query = |session: &SessionSummary| {
                query.is_empty()
                    || [
                        &session.title,
                        &session.project_name,
                        &session.workspace_label,
                        &session.agent,
                    ]
                    .iter()
                    .any(|value| value.to_lowercase().contains(&query))
            };
            if !filters.narrowed() {
                return sessions.with(|sessions| {
                    sessions
                        .iter()
                        .filter(|session| matches_query(session))
                        .map(|session| session.id.clone())
                        .collect::<Vec<_>>()
                });
            }
            let mut ids = Vec::new();
            rows.with(|rows| {
                for row in rows {
                    if row.kind == SidebarRowKind::Session {
                        if !ids.contains(&row.id) {
                            ids.push(row.id.clone());
                        }
                    } else if row.kind == SidebarRowKind::Project && row.collapsed {
                        for id in batch_scope(row) {
                            if !ids.contains(&id) {
                                ids.push(id);
                            }
                        }
                    }
                }
            });
            if !query.is_empty() {
                sessions.with(|sessions| {
                    ids.retain(|id| {
                        sessions
                            .iter()
                            .find(|session| &session.id == id)
                            .is_some_and(matches_query)
                    });
                });
            }
            ids
        }
    });
    effect(move || {
        let _ = session_filters.get();
        if !select_mode.get_untracked() {
            return;
        }
        let visible = matching.get_untracked();
        selected.update(|selected| selected.retain(|id| visible.contains(id)));
    });
    let can_group = computed(move || {
        let ids = selected.get();
        if ids.len() < 2 {
            return false;
        }
        sessions.with(|sessions| {
            let mut members = sessions.iter().filter(|session| ids.contains(&session.id));
            let Some(first) = members.next() else {
                return false;
            };
            members
                .filter(|member| {
                    member.project_id == first.project_id
                        && member.workspace_id == first.workspace_id
                })
                .count()
                + 1
                == ids.len()
        })
    });
    let all_selected = computed(move || {
        matching.with(|matching| {
            !matching.is_empty()
                && selected.with(|selected| matching.iter().all(|id| selected.contains(id)))
        })
    });
    let none_selected = move || selected.with(Vec::is_empty);
    let leave_selection = move || {
        select_mode.set(false);
        selected.set(Vec::new());
    };
    // The commands that act on the whole tree rather than on a row.
    let root_menu: Rc<dyn Fn(f32, MenuSide)> = Rc::new({
        let tree = host.sidebar.clone();
        let new_folder = host.on_open_folder.clone();
        move |anchor, side| {
            dismiss_keyboard();
            let new_folder = new_folder.clone();
            menu.set(Some(
                Menu::at(anchor)
                    .side(side)
                    .entry(MenuEntry::new(
                        icon!("list-checks"),
                        copy::text("Select or reorder", "选择或排序", "選取或排序"),
                        move || select_mode.set(true),
                    ))
                    .entry(MenuEntry::new(
                        icon!("git-branch"),
                        if tree.detailed.get_untracked() {
                            copy::text("Hide worktrees", "隐藏 Worktree 层级", "隱藏 Worktree 層級")
                        } else {
                            copy::text("Show worktrees", "显示 Worktree 层级", "顯示 Worktree 層級")
                        },
                        {
                            let toggle = tree.on_toggle_hierarchy.clone();
                            move || toggle()
                        },
                    ))
                    .entry(MenuEntry::new(
                        icon!("chevrons-down-up"),
                        copy::text(
                            "Collapse or expand projects",
                            "折叠或展开项目",
                            "摺疊或展開專案",
                        ),
                        {
                            let collapse = tree.on_collapse_all.clone();
                            move || collapse()
                        },
                    ))
                    .entry(MenuEntry::new(
                        icon!("folder-plus"),
                        copy::text("New folder", "新建文件夹", "新增資料夾"),
                        move || new_folder(),
                    )),
            ));
        }
    });
    let tree_actions = tree::TreeActions {
        toggle: host.sidebar.on_toggle_row.clone(),
        select: {
            let select = host.on_select.clone();
            let creating = host.new_session_open;
            let stop_creating = host.on_close_new_session.clone();
            let forge_open = host.forge.open;
            let close_forge = host.forge.on_close.clone();
            let management_open = host.management.open;
            let close_management = host.management.on_close.clone();
            let usage_open = host.usage.open;
            let close_usage = host.usage.on_close.clone();
            let workflow_open = host.workflow.open;
            let close_workflow = host.workflow.on_close.clone();
            let close_room = host.bot.room.on_close.clone();
            Rc::new(move |row| {
                // Opening a session puts away any active auxiliary surface.
                if creating.get_untracked() {
                    stop_creating();
                }
                if forge_open.get_untracked() {
                    close_forge();
                }
                if management_open.get_untracked() {
                    close_management();
                }
                if usage_open.get_untracked() {
                    close_usage();
                }
                if workflow_open.get_untracked() {
                    close_workflow();
                }
                close_room();
                select(&row.id)
            })
        },
        menu: {
            let host = host.clone();
            let on_new_session_in = on_new_session_in.clone();
            Rc::new(move |row, anchor| {
                dismiss_keyboard();
                let raised = match row.kind {
                    SidebarRowKind::Session => session_menu(
                        &host,
                        overlays,
                        &row.id,
                        &row.title,
                        (anchor, MenuSide::Leading),
                        Vec::new(),
                    ),
                    SidebarRowKind::Folder => {
                        folder_menu(&host, row, anchor, sheets, on_new_session_in.clone())
                    }
                    SidebarRowKind::Group => {
                        group_menu(&host, row, anchor, sheets, on_new_session_in.clone())
                    }
                    SidebarRowKind::Project | SidebarRowKind::Workspace => {
                        scope_menu(&host, row, anchor, on_new_session_in.clone())
                    }
                    SidebarRowKind::EmptyWorkspace => return,
                };
                // The row is lifted with the menu, so the card stands against
                // the thing it is about rather than beside the finger.
                menu.set(Some(
                    raised
                        .scoped(pager.sessions_scope_bounds())
                        .from_row(menu_row(row, anchor)),
                ));
            })
        },
        move_row: host.sidebar.on_move_row.clone(),
        new_session: on_new_session_in,
        batch_scope: host.sidebar.batch_scope.clone(),
        clear_filters: host.sidebar.on_clear_filters.clone(),
        // A carry whose row was recycled still has to land: the list reports
        // the lifted finger, and the row the drag started on is read from the
        // carry itself rather than from the element that began it.
        end_drag: {
            let rows = host.sidebar.rows.clone();
            let move_row = host.sidebar.on_move_row.clone();
            let toggle = host.sidebar.on_toggle_row.clone();
            Rc::new(move || {
                let Some(dragged) = drag.get_untracked() else {
                    return;
                };
                let delta = dragged.delta + scroll_travel.get_untracked();
                let row = rows(&query.get_untracked())
                    .into_iter()
                    .find(|row| row.key() == dragged.key);
                drag.set(None);
                drag_collapse.set(None);
                auto_scroll.set(0.0);
                scroll_travel.set(0.0);
                let Some(row) = row else {
                    return;
                };
                if matches!(row.kind, SidebarRowKind::Folder | SidebarRowKind::Group)
                    && !row.collapsed
                {
                    toggle(&row);
                }
                move_row(&row, delta);
            })
        },
    };
    view()
        .w_full()
        .h_full()
        .relative()
        .flex_col()
        // The two side pages are one product surface with the conversation
        // between them, so this page takes the same tone as the pages it
        // slides over rather than the dimmed field grouped pages use.
        .bg(theme::block_page_adaptive())
        .test_id("sessions-page")
        .pt_safe_area()
        .pl_safe_area()
        .pr(move || {
            if pager.is_compact() {
                safe_area().right
            } else {
                px(0.0)
            }
        })
        // The page carries the drawer's search field: the keyboard takes its
        // room out of the list rather than pushing the whole page up.
        .pb_keyboard_plus(px(theme::SPACING_SM))
        // The head: the product's own lockup, the tree's own menu, and the
        // way back to the conversation. The page is the phone's home surface,
        // so it wears the whole word at the header's own step rather than a
        // tile and a title; the runtime it is bound to lives in the foot.
        .child(
            view()
                .flex_shrink_0()
                .pl(px(theme::SPACING_LG))
                .pr(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_SM))
                .pb(px(theme::SPACING_SM))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(crate::ui::brand::wordmark_at(theme::font_title())),
                )
                .child(
                    when(
                        move || select_mode.get(),
                        move || {
                            drawer_text_action(
                                None,
                                copy::text("Done", "完成", "完成"),
                                leave_selection,
                            )
                            .into_element()
                        },
                    )
                    .otherwise({
                        let creating = host.new_session_open;
                        let stop_creating = host.on_close_new_session.clone();
                        let repo_hub_enabled = host.forge.feature_enabled;
                        let forge_open = host.forge.open;
                        let on_open_repo_hub = host.forge.on_open.clone();
                        let on_close_repo_hub = host.forge.on_close.clone();
                        let corner_status_tone = host.forge.corner_status_tone;
                        let management_open = host.management.open;
                        let management_updates = host.management.actionable_update_count;
                        let on_open_management = host.management.on_open.clone();
                        let on_close_management = host.management.on_close.clone();
                        let usage_open = host.usage.open;
                        let on_open_usage = host.usage.on_open.clone();
                        let on_close_usage = host.usage.on_close.clone();
                        let workflows_enabled = host.workflow.feature_enabled;
                        let workflow_open = host.workflow.open;
                        let workflow_attention = host.workflow.attention_count;
                        let on_open_workflow = host.workflow.on_open.clone();
                        let on_close_workflow = host.workflow.on_close.clone();
                        move || {
                            let stop_creating_mgmt = stop_creating.clone();
                            let stop_creating_usage = stop_creating.clone();
                            let stop_creating_forge = stop_creating.clone();
                            let stop_creating_workflow = stop_creating.clone();
                            let on_open_management = on_open_management.clone();
                            let on_close_repo_hub_for_mgmt = on_close_repo_hub.clone();
                            let on_close_usage_for_mgmt = on_close_usage.clone();
                            let on_close_workflow_for_mgmt = on_close_workflow.clone();
                            let on_open_usage = on_open_usage.clone();
                            let on_close_repo_hub_for_usage = on_close_repo_hub.clone();
                            let on_close_management_for_usage = on_close_management.clone();
                            let on_close_workflow_for_usage = on_close_workflow.clone();
                            let on_open_repo_hub = on_open_repo_hub.clone();
                            let on_close_management_for_forge = on_close_management.clone();
                            let on_close_usage_for_forge = on_close_usage.clone();
                            let on_close_workflow_for_forge = on_close_workflow.clone();
                            let on_open_workflow = on_open_workflow.clone();
                            let on_close_repo_hub_for_wf = on_close_repo_hub.clone();
                            let on_close_management_for_wf = on_close_management.clone();
                            let on_close_usage_for_wf = on_close_usage.clone();
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    view()
                                        .relative()
                                        .child(
                                            surface::round_button(
                                                icon!("extensions"),
                                                copy::text("Config Center", "配置中心", "配置中心"),
                                                move || {
                                                    dismiss_keyboard();
                                                    if creating.get_untracked() {
                                                        stop_creating_mgmt();
                                                    }
                                                    if forge_open.get_untracked() {
                                                        on_close_repo_hub_for_mgmt();
                                                    }
                                                    if usage_open.get_untracked() {
                                                        on_close_usage_for_mgmt();
                                                    }
                                                    if workflow_open.get_untracked() {
                                                        on_close_workflow_for_mgmt();
                                                    }
                                                    on_open_management();
                                                    pager.focus_conversation();
                                                },
                                            )
                                            .test_id("sessions-header-management"),
                                        )
                                        .child(when(
                                            move || management_updates.get() > 0,
                                            move || {
                                                view()
                                                    .absolute()
                                                    .top(px(2.0))
                                                    .right(px(2.0))
                                                    .size(px(8.0))
                                                    .rounded_full()
                                                    .border_1()
                                                    .border_color(theme::background)
                                                    .bg(theme::accent_success)
                                                    .test_id("sessions-header-management-dot")
                                            },
                                        )),
                                )
                                .child(when(
                                    move || workflows_enabled.get(),
                                    move || {
                                        let on_open_workflow = on_open_workflow.clone();
                                        let stop_creating_workflow = stop_creating_workflow.clone();
                                        let on_close_repo_hub_for_wf =
                                            on_close_repo_hub_for_wf.clone();
                                        let on_close_management_for_wf =
                                            on_close_management_for_wf.clone();
                                        let on_close_usage_for_wf = on_close_usage_for_wf.clone();
                                        view()
                                            .relative()
                                            .child(
                                                surface::round_button(
                                                    icon!("workflow"),
                                                    copy::text("Workflows", "工作流", "工作流"),
                                                    move || {
                                                        dismiss_keyboard();
                                                        if creating.get_untracked() {
                                                            stop_creating_workflow();
                                                        }
                                                        if forge_open.get_untracked() {
                                                            on_close_repo_hub_for_wf();
                                                        }
                                                        if management_open.get_untracked() {
                                                            on_close_management_for_wf();
                                                        }
                                                        if usage_open.get_untracked() {
                                                            on_close_usage_for_wf();
                                                        }
                                                        on_open_workflow();
                                                        pager.focus_conversation();
                                                    },
                                                )
                                                .test_id("sessions-header-workflows"),
                                            )
                                            .child(when(
                                                move || workflow_attention.get() > 0,
                                                move || {
                                                    view()
                                                        .absolute()
                                                        .top(px(2.0))
                                                        .right(px(2.0))
                                                        .size(px(8.0))
                                                        .rounded_full()
                                                        .border_1()
                                                        .border_color(theme::background)
                                                        .bg(theme::accent_yellow)
                                                        .test_id("sessions-header-workflows-dot")
                                                },
                                            ))
                                    },
                                ))
                                .child(when(
                                    move || repo_hub_enabled.get(),
                                    move || {
                                        let on_open_repo_hub = on_open_repo_hub.clone();
                                        let stop_creating_forge = stop_creating_forge.clone();
                                        let on_close_management_for_forge =
                                            on_close_management_for_forge.clone();
                                        let on_close_usage_for_forge =
                                            on_close_usage_for_forge.clone();
                                        let on_close_workflow_for_forge =
                                            on_close_workflow_for_forge.clone();
                                        view()
                                            .relative()
                                            .child(
                                                surface::round_button(
                                                    icon!("git-branch"),
                                                    copy::text("Repo Hub", "仓库中心", "倉庫中心"),
                                                    move || {
                                                        dismiss_keyboard();
                                                        if creating.get_untracked() {
                                                            stop_creating_forge();
                                                        }
                                                        if management_open.get_untracked() {
                                                            on_close_management_for_forge();
                                                        }
                                                        if usage_open.get_untracked() {
                                                            on_close_usage_for_forge();
                                                        }
                                                        if workflow_open.get_untracked() {
                                                            on_close_workflow_for_forge();
                                                        }
                                                        on_open_repo_hub();
                                                        pager.focus_conversation();
                                                    },
                                                )
                                                .test_id("sessions-header-repo-hub"),
                                            )
                                            .child(when(
                                                move || corner_status_tone.with(Option::is_some),
                                                move || {
                                                    view()
                                                        .absolute()
                                                        .top(px(2.0))
                                                        .right(px(2.0))
                                                        .size(px(8.0))
                                                        .rounded_full()
                                                        .border_1()
                                                        .border_color(theme::background)
                                                        .bg(move || {
                                                            corner_status_tone
                                                                .get()
                                                                .map(|t| t.color())
                                                                .unwrap_or_else(theme::accent_red)
                                                        })
                                                        .test_id("sessions-header-repo-hub-dot")
                                                },
                                            ))
                                    },
                                ))
                                .child(
                                    surface::round_button(
                                        icon!("speedometer"),
                                        copy::text("Usage Statistics", "用量统计", "用量統計"),
                                        move || {
                                            dismiss_keyboard();
                                            if creating.get_untracked() {
                                                stop_creating_usage();
                                            }
                                            if forge_open.get_untracked() {
                                                on_close_repo_hub_for_usage();
                                            }
                                            if management_open.get_untracked() {
                                                on_close_management_for_usage();
                                            }
                                            if workflow_open.get_untracked() {
                                                on_close_workflow_for_usage();
                                            }
                                            on_open_usage();
                                            pager.focus_conversation();
                                        },
                                    )
                                    .test_id("sessions-header-usage"),
                                )
                                // In Compact mode the page fills the screen, so
                                // this returns to the conversation; on tablets
                                // it collapses the persistent left sidebar.
                                .child(dynamic(move || {
                                    let compact = pager.is_compact();
                                    surface::round_button(
                                        if compact {
                                            icon!("chevron-right")
                                        } else {
                                            icon!("panel-left")
                                        },
                                        if compact {
                                            copy::text("Back to session", "返回会话", "返回工作階段")
                                        } else {
                                            copy::text("Hide sidebar", "收起侧栏", "收合側欄")
                                        },
                                        move || {
                                            if pager.is_compact_untracked() {
                                                pager.close();
                                            } else {
                                                pager.toggle_sessions();
                                            }
                                        },
                                    )
                                    .into_element()
                                }))
                                .into_element()
                        }
                    }),
                ),
        )
        // Search, always at hand, and the one thing the page is for beside it.
        .child(
            view()
                .flex_shrink_0()
                .px(px(theme::SIDEBAR_LIST_PADDING))
                .py(px(6.0))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    surface::field_pill()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(surface::field_glyph(icon!("search")))
                        .child(
                            field::text_field_bare(
                                query,
                                copy::text("Search sessions", "搜索会话", "搜尋工作階段"),
                            )
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full(),
                        )
                        .child(when(
                            move || !query.with(String::is_empty),
                            move || {
                                surface::field_clear(
                                    copy::text("Clear search", "清除搜索", "清除搜尋"),
                                    move || {
                                        query.set(String::new());
                                        dismiss_keyboard();
                                    },
                                )
                            },
                        )),
                )
                .child({
                    let on_new_session = on_new_session.clone();
                    let forge_open = host.forge.open;
                    let close_forge = host.forge.on_close.clone();
                    let management_open = host.management.open;
                    let close_management = host.management.on_close.clone();
                    let usage_open = host.usage.open;
                    let close_usage = host.usage.on_close.clone();
                    let workflow_open = host.workflow.open;
                    let close_workflow = host.workflow.on_close.clone();
                    let projects_collapsed_sig = host.bot.projects_collapsed;
                    let sidebar_bots_for_create = host.bot.sidebar_bots;
                    let bot_feature_enabled = host.bot.feature_enabled;
                    let new_bot_enabled = host.new_bot.as_ref().map(|b| b.enabled);
                    // A speech bubble taking a plus, not a bare plus: defaults
                    // to New Bot when Projects are collapsed into Full Bot Mode
                    // (and Bots are enabled), or New Session when Projects are
                    // expanded. Both modes remain freely switchable inside the
                    // creation screen.
                    surface::bare_icon_button(
                        icon!("chat-alt-add"),
                        copy::text("New session", "新建会话", "新增工作階段"),
                        move || {
                            if forge_open.get_untracked() {
                                close_forge();
                            }
                            if management_open.get_untracked() {
                                close_management();
                            }
                            if usage_open.get_untracked() {
                                close_usage();
                            }
                            if workflow_open.get_untracked() {
                                close_workflow();
                            }
                            let in_full_bot_mode = projects_collapsed_sig.get_untracked()
                                && (sidebar_bots_for_create
                                    .with_untracked(|list| !list.is_empty())
                                    || bot_feature_enabled.get_untracked());
                            let can_create_bot = bot_feature_enabled.get_untracked()
                                && new_bot_enabled
                                    .is_some_and(|enabled| enabled.get_untracked());
                            new_creation_mode.set(if in_full_bot_mode && can_create_bot {
                                NewSessionMode::Bot
                            } else {
                                NewSessionMode::Session
                            });
                            on_new_session();
                        },
                        theme::ROUND_CONTROL,
                        theme::sidebar_duotone_ink,
                    )
                    .test_id("mobile-sidebar-new-creation")
                }),
        )
        // Persistent Vibex Bots + Projects area:
        // - Default split mode: collapsible horizontal Bots strip above Projects tree
        // - Full Bot mode (when Projects is collapsed & Bots exist): Desktop-inspired
        //   full-height vertical Bots list with Projects docked neatly at the bottom
        .child({
            let sidebar_bots_sig = host.bot.sidebar_bots;
            let sidebar_rooms_sig = host.bot.sidebar_rooms;
            let bot_feature_enabled = host.bot.feature_enabled;
            let bot_overview_loading = host.bot.overview_loading;
            let raw_projects_collapsed = host.bot.projects_collapsed;
            let on_toggle_projects = host.bot.on_toggle_projects_collapsed.clone();
            let has_bots = computed(move || {
                sidebar_bots_sig.with(|items| !items.is_empty())
                    || sidebar_rooms_sig.with(|items| !items.is_empty())
            });
            // Keep Full Bot Mode active immediately on cold start whenever the
            // user left with Projects collapsed and Vibex Bot is enabled —
            // never flash Projects while Bots hydrate or sync.
            let projects_collapsed = computed(move || {
                raw_projects_collapsed.get() && (has_bots.get() || bot_feature_enabled.get())
            });

            let on_select_bot = host.bot.on_select_bot.clone();
            let on_select_room = host.bot.on_select_room.clone();
            let on_close_room = host.bot.room.on_close.clone();
            let creating_for_room = host.new_session_open;
            let stop_creating_for_room = host.on_close_new_session.clone();
            let forge_open_bot = host.forge.open;
            let close_forge_bot = host.forge.on_close.clone();
            let management_open_bot = host.management.open;
            let close_management_bot = host.management.on_close.clone();
            let usage_open_bot = host.usage.open;
            let close_usage_bot = host.usage.on_close.clone();
            let workflow_open_bot = host.workflow.open;
            let close_workflow_bot = host.workflow.on_close.clone();
            let close_aux_pages = Rc::new(move || {
                if forge_open_bot.get_untracked() {
                    close_forge_bot();
                }
                if management_open_bot.get_untracked() {
                    close_management_bot();
                }
                if usage_open_bot.get_untracked() {
                    close_usage_bot();
                }
                if workflow_open_bot.get_untracked() {
                    close_workflow_bot();
                }
            });
            let select_and_close: Rc<dyn Fn(&str)> = {
                let close_aux = close_aux_pages.clone();
                let on_close_room = on_close_room.clone();
                Rc::new(move |bot_id: &str| {
                    close_aux();
                    on_close_room();
                    on_select_bot(bot_id);
                    pager.focus_conversation();
                })
            };
            let select_room_and_close: Rc<dyn Fn(&str)> = {
                let close_aux = close_aux_pages.clone();
                let on_select_room = on_select_room.clone();
                Rc::new(move |room_id: &str| {
                    if creating_for_room.get_untracked() {
                        stop_creating_for_room();
                    }
                    close_aux();
                    on_select_room(room_id);
                    pager.focus_conversation();
                })
            };
            let on_new_room_creation: Action = {
                let on_new_session = on_new_session.clone();
                let close_aux = close_aux_pages.clone();
                Rc::new(move || {
                    close_aux();
                    new_creation_mode.set(NewSessionMode::Group);
                    on_new_session();
                })
            };
            let on_select_topic = host.bot.chat.on_select_topic.clone();
            let select_topic_and_close: crate::screens::bot_chat::BotSelectTopicCallback = {
                let close_aux = close_aux_pages.clone();
                let on_close_room = on_close_room.clone();
                Rc::new(move |bot_id: &str, session_id: &str| {
                    close_aux();
                    on_close_room();
                    on_select_topic(bot_id, session_id);
                    pager.focus_conversation();
                })
            };
            let on_create_topic = host.bot.chat.on_create_topic.clone();
            let create_topic_and_close: crate::screens::bot_chat::BotCreateTopicCallback = {
                let close_aux = close_aux_pages.clone();
                let on_close_room = on_close_room.clone();
                Rc::new(move |bot_id: &str, title: Option<String>| {
                    close_aux();
                    on_close_room();
                    on_create_topic(bot_id, title);
                    pager.focus_conversation();
                })
            };
            let on_long_press_room: crate::screens::bot_room::BotRoomSidebarLongPressCallback = {
                let render_avatar = host.bot.render_avatar.clone();
                let on_select_room = select_room_and_close.clone();
                let room_settings_open = host.bot.room.settings_open;
                let on_delete_room = host.bot.room.on_delete.clone();
                let pinned_keys_sig = host.bot.pinned_keys;
                let on_toggle_pin = host.bot.on_toggle_pin.clone();
                Rc::new(
                    move |row: &crate::screens::bot_room::BotRoomSidebarRowView, anchor_y: f32| {
                        dismiss_keyboard();
                        let room_id = row.room_id.clone();
                        let open_id = room_id.clone();
                        let pin_key = format!("room:{room_id}");
                        let is_pinned = pinned_keys_sig
                            .with_untracked(|keys| keys.iter().any(|k| k == &pin_key));
                        let settings_id = room_id.clone();
                        let rename_id = room_id.clone();
                        let delete_id = room_id.clone();
                        let title = row.title.clone();
                        let rename_title = title.clone();
                        let delete_title = title.clone();
                        let members = row.members.clone();
                        let render_avatar = render_avatar.clone();
                        let on_select = on_select_room.clone();
                        let on_open_settings = on_select_room.clone();
                        let on_delete = on_delete_room.clone();
                        let on_toggle_pin = on_toggle_pin.clone();

                        let raised = menu::MenuRow {
                            key: format!("room:{room_id}"),
                            top: (anchor_y - 28.0).max(safe_area().top.0),
                            height: theme::HEADER_HEIGHT,
                            mark: None,
                            custom_mark: Some(Rc::new(move || {
                                crate::screens::bot_room::render_bot_room_avatar(
                                    &render_avatar,
                                    &members,
                                    30.0,
                                    theme::background_card(),
                                )
                            })),
                            title: title.into(),
                            title_size: theme::font_detail(),
                            trailing: copy::fill(
                                "{count} Bots",
                                "{count} 位 Bot",
                                "{count} 位 Bot",
                                &[("count", row.members.len().to_string())],
                            )
                            .into(),
                        };

                        let menu = Menu::at(anchor_y)
                            .side(MenuSide::Leading)
                            .from_row(raised)
                            .entry(MenuEntry::new(
                                icon!("message-square"),
                                copy::text("Open group chat", "打开群聊", "開啟群聊"),
                                move || on_select(&open_id),
                            ))
                            .entry(MenuEntry::new(
                                icon!("pin"),
                                if is_pinned {
                                    copy::text("Unpin from top", "取消置顶", "取消置頂")
                                } else {
                                    copy::text("Pin to top", "收藏置顶", "收藏置頂")
                                },
                                move || on_toggle_pin(&pin_key),
                            ))
                            .entry(MenuEntry::new(
                                icon!("sliders-horizontal"),
                                copy::text("Group settings", "群聊设置与成员", "群聊設定與成員"),
                                move || {
                                    on_open_settings(&settings_id);
                                    room_settings_open.set(true);
                                },
                            ))
                            .entry(MenuEntry::new(
                                icon!("pencil"),
                                copy::text("Rename group", "重命名群聊", "重新命名群聊"),
                                move || {
                                    overlays.bot_room_rename_draft.set(rename_title.clone());
                                    overlays.bot_room_rename.set(Some(rename_id.clone()));
                                },
                            ))
                            .entry(
                                MenuEntry::new(
                                    icon!("trash-2"),
                                    copy::text("Delete group", "删除群聊", "刪除群聊"),
                                    move || {
                                        let on_delete = on_delete.clone();
                                        let delete_id = delete_id.clone();
                                        crate::screens::bot_room::confirm_delete_bot_room(
                                            delete_title.clone(),
                                            move || on_delete(&delete_id),
                                        );
                                    },
                                )
                                .danger(),
                            );
                        overlays
                            .menu
                            .set(Some(menu.scoped(pager.sessions_scope_bounds())));
                    },
                )
            };
            let armed_menu_key: Rc<dyn Fn() -> Option<String>> = Rc::new(move || {
                overlays.menu.with_untracked(|menu| {
                    menu.as_ref()
                        .and_then(|menu| menu.row.as_ref())
                        .map(|row| row.key.clone())
                })
            });
            let on_dismiss_menu: Rc<dyn Fn()> = Rc::new(move || {
                overlays.menu.set(None);
            });
            let on_long_press_bot: crate::screens::bot_chat::BotSidebarLongPressCallback = {
                let bots_sig = host.bot.sidebar_bots;
                let pinned_keys_sig = host.bot.pinned_keys;
                let on_toggle_pin = host.bot.on_toggle_pin.clone();
                let render_avatar = host.bot.chat.render_avatar.clone();
                let on_select = select_and_close.clone();
                let on_create_topic = create_topic_and_close.clone();
                let on_open_activity = host.bot.chat.on_open_activity.clone();
                let on_toggle_pause = host.bot.chat.on_toggle_pause.clone();
                let on_start_fresh = host.bot.chat.on_start_fresh.clone();
                let on_reorder = host.bot.on_reorder_bot.clone();
                Rc::new(
                    move |row: &crate::screens::bot_chat::BotSidebarRowView, anchor_y: f32| {
                        dismiss_keyboard();
                        let vertical_mode = projects_collapsed.get_untracked();
                        let (index, total) = bots_sig.with_untracked(|list| {
                            let idx = list
                                .iter()
                                .position(|item| item.bot_id == row.bot_id)
                                .unwrap_or(0);
                            (idx, list.len())
                        });
                        let bot_id = row.bot_id.clone();
                        let open_id = bot_id.clone();
                        let pin_key = format!("bot:{bot_id}");
                        let is_pinned = pinned_keys_sig
                            .with_untracked(|keys| keys.iter().any(|k| k == &pin_key));
                        let group_bot_id = bot_id.clone();
                        let tag_bot_id = bot_id.clone();
                        let current_tag = row.tag.clone().unwrap_or_default();
                        let has_tag = !current_tag.trim().is_empty();
                        let topics_id = bot_id.clone();
                        let new_topic_id = bot_id.clone();
                        let detail_id = bot_id.clone();
                        let pause_id = bot_id.clone();
                        let fresh_id = bot_id.clone();
                        let prev_id = bot_id.clone();
                        let next_id = bot_id.clone();
                        let avatar_bot_id = bot_id.clone();
                        let avatar_svg = row.avatar_svg.clone();
                        let render_avatar = render_avatar.clone();
                        let next_paused = !row.is_paused;

                        let on_select = on_select.clone();
                        let on_toggle_pin = on_toggle_pin.clone();
                        let on_create_topic = on_create_topic.clone();
                        let on_open_activity = on_open_activity.clone();
                        let on_toggle_pause = on_toggle_pause.clone();
                        let on_start_fresh = on_start_fresh.clone();
                        let on_reorder_prev = on_reorder.clone();
                        let on_reorder_next = on_reorder.clone();

                        let raised = menu::MenuRow {
                            key: format!("bot:{bot_id}"),
                            top: (anchor_y - 28.0).max(safe_area().top.0),
                            height: theme::HEADER_HEIGHT,
                            mark: None,
                            custom_mark: Some(Rc::new(move || {
                                crate::screens::bot_chat::render_bot_avatar(
                                    &render_avatar,
                                    &avatar_bot_id,
                                    avatar_svg.as_deref(),
                                    30.0,
                                    false,
                                )
                            })),
                            title: row.name.clone().into(),
                            title_size: theme::font_detail(),
                            trailing: row.expression_label.clone().into(),
                        };

                        let is_linked =
                            row.bot_kind == crate::screens::bot_chat::BotSidebarBotKind::Linked;
                        let is_cloud = row.bot_kind
                            == crate::screens::bot_chat::BotSidebarBotKind::CloudAssistant;
                        let menu = if is_linked {
                            Menu::at(anchor_y)
                                .side(MenuSide::Leading)
                                .from_row(raised)
                                .entry(MenuEntry::new(
                                    icon!("message-square"),
                                    copy::text("Open chat", "打开对话", "開啟對話"),
                                    move || on_select(&open_id),
                                ))
                        } else {
                            Menu::at(anchor_y)
                                .side(MenuSide::Leading)
                                .from_row(raised)
                                .entry(MenuEntry::new(
                                    icon!("message-square"),
                                    copy::text("Open chat", "打开对话", "開啟對話"),
                                    move || on_select(&open_id),
                                ))
                                .entry(MenuEntry::new(
                                    icon!("pin"),
                                    if is_pinned {
                                        copy::text("Unpin from top", "取消置顶", "取消置頂")
                                    } else {
                                        copy::text("Pin to top", "收藏置顶", "收藏置頂")
                                    },
                                    move || on_toggle_pin(&pin_key),
                                ))
                                .entry(MenuEntry::new(
                                    icon!("folder"),
                                    copy::text("Move to group", "移动分组", "移動分組"),
                                    move || {
                                        overlays.bot_assign_group.set(Some(group_bot_id.clone()))
                                    },
                                ))
                                .entry(MenuEntry::new(
                                    icon!("hash"),
                                    if has_tag {
                                        copy::text("Edit tag", "编辑标签", "編輯標籤")
                                    } else {
                                        copy::text("Set tag", "设置标签", "設定標籤")
                                    },
                                    move || {
                                        overlays.bot_tag_draft.set(current_tag.clone());
                                        overlays.bot_tag_edit.set(Some(tag_bot_id.clone()));
                                    },
                                ))
                                .entry_if(row.topics_supported, move || {
                                    MenuEntry::new(
                                        icon!("layers"),
                                        copy::text("Direct topics", "话题列表", "話題列表"),
                                        move || overlays.bot_topics.set(Some(topics_id.clone())),
                                    )
                                })
                                .entry_if(row.topics_supported && !is_cloud, move || {
                                    MenuEntry::new(
                                        icon!("plus"),
                                        copy::text("New topic", "新建旁聊", "新增旁聊"),
                                        move || on_create_topic(&new_topic_id, None),
                                    )
                                })
                                .entry(MenuEntry::new(
                                    icon!("activity"),
                                    copy::text("Bot details", "Bot 详情", "Bot 詳情"),
                                    move || {
                                        pager.focus_conversation();
                                        on_open_activity(&detail_id);
                                    },
                                ))
                                .entry(MenuEntry::new(
                                    icon!("pause"),
                                    if row.is_paused {
                                        copy::text("Resume Bot", "恢复 Bot", "恢復 Bot")
                                    } else {
                                        copy::text("Pause Bot", "暂停 Bot", "暫停 Bot")
                                    },
                                    move || on_toggle_pause(&pause_id, next_paused),
                                ))
                                .entry(MenuEntry::new(
                                    icon!("rotate-ccw"),
                                    copy::text("Start fresh", "新开对话", "新開對話"),
                                    move || {
                                        pager.focus_conversation();
                                        on_start_fresh(&fresh_id);
                                    },
                                ))
                                .entry_if(index > 0, move || {
                                    MenuEntry::new(
                                        if vertical_mode {
                                            icon!("chevron-up")
                                        } else {
                                            icon!("chevron-left")
                                        },
                                        if vertical_mode {
                                            copy::text("Move up", "上移", "上移")
                                        } else {
                                            copy::text("Move left", "向左移", "向左移")
                                        },
                                        move || on_reorder_prev(&prev_id, -1),
                                    )
                                })
                                .entry_if(index + 1 < total, move || {
                                    MenuEntry::new(
                                        if vertical_mode {
                                            icon!("chevron-down")
                                        } else {
                                            icon!("chevron-right")
                                        },
                                        if vertical_mode {
                                            copy::text("Move down", "下移", "下移")
                                        } else {
                                            copy::text("Move right", "向右移", "向右移")
                                        },
                                        move || on_reorder_next(&next_id, 1),
                                    )
                                })
                        };
                        overlays
                            .menu
                            .set(Some(menu.scoped(pager.sessions_scope_bounds())));
                    },
                )
            };
            let on_long_press_topic: crate::screens::bot_chat::BotTopicLongPressCallback = {
                let on_select = select_topic_and_close.clone();
                let on_create = create_topic_and_close.clone();
                let on_archive = host.bot.chat.on_archive_topic.clone();
                let on_delete = host.bot.chat.on_delete_topic.clone();
                let sidebar_bots = host.bot.sidebar_bots;
                let chat_banner = host.bot.chat.banner;
                Rc::new(
                    move |topic: &crate::screens::bot_chat::BotDirectTopicView, anchor_y: f32| {
                        dismiss_keyboard();
                        let bot_id = topic.bot_id.clone();
                        let is_cloud = sidebar_bots
                            .with_untracked(|rows| {
                                rows.iter().find(|r| r.bot_id == bot_id).map(|r| {
                                    r.bot_kind
                                        == crate::screens::bot_chat::BotSidebarBotKind::CloudAssistant
                                })
                            })
                            .or_else(|| {
                                chat_banner.with_untracked(|b| {
                                    b.as_ref()
                                        .filter(|v| v.bot_id == bot_id)
                                        .map(|v| v.is_cloud_assistant)
                                })
                            })
                            .unwrap_or(false);
                        let caps = crate::screens::bot_chat::mobile_bot_topic_menu_capabilities(
                            is_cloud,
                            topic.is_home,
                            topic.is_archived,
                        );
                        let session_id = topic.session_id.clone();
                        let open_bot_id = bot_id.clone();
                        let open_session_id = session_id.clone();
                        let rename_bot_id = bot_id.clone();
                        let rename_session_id = session_id.clone();
                        let current_title = topic.title.clone();
                        let archive_bot_id = bot_id.clone();
                        let archive_session_id = session_id.clone();
                        let delete_bot_id = bot_id.clone();
                        let delete_session_id = session_id.clone();
                        let delete_title = crate::screens::bot_chat::bot_topic_display_title(topic);
                        let new_topic_bot_id = bot_id.clone();
                        let next_archived = !topic.is_archived;

                        let on_select = on_select.clone();
                        let on_create = on_create.clone();
                        let on_archive = on_archive.clone();
                        let on_delete = on_delete.clone();

                        let raised = menu::MenuRow {
                            key: format!("bot-topic:{session_id}"),
                            top: (anchor_y - 22.0).max(safe_area().top.0),
                            height: 44.0,
                            mark: None,
                            custom_mark: None,
                            title: crate::screens::bot_chat::bot_topic_display_title(topic).into(),
                            title_size: theme::font_detail(),
                            trailing: if topic.is_home {
                                copy::text("Main", "主聊", "主聊").into()
                            } else if topic.is_archived {
                                copy::text("Archived", "已归档", "已封存").into()
                            } else {
                                SharedString::from("")
                            },
                        };

                        let menu = Menu::at(anchor_y)
                            .side(MenuSide::Leading)
                            .from_row(raised)
                            .entry(MenuEntry::new(
                                if topic.is_home {
                                    icon!("message-square")
                                } else {
                                    icon!("hash")
                                },
                                copy::text("Open topic", "打开话题", "開啟話題"),
                                move || on_select(&open_bot_id, &open_session_id),
                            ))
                            .entry_if(caps.can_rename_topic, move || {
                                MenuEntry::new(
                                    icon!("pencil"),
                                    copy::text("Rename topic", "重命名旁聊", "重新命名旁聊"),
                                    move || {
                                        overlays.bot_topic_rename_draft.set(current_title.clone());
                                        overlays.bot_topic_rename.set(Some((
                                            rename_bot_id.clone(),
                                            rename_session_id.clone(),
                                        )));
                                    },
                                )
                            })
                            .entry_if(caps.can_archive_or_restore, move || {
                                MenuEntry::new(
                                    if next_archived {
                                        icon!("file-archive")
                                    } else {
                                        icon!("rotate-ccw")
                                    },
                                    if next_archived {
                                        copy::text("Archive topic", "归档旁聊", "封存旁聊")
                                    } else {
                                        copy::text(
                                            "Unarchive topic",
                                            "取消归档旁聊",
                                            "取消封存旁聊",
                                        )
                                    },
                                    move || {
                                        on_archive(
                                            &archive_bot_id,
                                            &archive_session_id,
                                            next_archived,
                                        )
                                    },
                                )
                            })
                            .entry_if(caps.can_delete_topic, move || {
                                MenuEntry::new(
                                    icon!("trash-2"),
                                    copy::text("Delete topic", "删除旁聊", "刪除旁聊"),
                                    move || {
                                        let on_delete = on_delete.clone();
                                        let delete_bot_id = delete_bot_id.clone();
                                        let delete_session_id = delete_session_id.clone();
                                        crate::screens::bot_chat::confirm_delete_archived_topic(
                                            delete_title.clone(),
                                            move || on_delete(&delete_bot_id, &delete_session_id),
                                        );
                                    },
                                )
                                .danger()
                            })
                            .entry_if(caps.can_create_topic, move || {
                                MenuEntry::new(
                                    icon!("plus"),
                                    copy::text("New topic", "新建旁聊", "新增旁聊"),
                                    move || on_create(&new_topic_bot_id, None),
                                )
                            });
                        overlays
                            .menu
                            .set(Some(menu.scoped(pager.sessions_scope_bounds())));
                    },
                )
            };

            let bot_render_avatar = host.bot.render_avatar.clone();
            let bot_needs_you = host.bot.needs_you_count;
            let bot_collapsed = host.bot.sidebar_collapsed;
            let bot_toggle_collapsed = host.bot.on_toggle_sidebar_collapsed.clone();
            let bot_expanded_ids = host.bot.expanded_bot_ids;
            let bot_pinned_keys = host.bot.pinned_keys;
            let bot_custom_groups_host = {
                let groups_sig = host.bot.custom_groups;
                let on_set_collapsed = host.bot.on_set_bot_group_collapsed.clone();
                let on_move_group = host.bot.on_move_bot_group.clone();
                let on_delete_group = host.bot.on_delete_bot_group.clone();
                let on_open_menu: crate::screens::bot_chat::BotGroupMenuCallback = {
                    let on_set_collapsed = on_set_collapsed.clone();
                    Rc::new(
                        move |group: &crate::screens::bot_chat::BotCustomGroupView,
                              anchor_y: f32| {
                            dismiss_keyboard();
                            let (idx, total) = groups_sig.with_untracked(|list| {
                                let pos =
                                    list.iter().position(|g| g.id == group.id).unwrap_or(0);
                                (pos, list.len())
                            });
                            let gid = group.id.clone();
                            let toggle_gid = gid.clone();
                            let members_gid = gid.clone();
                            let rename_gid = gid.clone();
                            let rename_name = group.name.clone();
                            let up_gid = gid.clone();
                            let down_gid = gid.clone();
                            let delete_gid = gid.clone();
                            let delete_name = group.name.clone();
                            let is_collapsed = group.collapsed;
                            let on_toggle = on_set_collapsed.clone();
                            let on_move_up = on_move_group.clone();
                            let on_move_down = on_move_group.clone();
                            let on_delete = on_delete_group.clone();

                            let raised = menu::MenuRow {
                                key: format!("bot-group:{gid}"),
                                top: (anchor_y - 28.0).max(safe_area().top.0),
                                height: theme::HEADER_HEIGHT,
                                mark: Some(icon!("folder")),
                                custom_mark: None,
                                title: group.name.clone().into(),
                                title_size: theme::font_detail(),
                                trailing: SharedString::from(""),
                            };

                            let menu = Menu::at(anchor_y)
                                .side(MenuSide::Leading)
                                .from_row(raised)
                                .entry(MenuEntry::new(
                                    if is_collapsed {
                                        icon!("chevron-down")
                                    } else {
                                        icon!("chevron-right")
                                    },
                                    if is_collapsed {
                                        copy::text("Expand group", "展开分组", "展開分組")
                                    } else {
                                        copy::text("Collapse group", "折叠分组", "摺疊分組")
                                    },
                                    move || on_toggle(&toggle_gid, !is_collapsed),
                                ))
                                .entry(MenuEntry::new(
                                    icon!("plus"),
                                    copy::text("Manage Bots", "管理组内 Bot", "管理組內 Bot"),
                                    move || {
                                        overlays.bot_group_members.set(Some(members_gid.clone()))
                                    },
                                ))
                                .entry(MenuEntry::new(
                                    icon!("pencil"),
                                    copy::text("Rename group", "重命名分组", "重新命名分組"),
                                    move || {
                                        overlays.bot_group_rename_draft.set(rename_name.clone());
                                        overlays.bot_group_rename.set(Some(rename_gid.clone()));
                                    },
                                ))
                                .entry_if(idx > 0, move || {
                                    MenuEntry::new(
                                        icon!("chevron-up"),
                                        copy::text("Move up", "上移分组", "上移分組"),
                                        move || on_move_up(&up_gid, -1),
                                    )
                                })
                                .entry_if(idx + 1 < total, move || {
                                    MenuEntry::new(
                                        icon!("chevron-down"),
                                        copy::text("Move down", "下移分组", "下移分組"),
                                        move || on_move_down(&down_gid, 1),
                                    )
                                })
                                .entry(
                                    MenuEntry::new(
                                        icon!("trash-2"),
                                        copy::text("Delete group", "删除分组", "刪除分組"),
                                        move || {
                                            let on_delete = on_delete.clone();
                                            let delete_gid = delete_gid.clone();
                                            crate::screens::bot_chat::confirm_delete_bot_group(
                                                delete_name.clone(),
                                                move || on_delete(&delete_gid),
                                            );
                                        },
                                    )
                                    .danger(),
                                );
                            overlays
                                .menu
                                .set(Some(menu.scoped(pager.sessions_scope_bounds())));
                        },
                    )
                };
                crate::screens::bot_chat::BotSidebarCustomGroupsHost {
                    groups: groups_sig,
                    assignments: host.bot.bot_group_assignments,
                    on_new_group: Rc::new(move || {
                        overlays.bot_group_create_draft.set(String::new());
                        overlays.bot_group_create_open.set(true);
                    }),
                    on_set_collapsed,
                    on_open_menu,
                    on_manage_members: Rc::new(move |gid: &str| {
                        overlays.bot_group_members.set(Some(gid.to_owned()));
                    }),
                }
            };
            let bot_set_topics_expanded = host.bot.on_set_bot_topics_expanded.clone();
            let bot_reorder = host.bot.on_reorder_bot.clone();
            let bot_open_needs_you = host.bot.on_open_needs_you.clone();
            let select_project_session_and_close: Rc<dyn Fn(&str)> = {
                let select = host.on_select.clone();
                let creating = host.new_session_open;
                let stop_creating = host.on_close_new_session.clone();
                let close_aux = close_aux_pages.clone();
                let on_close_room = on_close_room.clone();
                Rc::new(move |session_id: &str| {
                    if creating.get_untracked() {
                        stop_creating();
                    }
                    close_aux();
                    on_close_room();
                    select(session_id);
                    pager.focus_conversation();
                })
            };
            let projects_sessions_sig = host.sessions;
            let reveal_active_fn = host.sidebar.on_reveal_active.clone();
            let new_project_split = host.on_new_project.clone();
            let new_project_dock = host.on_new_project.clone();
            let root_menu_split = root_menu.clone();
            let bot_layout_transition = signal(crate::screens::bot_chat::BotSidebarMorph::None);
            let toggle_projects_with_morph: Action = {
                let on_toggle_projects = on_toggle_projects.clone();
                Rc::new(move || {
                    let collapsing_projects = !projects_collapsed.get_untracked();
                    let from_horizontal = !bot_collapsed.get_untracked();
                    bot_layout_transition.set(if crate::motion::reduce_motion() {
                        crate::screens::bot_chat::BotSidebarMorph::None
                    } else if collapsing_projects {
                        crate::screens::bot_chat::BotSidebarMorph::ToVertical { from_horizontal }
                    } else {
                        crate::screens::bot_chat::BotSidebarMorph::ToHorizontal
                    });
                    on_toggle_projects();
                })
            };
            let toggle_projects_dock = toggle_projects_with_morph.clone();
            let toggle_projects_split = toggle_projects_with_morph;

            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex_col()
                .child(
                    when(move || projects_collapsed.get(), {
                        let bot_render_avatar = bot_render_avatar.clone();
                        let bot_custom_groups_host = bot_custom_groups_host.clone();
                        let bot_set_topics_expanded = bot_set_topics_expanded.clone();
                        let select_project_session_and_close =
                            select_project_session_and_close.clone();
                        let select_and_close = select_and_close.clone();
                        let on_long_press_bot = on_long_press_bot.clone();
                        let select_room_and_close = select_room_and_close.clone();
                        let on_long_press_room = on_long_press_room.clone();
                        let on_new_room_creation = on_new_room_creation.clone();
                        let bot_open_needs_you = bot_open_needs_you.clone();
                        let select_topic_and_close = select_topic_and_close.clone();
                        let create_topic_and_close = create_topic_and_close.clone();
                        let on_long_press_topic = on_long_press_topic.clone();
                        let toggle_projects_dock = toggle_projects_dock.clone();
                        let new_project_dock = new_project_dock.clone();
                        move || {
                            let bot_render_avatar = bot_render_avatar.clone();
                            let bot_custom_groups_host = bot_custom_groups_host.clone();
                            let bot_set_topics_expanded = bot_set_topics_expanded.clone();
                            let select_project_session_and_close =
                                select_project_session_and_close.clone();
                            let select_and_close = select_and_close.clone();
                            let on_long_press_bot = on_long_press_bot.clone();
                            let select_room_and_close = select_room_and_close.clone();
                            let on_long_press_room = on_long_press_room.clone();
                            let on_new_room_creation = on_new_room_creation.clone();
                            let bot_open_needs_you = bot_open_needs_you.clone();
                            let select_topic_and_close = select_topic_and_close.clone();
                            let create_topic_and_close = create_topic_and_close.clone();
                            let on_long_press_topic = on_long_press_topic.clone();
                            let toggle_projects_dock = toggle_projects_dock.clone();
                            let new_project_dock = new_project_dock.clone();
                            let animate_dock = matches!(
                                bot_layout_transition.get_untracked(),
                                crate::screens::bot_chat::BotSidebarMorph::ToVertical { .. }
                            );
                            let dock_bar = view()
                                .test_id("mobile-sidebar-projects-dock")
                                .w_full()
                                .flex_shrink_0()
                                .px(px(theme::SIDEBAR_LIST_PADDING))
                                .pt(px(theme::SPACING_XS))
                                .pb(px(theme::SPACING_XS))
                                .child(
                                    view()
                                        .w_full()
                                        .h(px(44.0))
                                        .pl(px(theme::SPACING_MD))
                                        .pr(px(theme::SPACING_XS))
                                        .rounded(px(14.0))
                                        .bg(theme::block_surface)
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_XS))
                                        .child(
                                            button()
                                                .test_id("mobile-sidebar-projects-toggle")
                                                .accessibility_label(copy::text(
                                                    "Expand Projects",
                                                    "展开项目栏",
                                                    "展開專案欄",
                                                ))
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .h_full()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(theme::SPACING_SM))
                                                .active(|style| style.opacity(0.68))
                                                .on_press(move || {
                                                    dismiss_keyboard();
                                                    crate::motion::tick();
                                                    toggle_projects_dock();
                                                })
                                                .child(
                                                    view()
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(theme::SPACING_SM))
                                                        .child(
                                                            svg(icon!("folder"))
                                                                .size(px(15.0))
                                                                .flex_shrink_0()
                                                                .text_color(theme::text_secondary),
                                                        )
                                                        .child(
                                                            text(copy::text(
                                                                "Projects",
                                                                "项目",
                                                                "專案",
                                                            ))
                                                            .text_size(px(theme::font_caption()))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(theme::foreground),
                                                        )
                                                        .child(
                                                            text(move || {
                                                                let project_count = rows.with(
                                                                    |list| {
                                                                        list.iter()
                                                                            .filter(|row| {
                                                                                row.kind
                                                                                    == SidebarRowKind::Project
                                                                            })
                                                                            .count()
                                                                    },
                                                                );
                                                                let session_count =
                                                                    projects_sessions_sig
                                                                        .with(Vec::len);
                                                                if project_count > 0 {
                                                                    format!(
                                                                        "{project_count} · {session_count}"
                                                                    )
                                                                } else {
                                                                    session_count.to_string()
                                                                }
                                                            })
                                                            .truncate()
                                                            .text_size(px(theme::font_micro()))
                                                            .text_color(theme::text_muted),
                                                        )
                                                        .child(when(
                                                            move || {
                                                                projects_sessions_sig.with(|list| {
                                                                    list.iter().any(|s| {
                                                                        s.state
                                                                            == SessionState::Running
                                                                    })
                                                                })
                                                            },
                                                            move || {
                                                                view()
                                                                    .size(px(7.0))
                                                                    .rounded_full()
                                                                    .bg(theme::accent_green)
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    svg(icon!("chevron-up"))
                                                        .size(px(14.0))
                                                        .flex_shrink_0()
                                                        .text_color(theme::text_secondary),
                                                ),
                                        )
                                        .child(
                                            button()
                                                .test_id("mobile-sidebar-projects-dock-new")
                                                .accessibility_label(copy::text(
                                                    "New project",
                                                    "新建项目",
                                                    "新增專案",
                                                ))
                                                .size(px(32.0))
                                                .flex_shrink_0()
                                                .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                                .items_center()
                                                .justify_center()
                                                .active(|style| style.bg(theme::row_pressed_bg()))
                                                .on_press(move || {
                                                    dismiss_keyboard();
                                                    crate::motion::tick();
                                                    new_project_dock();
                                                })
                                                .child(
                                                    svg(icon!("plus"))
                                                        .size(px(15.0))
                                                        .text_color(theme::text_secondary),
                                                ),
                                        ),
                                );
                            let dock_bar = if animate_dock {
                                crate::motion::bind_fade_rise(dock_bar, 260.0, 24.0)
                            } else {
                                dock_bar
                            };
                            view()
                                .flex_1()
                                .min_h(px(0.0))
                                .w_full()
                                .flex_col()
                                // Full-height Desktop-style Bots list
                                .child(
                                    view()
                                        .flex_1()
                                        .min_h(px(0.0))
                                        .w_full()
                                        .flex_col()
                                        .relative()
                                        .child(crate::screens::bot_chat::bot_sidebar_full_section(
                                            sidebar_bots_sig,
                                            sidebar_rooms_sig,
                                            bot_overview_loading,
                                            bot_pinned_keys,
                                            bot_custom_groups_host,
                                            bot_needs_you,
                                            query,
                                            bot_expanded_ids,
                                            bot_set_topics_expanded,
                                            bot_category,
                                            bot_filters,
                                            bot_filter_open,
                                            rows,
                                            select_project_session_and_close,
                                            bot_layout_transition,
                                            bot_render_avatar,
                                            select_and_close,
                                            on_long_press_bot,
                                            select_room_and_close,
                                            on_long_press_room,
                                            on_new_room_creation,
                                            bot_open_needs_you,
                                            select_topic_and_close,
                                            create_topic_and_close,
                                            on_long_press_topic,
                                        ))
                                        .child(edge_fade_between(
                                            false,
                                            theme::SPACING_MD,
                                            theme::page_adaptive,
                                            theme::page_clear_adaptive,
                                        )),
                                )
                                // Collapsed Projects bar docked cleanly to the bottom of the left screen
                                .child(dock_bar)
                        }
                    })
                    .otherwise({
                        let bot_render_avatar = bot_render_avatar.clone();
                        let armed_menu_key = armed_menu_key.clone();
                        let on_dismiss_menu = on_dismiss_menu.clone();
                        let select_and_close = select_and_close.clone();
                        let select_topic_and_close = select_topic_and_close.clone();
                        let on_long_press_bot = on_long_press_bot.clone();
                        let select_room_and_close = select_room_and_close.clone();
                        let on_long_press_room = on_long_press_room.clone();
                        let bot_reorder = bot_reorder.clone();
                        let bot_open_needs_you = bot_open_needs_you.clone();
                        let bot_toggle_collapsed = bot_toggle_collapsed.clone();
                        let reveal_active_fn = reveal_active_fn.clone();
                        let new_project_split = new_project_split.clone();
                        let root_menu_split = root_menu_split.clone();
                        let toggle_projects_split = toggle_projects_split.clone();
                        let tree_actions = tree_actions.clone();
                        move || {
                            let projects_row_y = signal(safe_area().top.0 + 160.0);
                            let root_menu_btn = root_menu_split.clone();
                            let root_menu_label = root_menu_split.clone();
                            let reveal = reveal_active_fn.clone();
                            let new_project = new_project_split.clone();
                            let toggle_projects = toggle_projects_split.clone();
                            let animate_projects_in = matches!(
                                bot_layout_transition.get_untracked(),
                                crate::screens::bot_chat::BotSidebarMorph::ToHorizontal
                            );
                            let projects_tree_body = view()
                                .flex_1()
                                .min_h(px(0.0))
                                .flex_col()
                                .relative()
                                .on_layout(move |bounds: &Bounds<Points>| {
                                    list.set(Some((bounds.origin.y.0, bounds.size.height.0)));
                                })
                                .child(tree::list(
                                    tree::TreeState {
                                        pager,
                                        rows,
                                        query,
                                        filters: session_filters,
                                        select_mode,
                                        selected,
                                        locate,
                                        drag,
                                        drag_collapse,
                                        menu: overlays.menu,
                                        shifts,
                                        list,
                                        list_offset,
                                        scroll_travel,
                                        auto_scroll,
                                        list_ref,
                                    },
                                    tree_actions.clone(),
                                ))
                                .child(edge_fade_between(
                                    false,
                                    theme::SPACING_LG,
                                    theme::page_adaptive,
                                    theme::page_clear_adaptive,
                                ));
                            let projects_tree_body = if animate_projects_in {
                                crate::motion::bind_fade_rise(projects_tree_body, 260.0, 32.0)
                            } else {
                                projects_tree_body
                            };
                            view()
                                .flex_1()
                                .min_h(px(0.0))
                                .w_full()
                                .flex_col()
                                // Compact horizontal Bots & Group Rooms strip above Projects
                                .child(crate::screens::bot_chat::bot_sidebar_section(
                                    sidebar_bots_sig,
                                    sidebar_rooms_sig,
                                    bot_needs_you,
                                    query,
                                    bot_collapsed,
                                    bot_toggle_collapsed.clone(),
                                    bot_layout_transition,
                                    bot_render_avatar.clone(),
                                    armed_menu_key.clone(),
                                    on_dismiss_menu.clone(),
                                    select_and_close.clone(),
                                    select_topic_and_close.clone(),
                                    on_long_press_bot.clone(),
                                    bot_reorder.clone(),
                                    select_room_and_close.clone(),
                                    on_long_press_room.clone(),
                                    bot_open_needs_you.clone(),
                                ))
                                // Projects section header with optional collapse toggle when Bots exist
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .pl(px(theme::SPACING_XL + theme::SPACING_XS))
                                        .pr(px(theme::SIDEBAR_LIST_PADDING))
                                        .pt(px(theme::SPACING_SM))
                                        .pb(px(2.0))
                                        .flex_row()
                                        .items_center()
                                        .on_layout(move |bounds: &Bounds<Points>| {
                                            let y = bounds.origin.y.0;
                                            if y.is_finite() && y > 0.0 {
                                                projects_row_y.set(y);
                                            }
                                        })
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .h(px(32.0))
                                                .justify_center()
                                                .on_long_press(move |event: &PressEvent| {
                                                    crate::motion::tick();
                                                    root_menu_label(
                                                        event.page_position.y.0,
                                                        MenuSide::Leading,
                                                    )
                                                })
                                                .child(
                                                    text(copy::text("Projects", "项目", "專案"))
                                                        .truncate()
                                                        .text_size(px(theme::font_caption()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::sidebar_text_muted),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(theme::SPACING_XS))
                                                .child(
                                                    button()
                                                        .test_id("sidebar-locate-session")
                                                        .accessibility_label(copy::text(
                                                            "Locate current session",
                                                            "定位当前会话",
                                                            "定位目前工作階段",
                                                        ))
                                                        .h(px(32.0))
                                                        .min_w(px(32.0))
                                                        .px(px(theme::SPACING_SM))
                                                        .flex_shrink_0()
                                                        .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                                        .items_center()
                                                        .justify_center()
                                                        .active(|style| {
                                                            style.bg(theme::row_pressed_bg())
                                                        })
                                                        .disabled(move || active.with(Option::is_none))
                                                        .disabled_style(|style| style.opacity(0.4))
                                                        .on_press(move || {
                                                            dismiss_keyboard();
                                                            query.set(String::new());
                                                            locate.set(active.get_untracked());
                                                            reveal();
                                                        })
                                                        .child(
                                                            svg(icon!("crosshair"))
                                                                .w(px(14.0))
                                                                .h(px(14.0))
                                                                .text_color(theme::text_secondary),
                                                        ),
                                                )
                                                .child(
                                                    button()
                                                        .test_id("sidebar-session-filter")
                                                        .accessibility_label(copy::text(
                                                            "Filter sessions",
                                                            "筛选会话",
                                                            "篩選會話",
                                                        ))
                                                        .h(px(32.0))
                                                        .min_w(px(32.0))
                                                        .px(px(theme::SPACING_SM))
                                                        .flex_shrink_0()
                                                        .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                                        .items_center()
                                                        .justify_center()
                                                        .bg(move || {
                                                            if session_filters.get().narrowed() {
                                                                theme::tint(theme::primary())
                                                            } else {
                                                                theme::primary().opacity(0.0)
                                                            }
                                                        })
                                                        .active(|style| {
                                                            style.bg(theme::row_pressed_bg())
                                                        })
                                                        .on_press(move || {
                                                            dismiss_keyboard();
                                                            filter_open.set(true);
                                                        })
                                                        .child(
                                                            svg(icon!("funnel"))
                                                                .w(px(14.0))
                                                                .h(px(14.0))
                                                                .text_color(move || {
                                                                    if session_filters
                                                                        .get()
                                                                        .narrowed()
                                                                    {
                                                                        theme::primary()
                                                                    } else {
                                                                        theme::text_secondary()
                                                                    }
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    button()
                                                        .test_id("sidebar-more-options")
                                                        .accessibility_label(copy::text(
                                                            "Sidebar options",
                                                            "侧栏选项",
                                                            "側欄選項",
                                                        ))
                                                        .h(px(32.0))
                                                        .min_w(px(32.0))
                                                        .px(px(theme::SPACING_SM))
                                                        .flex_shrink_0()
                                                        .rounded(px(theme::SIDEBAR_ROW_RADIUS))
                                                        .items_center()
                                                        .justify_center()
                                                        .active(|style| {
                                                            style.bg(theme::row_pressed_bg())
                                                        })
                                                        .on_press(move || {
                                                            dismiss_keyboard();
                                                            root_menu_btn(
                                                                projects_row_y.get_untracked(),
                                                                MenuSide::Trailing,
                                                            );
                                                        })
                                                        .child(
                                                            svg(icon!("ellipsis"))
                                                                .w(px(15.0))
                                                                .h(px(15.0))
                                                                .text_color(theme::text_secondary),
                                                        ),
                                                )
                                                .child(
                                                    drawer_text_action(
                                                        Some(icon!("plus")),
                                                        copy::text(
                                                            "New project",
                                                            "新建项目",
                                                            "新增專案",
                                                        ),
                                                        move || new_project(),
                                                    )
                                                    .accessibility_label(copy::text(
                                                        "New project",
                                                        "新建项目",
                                                        "新增專案",
                                                    )),
                                                )
                                                .child(when(
                                                    move || has_bots.get(),
                                                    {
                                                        let toggle_projects =
                                                            toggle_projects.clone();
                                                        move || {
                                                            let toggle_projects =
                                                                toggle_projects.clone();
                                                            button()
                                                                .test_id(
                                                                    "mobile-sidebar-projects-toggle",
                                                                )
                                                                .accessibility_label(copy::text(
                                                                    "Collapse Projects",
                                                                    "收起项目栏",
                                                                    "收起專案欄",
                                                                ))
                                                                .h(px(30.0))
                                                                .min_w(px(30.0))
                                                                .px(px(6.0))
                                                                .flex_shrink_0()
                                                                .rounded(px(
                                                                    theme::SIDEBAR_ROW_RADIUS,
                                                                ))
                                                                .items_center()
                                                                .justify_center()
                                                                .active(|style| {
                                                                    style.bg(
                                                                        theme::row_pressed_bg(),
                                                                    )
                                                                })
                                                                .on_press(move || {
                                                                    dismiss_keyboard();
                                                                    crate::motion::tick();
                                                                    toggle_projects();
                                                                })
                                                                .child(
                                                                    svg(icon!("chevron-down"))
                                                                        .w(px(14.0))
                                                                        .h(px(14.0))
                                                                        .text_color(
                                                                            theme::text_secondary,
                                                                        ),
                                                                )
                                                        }
                                                    },
                                                )),
                                        ),
                                )
                                // Projects & sessions tree
                                .child(projects_tree_body)
                        }
                    }),
                )
        })
        // The foot: what the page is bound to, or what to do with the sessions
        // being selected.
        .child(
            when(move || select_mode.get(), {
                let on_pin_sessions = host.on_pin_sessions.clone();
                let on_fork_sessions = host.on_fork_sessions.clone();
                let on_archive_sessions = host.on_archive_sessions.clone();
                let on_delete_sessions = host.on_delete_sessions.clone();
                move || {
                    let on_pin_sessions = on_pin_sessions.clone();
                    let on_fork_sessions = on_fork_sessions.clone();
                    let on_archive_sessions = on_archive_sessions.clone();
                    let on_delete_sessions = on_delete_sessions.clone();
                    view()
                        .w_full()
                        .flex_shrink_0()
                        .flex_col()
                        .px(px(theme::SIDEBAR_LIST_PADDING))
                        .pt(px(theme::SPACING_XS))
                        .child(
                            view()
                                .w_full()
                                .pl(px(theme::SPACING_SM))
                                .flex_row()
                                .items_center()
                                .child(
                                    text(move || {
                                        format!(
                                            "{} {}",
                                            selected.with(|selected| selected.len()),
                                            copy::text("selected", "已选择", "已選取")
                                        )
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                                )
                                .child(
                                    drawer_text_action(
                                        None,
                                        move || {
                                            if all_selected.get() {
                                                copy::text("Deselect all", "取消全选", "取消全選")
                                            } else {
                                                copy::text("Select all", "全选", "全選")
                                            }
                                        },
                                        move || {
                                            tree::toggle_batch(selected, &matching.get_untracked())
                                        },
                                    )
                                    .disabled(move || matching.with(Vec::is_empty)),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .child(
                                    drawer_batch_action(
                                        icon!("pin"),
                                        copy::text("Pin", "置顶", "釘選"),
                                        copy::text(
                                            "Pin selected sessions",
                                            "置顶选中会话",
                                            "釘選已選工作階段",
                                        ),
                                        false,
                                        move || on_pin_sessions(&selected.get_untracked()),
                                    )
                                    .disabled(none_selected),
                                )
                                .child(
                                    drawer_batch_action(
                                        icon!("git-branch"),
                                        copy::text("Fork", "分叉", "分叉"),
                                        copy::text(
                                            "Fork selected sessions",
                                            "分叉选中会话",
                                            "分叉已選工作階段",
                                        ),
                                        false,
                                        move || on_fork_sessions(&selected.get_untracked()),
                                    )
                                    .disabled(none_selected),
                                )
                                .child(
                                    drawer_batch_action(
                                        icon!("layers"),
                                        copy::text("Group", "分组", "分組"),
                                        copy::text("Group", "分组", "分組"),
                                        false,
                                        move || group_open.set(true),
                                    )
                                    .disabled(move || !can_group.get()),
                                )
                                .child(
                                    drawer_batch_action(
                                        icon!("package"),
                                        copy::text("Archive", "归档", "封存"),
                                        copy::text("Archive", "归档", "封存"),
                                        false,
                                        move || {
                                            let ids = selected.get_untracked();
                                            if !ids.is_empty() {
                                                on_archive_sessions(&ids);
                                            }
                                            selected.set(Vec::new());
                                        },
                                    )
                                    .disabled(none_selected),
                                )
                                .child(
                                    drawer_batch_action(
                                        icon!("trash-2"),
                                        copy::text("Delete", "删除", "刪除"),
                                        copy::text("Delete", "删除", "刪除"),
                                        true,
                                        move || {
                                            let ids = selected.get_untracked();
                                            if ids.is_empty() {
                                                return;
                                            }
                                            let on_delete_sessions = on_delete_sessions.clone();
                                            confirm_destructive(
                                                copy::text(
                                                    "Delete selected sessions?",
                                                    "删除所选会话？",
                                                    "刪除所選工作階段？",
                                                ),
                                                copy::text(
                                                    "Their conversation history will be permanently deleted.",
                                                    "对话记录将被永久删除。",
                                                    "對話記錄將永久刪除。",
                                                ),
                                                "delete",
                                                copy::text("Delete", "删除", "刪除"),
                                                move || {
                                                    on_delete_sessions(&ids);
                                                    selected.update(|selected| {
                                                        selected.retain(|id| !ids.contains(id))
                                                    });
                                                },
                                            );
                                        },
                                    )
                                    .disabled(none_selected),
                                ),
                        )
                }
            })
            .otherwise({
                let on_open_settings = on_open_settings.clone();
                let on_switch = on_switch_runtime.clone();
                move || {
                    let on_open_settings = on_open_settings.clone();
                    let on_switch = on_switch.clone();
                    view()
                        .w_full()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .px(px(theme::SIDEBAR_LIST_PADDING))
                        .pt(px(theme::SPACING_XS))
                        // Which runtime this page is bound to. The dot is the
                        // only place the link's state is drawn; the words stay
                        // in the control's name. The row is the way into the
                        // runtime list, so it keeps the remaining width.
                        .child(
                            button()
                                .flex_1()
                                .min_w(px(0.0))
                                .h(px(theme::TOUCH_TARGET))
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .px(px(theme::SPACING_SM))
                                .rounded(px(theme::RADIUS_CONTROL))
                                .active(|style| style.bg(theme::row_pressed_bg()))
                                .accessibility_label(copy::text(
                                    "Switch runtime",
                                    "切换运行时",
                                    "切換執行環境",
                                ))
                                .on_press(move || on_switch())
                                .child(
                                    view()
                                        .size(px(theme::ICON_STATUS))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(move || match connection.get() {
                                            ConnectionState::Online => theme::accent_success(),
                                            ConnectionState::Connecting => theme::accent_yellow(),
                                            ConnectionState::Offline => theme::text_muted(),
                                        }),
                                )
                                .child(
                                    text(move || {
                                        runtime.get().unwrap_or_else(|| {
                                            copy::text(
                                                "No runtime",
                                                "未连接运行时",
                                                "未連線執行環境",
                                            )
                                            .into()
                                        })
                                    })
                                    .flex_shrink(1.0)
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::sidebar_text_secondary),
                                ),
                        )
                        // The update trigger, shown only when a newer release is
                        // known, directly to the left of Settings.
                        .child(update::drawer_button())
                        // The way into settings, as the round block the
                        // page's own controls wear: the icon alone, with an
                        // optional amber attention dot when OS notifications
                        // are blocked.
                        .child(
                            button()
                                .relative()
                                .size(px(theme::TOUCH_TARGET))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(theme::fill)
                                .items_center()
                                .justify_center()
                                .active(|style| style.opacity(0.6))
                                .accessibility_label(copy::text("Settings", "设置", "設定"))
                                .on_press(move || {
                                    pager.focus_conversation();
                                    on_open_settings()
                                })
                                .child(
                                    svg(icon!("settings"))
                                        .size(px(theme::ICON_MD))
                                        .text_color(theme::text_secondary),
                                )
                                .child(when(
                                    move || settings_attention_badge.is_some_and(|b| b.get()),
                                    move || {
                                        view()
                                            .test_id("sidebar-settings-attention-dot")
                                            .absolute()
                                            .top(px(7.0))
                                            .right(px(7.0))
                                            .size(px(8.0))
                                            .rounded_full()
                                            .bg(theme::accent_yellow)
                                    },
                                )),
                        )
                }
            }),
        )
        // The row a finger is carrying, at its own size: the list opens the
        // slot it would land in beneath it.
        .child(dynamic(move || match drag.get() {
            Some(dragged) => {
                let card = menu::MenuRow {
                    key: dragged.key.clone(),
                    top: dragged.top,
                    height: theme::sidebar_row_height(),
                    mark: dragged.mark.clone(),
                    custom_mark: None,
                    title: dragged.title.clone(),
                    title_size: dragged.title_size,
                    trailing: dragged.trailing.clone(),
                };
                view()
                    .absolute()
                    .inset(px(0.0))
                    .pointer_events(PointerEvents::None)
                    .child(menu::carried_row(&card, dragged.top + dragged.delta))
                    .into_element()
            }
            None => view().absolute().into_element(),
        }))
        .child(name_sheet(
            move || sheets.rename_folder.with(Option::is_some),
            copy::text("Rename folder", "重命名文件夹", "重新命名資料夾"),
            copy::text("Folder name", "文件夹名称", "資料夾名稱"),
            sheets.name,
            copy::text("Save", "保存", "儲存"),
            || false,
            {
                let rename = host.on_rename_folder.clone();
                move || {
                    if let Some(id) = sheets.rename_folder.get_untracked() {
                        rename(&id, sheets.name.get_untracked().trim());
                        sheets.rename_folder.set(None);
                    }
                }
            },
            move || sheets.rename_folder.set(None),
        ))
        .child(name_sheet(
            move || sheets.rename_group.with(Option::is_some),
            copy::text("Rename group", "重命名分组", "重新命名分組"),
            copy::text("Group name", "分组名称", "分組名稱"),
            sheets.name,
            copy::text("Save", "保存", "儲存"),
            || false,
            {
                let rename = host.on_rename_group.clone();
                move || {
                    if let Some(id) = sheets.rename_group.get_untracked() {
                        rename(&id, sheets.name.get_untracked().trim());
                        sheets.rename_group.set(None);
                    }
                }
            },
            move || sheets.rename_group.set(None),
        ))
        .child(group_members_sheet(
            sheets.members,
            sheets.members_selected,
            sessions,
            host.on_set_group_members.clone(),
        ))
        .child(name_sheet(
            move || group_open.get(),
            copy::text("New group", "新建分组", "新增分組"),
            copy::text("Group name", "分组名称", "分組名稱"),
            group_name,
            copy::text("Create", "创建", "建立"),
            move || selected.with(Vec::is_empty),
            {
                let create = host.on_create_group.clone();
                move || {
                    let ids = selected.get_untracked();
                    create(group_name.get_untracked().trim(), &ids);
                    group_name.set(String::new());
                    group_open.set(false);
                }
            },
            move || group_open.set(false),
        ))
        .child(folder_archive_sheet(
            sheets.archive,
            sidebar_sections,
            host.on_set_folder_auto_archive.clone(),
        ))
        .child(name_sheet(
            {
                let open = host.folder_open;
                move || open.get()
            },
            copy::text("New folder", "新建文件夹", "新增資料夾"),
            copy::text("Folder name", "文件夹名称", "資料夾名稱"),
            host.folder_name,
            copy::text("Create", "创建", "建立"),
            || false,
            {
                let create = host.on_create_folder.clone();
                move || create()
            },
            {
                let close = host.on_close_folder.clone();
                move || close()
            },
        ))
        .child(sidebar_filter_sheet(
            filter_open,
            session_filters,
            session_sort,
            host.sidebar.on_toggle_filter.clone(),
            host.sidebar.on_clear_filters.clone(),
            host.sidebar.on_set_sort.clone(),
        ))
        .child(crate::screens::bot_chat::bot_sidebar_filter_sheet(
            bot_filter_open,
            bot_filters,
        ))
}

fn sidebar_filter_sheet(
    open: Signal<bool>,
    filters: Signal<SidebarSessionFilters>,
    sort: Signal<SidebarSessionSortMode>,
    on_toggle_filter: Rc<dyn Fn(SidebarSessionFilter)>,
    on_clear_filters: Rc<dyn Fn()>,
    on_set_sort: Rc<dyn Fn(SidebarSessionSortMode)>,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header};

    let mut filter_card = sheet_card().child(
        button()
            .test_id("sidebar-session-filter-all")
            .on_press({
                let on_clear = on_clear_filters.clone();
                move || on_clear()
            })
            .w_full()
            .min_h(px(theme::MENU_ROW_HEIGHT))
            .px(px(theme::SPACING_LG))
            .flex_row()
            .items_center()
            .gap(px(theme::SPACING_MD))
            .active(|style| style.bg(theme::row_pressed_bg()))
            .child(surface::check_mark(move || {
                (!filters.get().narrowed()).then_some(true)
            }))
            .child(
                text(SidebarSessionFilters::all_label())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(theme::font_body()))
                    .text_color(theme::foreground),
            ),
    );
    for filter in SidebarSessionFilter::ALL {
        let on_toggle = on_toggle_filter.clone();
        let test_id = match filter {
            SidebarSessionFilter::Today => "sidebar-session-filter-today",
            SidebarSessionFilter::Running => "sidebar-session-filter-running",
            SidebarSessionFilter::WaitingForYou => "sidebar-session-filter-waiting",
            SidebarSessionFilter::Unread => "sidebar-session-filter-unread",
            SidebarSessionFilter::Failed => "sidebar-session-filter-failed",
            SidebarSessionFilter::Pinned => "sidebar-session-filter-pinned",
        };
        filter_card = filter_card.child(
            button()
                .test_id(test_id)
                .on_press(move || on_toggle(filter))
                .w_full()
                .min_h(px(theme::MENU_ROW_HEIGHT))
                .px(px(theme::SPACING_LG))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_MD))
                .border_t_1()
                .border_t_color(theme::hairline)
                .active(|style| style.bg(theme::row_pressed_bg()))
                .child(surface::check_mark(move || {
                    filters.get().contains(filter).then_some(true)
                }))
                .child(
                    text(filter.label())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_body()))
                        .text_color(theme::foreground),
                ),
        );
    }

    let mut sort_card = sheet_card();
    for (index, option) in SidebarSessionSortMode::ALL.into_iter().enumerate() {
        let on_set = on_set_sort.clone();
        let test_id = match option {
            SidebarSessionSortMode::Created => "sidebar-session-sort-created",
            SidebarSessionSortMode::Updated => "sidebar-session-sort-updated",
            SidebarSessionSortMode::Title => "sidebar-session-sort-title",
            SidebarSessionSortMode::Manual => "sidebar-session-sort-manual",
        };
        sort_card = sort_card.child(
            button()
                .test_id(test_id)
                .on_press(move || on_set(option))
                .w_full()
                .min_h(px(theme::MENU_ROW_HEIGHT))
                .px(px(theme::SPACING_LG))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_MD))
                .when(index > 0, |row| {
                    row.border_t_1().border_t_color(theme::hairline)
                })
                .active(|style| style.bg(theme::row_pressed_bg()))
                .child(
                    text(option.label())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_body()))
                        .text_color(theme::foreground),
                )
                .child(when(
                    move || sort.get() == option,
                    || {
                        svg(icon!("check"))
                            .size(px(theme::ICON_MD))
                            .flex_shrink_0()
                            .text_color(theme::primary)
                    },
                )),
        );
    }

    let section_title = |label: &'static str| {
        text(label)
            .px(px(theme::SPACING_XS))
            .text_size(px(theme::font_caption()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::text_muted)
    };

    bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.78))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Filter & Sort", "筛选与排序", "篩選與排序"),
                move || open.set(false),
            ))
            .child(
                scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                    sheet_body()
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .child(section_title(copy::text(
                                    "Show sessions",
                                    "显示会话",
                                    "顯示會話",
                                )))
                                .child(filter_card),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .child(section_title(copy::text("Sort by", "排序", "排序")))
                                .child(sort_card),
                        ),
                ),
            ),
    )
}

fn group_members_sheet(
    group: Signal<Option<String>>,
    members: Signal<Vec<String>>,
    sessions: Signal<Vec<SessionSummary>>,
    on_save: CreateGroupAction,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header};
    bottom_sheet(
        move || group.with(Option::is_some),
        move || group.set(None),
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.75))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Group members", "分组成员", "分組成員"),
                move || group.set(None),
            ))
            .child(
                scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                    view()
                        .w_full()
                        .px(px(theme::SPACING_MD))
                        .pt(px(theme::SPACING_XS))
                        .child(sheet_card().child(each(
                            move || sessions.get(),
                            |session| session.id.clone(),
                            move |session, _| {
                                let id = session.with_untracked(|session| session.id.clone());
                                let ticked = {
                                    let id = id.clone();
                                    computed(move || members.with(|members| members.contains(&id)))
                                };
                                button()
                                    .on_press(move || {
                                        members.update(|members| {
                                            if let Some(index) =
                                                members.iter().position(|member| member == &id)
                                            {
                                                members.remove(index);
                                            } else {
                                                members.push(id.clone());
                                            }
                                        });
                                    })
                                    .w_full()
                                    .min_h(px(theme::ROW_HEIGHT))
                                    .px(px(surface::ROW_INSET))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(theme::SPACING_MD))
                                    .border_b_1()
                                    .border_b_color(theme::hairline)
                                    .active(|style| style.bg(theme::row_pressed_bg()))
                                    .child(surface::check_mark(move || {
                                        ticked.get().then_some(true)
                                    }))
                                    .child(
                                        text(move || session.with(|session| session.title.clone()))
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_size(px(theme::font_body()))
                                            .text_color(theme::foreground),
                                    )
                            },
                        ))),
                ),
            )
            .child(
                sheet_body().pt(px(theme::SPACING_MD)).child(
                    action::solid(copy::text("Save", "保存", "儲存"), move || {
                        if let Some(group_id) = group.get_untracked() {
                            on_save(&group_id, &members.get_untracked());
                            group.set(None);
                        }
                    })
                    .w_full(),
                ),
            ),
    )
}

/// The schedules a folder can archive on. `None` turns the window off; every
/// day the desktop accepts is offered, because a phone sheet can list them and
/// a value it cannot set would make the row's current window unchangeable.
fn folder_archive_sheet(
    open: Signal<Option<String>>,
    sections: Signal<Vec<SidebarSectionView>>,
    on_set: FolderArchiveAction,
) -> impl IntoElement {
    use crate::ui::sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header};
    // The desktop's `SIDEBAR_AUTO_ARCHIVE_MAX_DAYS`; a value it accepts has to
    // be settable here, or the sheet would show a window the row cannot use.
    const MAX_DAYS: u8 = 14;
    let current = computed(move || {
        let id = open.get()?;
        sections.with(|sections| {
            sections
                .iter()
                .find(|section| section.kind == SidebarSectionKind::Folder && section.id == id)
                .map(|section| section.auto_archive_after_days)
        })
    });
    let mut card = sheet_card();
    for days in (0..=MAX_DAYS).map(|days| (days > 0).then_some(days)) {
        let on_set = on_set.clone();
        card = card.child(
            button()
                .on_press(move || {
                    let Some(id) = open.get_untracked() else {
                        return;
                    };
                    open.set(None);
                    on_set(&id, days);
                })
                .w_full()
                .min_h(px(theme::MENU_ROW_HEIGHT))
                .px(px(theme::SPACING_LG))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_MD))
                .when(days.is_some(), |row| {
                    row.border_t_1().border_t_color(theme::hairline)
                })
                .active(|style| style.bg(theme::row_pressed_bg()))
                .child(
                    text(folder_archive_label(days))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_body()))
                        .text_color(theme::foreground),
                )
                .child(when(
                    move || current.get() == Some(days),
                    || {
                        svg(icon!("check"))
                            .size(px(theme::ICON_MD))
                            .flex_shrink_0()
                            .text_color(theme::foreground)
                    },
                )),
        );
    }
    bottom_sheet(
        move || open.with(Option::is_some),
        move || open.set(None),
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.75))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Scheduled archive", "定时归档", "定時封存"),
                move || open.set(None),
            ))
            .child(
                scroll()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .child(sheet_body().child(card)),
            ),
    )
}

/// The entry that adds a session to one group, named after the group the way
/// the desktop names it.
fn add_to_group_label(name: &str) -> String {
    copy::fill(
        "Add to {name}",
        "加入「{name}」",
        "加入「{name}」",
        &[("name", name.to_owned())],
    )
}

/// The entry that starts a session inside one folder, in the desktop's words.
fn new_chat_in_folder_label(name: &str) -> String {
    copy::fill(
        "New chat in folder {name}",
        "在「{name}」文件夹中新建会话",
        "在「{name}」資料夾中建立會話",
        &[("name", name.to_owned())],
    )
}

/// The entry that starts a session inside one group, in the desktop's words.
fn new_chat_in_group_label(name: &str) -> String {
    copy::fill(
        "New chat in group {name}",
        "在「{name}」会话组中新建会话",
        "在「{name}」會話組中建立會話",
        &[("name", name.to_owned())],
    )
}

/// The window a folder archives on, said the way the desktop says it.
fn folder_archive_label(days: Option<u8>) -> String {
    let Some(days) = days else {
        return copy::text("Off", "关闭", "關閉").to_owned();
    };
    if days == 1 {
        copy::text("After 1 day", "1天后", "1天後").to_owned()
    } else {
        copy::fill(
            "After {days} days",
            "{days}天后",
            "{days}天後",
            &[("days", days.to_string())],
        )
    }
}

fn is_slash_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '_' | '.' | '-' | ':' | '~' | '/' | '／' | '@' | '＠' | '$' | '＄'
        )
}

/// What was typed after `/` (or full-width `／`) when it is still one command
/// or quick-phrase token, if any.
pub fn slash_query(text: &str) -> Option<&str> {
    let at = text.rfind(['/', '／'])?;
    let trigger_len = text[at..].chars().next()?.len_utf8();
    let after = &text[at + trigger_len..];
    if after.chars().any(char::is_whitespace) {
        return None;
    }
    if at > 0
        && text[..at]
            .chars()
            .next_back()
            .is_some_and(is_slash_word_char)
    {
        return None;
    }
    Some(after)
}

/// Replaces the `/…` token with the command or phrase the person picked.
fn insert_slash(text: &str, insertion: &str) -> String {
    match text.rfind(['/', '／']) {
        Some(at) if !text[..at].trim().is_empty() => format!("{}{insertion}", &text[..at]),
        _ => insertion.to_owned(),
    }
}

fn is_mention_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '_' | '.' | '-' | '+' | '@' | '＠' | '/' | '／' | '$' | '＄'
        )
}

/// What was typed after `@` (or full-width `＠`) when it is still one
/// reference, if any.
pub fn mention_query(text: &str) -> Option<String> {
    let at = text.rfind(['@', '＠'])?;
    let trigger_len = text[at..].chars().next()?.len_utf8();
    let after = &text[at + trigger_len..];
    if after.chars().any(char::is_whitespace) {
        return None;
    }
    if at > 0
        && text[..at]
            .chars()
            .next_back()
            .is_some_and(is_mention_word_char)
    {
        return None;
    }
    Some(after.to_owned())
}

/// Replaces the `@…` token with the reference the person picked.
fn insert_mention(text: &str, insertion: &str) -> String {
    match text.rfind(['@', '＠']) {
        Some(at) => format!("{}{insertion}", &text[..at]),
        None => insertion.to_owned(),
    }
}

fn is_skill_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '＄' | '/' | '／' | '@' | '＠')
}

/// What was typed after `$` (or full-width `＄`) when it is still one skill
/// name, if any.
pub fn skill_query(text: &str) -> Option<String> {
    let at = text.rfind(['$', '＄'])?;
    let trigger_len = text[at..].chars().next()?.len_utf8();
    let after = &text[at + trigger_len..];
    if after.chars().any(char::is_whitespace) {
        return None;
    }
    if at > 0
        && text[..at]
            .chars()
            .next_back()
            .is_some_and(is_skill_word_char)
    {
        return None;
    }
    Some(after.to_owned())
}

/// Replaces the `$…` token with the skill the person picked.
fn insert_skill(text: &str, insertion: &str) -> String {
    match text.rfind(['$', '＄']) {
        Some(at) => format!("{}{insertion}", &text[..at]),
        None => insertion.to_owned(),
    }
}

/// An SVG from this crate's assets, drawn inline.
fn icon(markup: &'static str) -> ImageSrc {
    ImageSrc::svg_markup(markup)
}

#[cfg(test)]
mod tests {
    /// A long title is a short heading over the whole text, so the card's
    /// answers are never pushed down by it.
    #[test]
    fn a_long_permission_title_becomes_a_heading_and_a_body() {
        assert_eq!(
            super::permission_headline("  Run tests  "),
            ("Run tests".to_string(), None)
        );
        let plan = format!("Ready to code?\n{}", "Step.\n".repeat(2_000));
        let (headline, body) = super::permission_headline(&plan);
        assert_eq!(headline, "Ready to code?…");
        assert_eq!(body.as_deref(), Some(plan.trim()));
        let command = "x".repeat(10_000);
        let (headline, body) = super::permission_headline(&command);
        assert_eq!(
            headline.chars().count(),
            super::PERMISSION_HEADLINE_CHARS + 1
        );
        assert_eq!(body.as_deref(), Some(command.as_str()));
    }

    /// The composer's chip wears the selected model's own brand mark.
    ///
    /// It used to fall back to the generic sparkle for every model, because
    /// the mark was resolved from a summary that arrived with the catalogue
    /// rather than with the selection. The resolution itself is what this
    /// pins: a model id the brand tables know must answer that brand's own
    /// mark, not the fallback.
    #[test]
    fn a_known_model_resolves_its_brand_mark() {
        let fallback = icon!("sparkles");
        for model in [
            "claude-sonnet-4-5",
            "gpt-5",
            "gemini-2.5-pro",
            "qwen3-coder",
            "deepseek-chat",
        ] {
            let mark = super::runtime_mark_svg(model, "");
            assert_ne!(
                mark, fallback,
                "`{model}` draws its own brand mark, not the sparkle"
            );
        }
    }

    /// An unknown model still draws something, and the Agent answers next.
    ///
    /// A model the tables do not know leaves the Agent's mark; an Agent they
    /// do not know either leaves the sparkle, so the chip is never blank.
    #[test]
    fn an_unknown_model_falls_back_to_the_agent_then_the_sparkle() {
        let sparkle = icon!("sparkles");
        let unknown_model = super::runtime_mark_svg("no-such-model-xyz", "");
        assert_eq!(unknown_model, sparkle, "nothing left to draw");

        let agent = super::runtime_mark_svg("no-such-model-xyz", "claude");
        assert_ne!(agent, sparkle, "the Agent's own mark answers second");
    }

    #[test]
    fn agent_mark_prefers_agent_identity_then_model_then_bot() {
        let bot =
            nsh_core::element::ImageSrc::svg_markup(include_str!("../../../assets/icons/bot.svg"));
        let claude = super::agent_mark_svg("claude", "Claude Code", "deepseek-chat");
        let deepseek_model = super::runtime_mark_svg("deepseek-chat", "");
        assert_ne!(claude, bot);
        assert_ne!(
            claude, deepseek_model,
            "known Agent identity wins over model brand on the new-session hero"
        );

        let custom_with_model = super::agent_mark_svg("custom-agent", "Custom", "deepseek-chat");
        assert_eq!(
            custom_with_model, deepseek_model,
            "unknown Agent falls back to the selected model's brand mark"
        );

        let unknown = super::agent_mark_svg("custom-agent", "Custom", "unknown-model");
        assert_eq!(unknown, bot);
    }

    #[test]
    fn palette_queries_match_slash_mention_and_skill_independently() {
        assert_eq!(super::slash_query("/"), Some(""));
        assert_eq!(super::slash_query("／"), Some(""));
        assert_eq!(super::slash_query(" /rev"), Some("rev"));
        assert_eq!(super::slash_query("\n/rev"), Some("rev"));
        assert_eq!(super::slash_query("/rev"), Some("rev"));
        assert_eq!(super::slash_query("hello /review"), Some("review"));
        assert_eq!(super::slash_query("帮我检查/rev"), Some("rev"));
        assert_eq!(super::slash_query("帮我检查 /"), Some(""));
        assert_eq!(super::slash_query("/review src/lib.rs"), None);
        assert_eq!(super::slash_query("/review @src/main.rs"), None);
        assert_eq!(super::slash_query("https://example.com/foo"), None);
        assert_eq!(super::slash_query("./local"), None);
        assert_eq!(super::slash_query("@/etc"), None);
        assert_eq!(super::slash_query("/review/"), None);
        assert_eq!(super::insert_slash(" /rev", "/review "), "/review ");
        assert_eq!(
            super::insert_slash("帮我检查 /rev", "/review "),
            "帮我检查 /review "
        );
        assert_eq!(
            super::insert_slash("帮我检查／rev", "/review "),
            "帮我检查/review "
        );

        assert_eq!(
            super::palette_query("check @crates/ui", super::PaletteKind::Mention),
            Some("crates/ui".to_owned())
        );
        assert_eq!(
            super::palette_query("帮我看看@", super::PaletteKind::Mention),
            Some(String::new())
        );
        assert_eq!(
            super::palette_query("帮我看看＠src/app.rs", super::PaletteKind::Mention),
            Some("src/app.rs".to_owned())
        );
        assert_eq!(
            super::palette_query("（@main", super::PaletteKind::Mention),
            Some("main".to_owned())
        );
        assert_eq!(
            super::palette_query("user@example.com", super::PaletteKind::Mention),
            None
        );
        assert_eq!(
            super::palette_query("@@", super::PaletteKind::Mention),
            None
        );
        assert_eq!(
            super::insert_mention("帮我看看＠src", "@src/main.rs "),
            "帮我看看@src/main.rs "
        );

        assert_eq!(
            super::palette_query("use $trel", super::PaletteKind::Skill),
            Some("trel".to_owned())
        );
        assert_eq!(
            super::palette_query("使用$audit", super::PaletteKind::Skill),
            Some("audit".to_owned())
        );
        assert_eq!(
            super::palette_query("使用＄audit", super::PaletteKind::Skill),
            Some("audit".to_owned())
        );
        assert_eq!(
            super::palette_query("foo$bar", super::PaletteKind::Skill),
            None
        );
        assert_eq!(super::insert_skill("使用＄aud", "$audit "), "使用$audit ");
        assert_eq!(
            super::palette_query("/review @src/main.rs", super::PaletteKind::Mention),
            Some("src/main.rs".to_owned())
        );

        let file = super::CommandEntry {
            id: "reference:file:src/main.rs".to_owned(),
            label: "@main.rs".to_owned(),
            description: "apps/mobile/src/main.rs".to_owned(),
            insertion: "@apps/mobile/src/main.rs ".to_owned(),
        };
        assert!(super::palette_entry_matches(&file, "mobile"));
        assert!(!super::palette_entry_matches(&file, "nonexistent"));
    }

    #[test]
    fn voice_gesture_zones_classify_vertical_drag_thresholds() {
        use super::{VoiceGestureZone, classify_voice_gesture};

        assert_eq!(classify_voice_gesture(0.0), VoiceGestureZone::FillDraft);
        assert_eq!(classify_voice_gesture(-20.0), VoiceGestureZone::FillDraft);
        assert_eq!(classify_voice_gesture(55.9), VoiceGestureZone::FillDraft);
        assert_eq!(classify_voice_gesture(56.0), VoiceGestureZone::Send);
        assert_eq!(classify_voice_gesture(100.0), VoiceGestureZone::Send);
        assert_eq!(classify_voice_gesture(131.9), VoiceGestureZone::Send);
        assert_eq!(classify_voice_gesture(132.0), VoiceGestureZone::Cancel);
        assert_eq!(classify_voice_gesture(240.0), VoiceGestureZone::Cancel);
    }

    #[test]
    fn predicted_input_is_long_detects_truncating_and_multiline_prompts() {
        use super::predicted_input_is_long;

        let available = 286.0;
        let font_size = 14.0;
        assert!(!predicted_input_is_long(
            "Run cargo test -p vibex-mobile-ui",
            available,
            font_size
        ));
        assert!(!predicted_input_is_long(
            "帮我跑一下测试",
            available,
            font_size
        ));
        assert!(predicted_input_is_long(
            "First line\nSecond line",
            available,
            font_size
        ));
        assert!(predicted_input_is_long(
            "Please inspect the mobile new-session screen spacing in dark mode and fix any overflow",
            available,
            font_size
        ));
        assert!(predicted_input_is_long(
            "帮我检查一下移动端新建会话页的边距问题，顺便看看深色模式下有没有对齐异常",
            available,
            font_size
        ));
    }

    #[test]
    fn queued_countdown_and_custom_minutes_format_and_parse_correctly() {
        use super::{format_queued_countdown, parse_custom_schedule_minutes};

        assert_eq!(format_queued_countdown(0), "00:00:00");
        assert_eq!(format_queued_countdown(90_000), "00:01:30");
        assert_eq!(format_queued_countdown(3_661_000), "01:01:01");
        assert_eq!(format_queued_countdown(90_060_000), "1d 01:01");

        assert_eq!(parse_custom_schedule_minutes("10"), Some(600));
        assert_eq!(parse_custom_schedule_minutes(" 45 "), Some(2_700));
        assert_eq!(parse_custom_schedule_minutes("0"), None);
        assert_eq!(parse_custom_schedule_minutes("-5"), None);
        assert_eq!(parse_custom_schedule_minutes("abc"), None);
        assert_eq!(parse_custom_schedule_minutes("525601"), None);
    }

    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    #[test]
    fn phone_control_banner_only_shows_for_controlling_active_session() {
        use super::phone_control_banner_visible;
        use crate::screens::settings::PhoneControlUiState;

        let active = PhoneControlUiState {
            display_active: true,
            control_state: "ai_active".to_owned(),
            active_session_id: Some("session_phone".to_owned()),
            ..Default::default()
        };
        assert!(phone_control_banner_visible(&active, Some("session_phone")));
        assert!(!phone_control_banner_visible(
            &active,
            Some("session_other")
        ));
        assert!(!phone_control_banner_visible(&active, None));

        let idle = PhoneControlUiState {
            display_active: true,
            control_state: "idle".to_owned(),
            active_session_id: Some("session_phone".to_owned()),
            ..Default::default()
        };
        assert!(!phone_control_banner_visible(&idle, Some("session_phone")));

        let closed = PhoneControlUiState {
            display_active: false,
            control_state: "ai_active".to_owned(),
            active_session_id: Some("session_phone".to_owned()),
            ..Default::default()
        };
        assert!(!phone_control_banner_visible(
            &closed,
            Some("session_phone")
        ));

        let unbound = PhoneControlUiState {
            display_active: true,
            control_state: "ai_active".to_owned(),
            active_session_id: None,
            ..Default::default()
        };
        assert!(!phone_control_banner_visible(
            &unbound,
            Some("session_phone")
        ));
    }

    #[test]
    fn attachment_thumbnail_state_classifies_ready_hydrating_and_non_image_items() {
        use super::{
            AttachmentItem, AttachmentThumbnailState, attachment_thumbnail_state, chip_attachments,
            has_chip_attachments, has_thumbnail_attachments,
        };

        let ready = AttachmentItem {
            id: "a1".to_owned(),
            label: "粘贴的图片.png".to_owned(),
            mime_type: "image/png".to_owned(),
            uri: "data:image/png;base64,iVBORw0KGgo=".to_owned(),
            thumbnail_uri: None,
        };
        assert_eq!(
            attachment_thumbnail_state(&ready),
            AttachmentThumbnailState::Ready
        );

        let file_backed = AttachmentItem {
            id: "a1-file".to_owned(),
            label: "shot.png".to_owned(),
            mime_type: "image/png".to_owned(),
            uri: "file:///cache/full-abc.png".to_owned(),
            thumbnail_uri: Some("file:///cache/thumb-abc.jpg".to_owned()),
        };
        assert_eq!(
            attachment_thumbnail_state(&file_backed),
            AttachmentThumbnailState::Ready
        );
        assert_eq!(
            file_backed.display_thumbnail_uri(),
            "file:///cache/thumb-abc.jpg"
        );

        let empty_data = AttachmentItem {
            id: "a2".to_owned(),
            label: "photo.jpg".to_owned(),
            mime_type: "image/jpeg".to_owned(),
            uri: "data:image/jpeg;base64,".to_owned(),
            thumbnail_uri: None,
        };
        assert_eq!(
            attachment_thumbnail_state(&empty_data),
            AttachmentThumbnailState::None
        );

        let hydrating = AttachmentItem {
            id: "a3".to_owned(),
            label: "粘贴的图片.png".to_owned(),
            mime_type: "image/png".to_owned(),
            uri: "vibex-inline-attachment://0".to_owned(),
            thumbnail_uri: None,
        };
        assert_eq!(
            attachment_thumbnail_state(&hydrating),
            AttachmentThumbnailState::Hydrating
        );

        let failed_cleared = AttachmentItem {
            id: "a4".to_owned(),
            label: "粘贴的图片.png".to_owned(),
            mime_type: "image/png".to_owned(),
            uri: String::new(),
            thumbnail_uri: None,
        };
        assert_eq!(
            attachment_thumbnail_state(&failed_cleared),
            AttachmentThumbnailState::None
        );

        let pdf = AttachmentItem {
            id: "a5".to_owned(),
            label: "spec.pdf".to_owned(),
            mime_type: "application/pdf".to_owned(),
            uri: "file:///repo/spec.pdf".to_owned(),
            thumbnail_uri: None,
        };
        assert_eq!(
            attachment_thumbnail_state(&pdf),
            AttachmentThumbnailState::None
        );

        // Ready & hydrating images render in the top thumbnail strip and omit redundant chips below.
        let image_only = vec![ready.clone(), hydrating.clone()];
        assert!(has_thumbnail_attachments(&image_only));
        assert!(!has_chip_attachments(&image_only));
        assert!(chip_attachments(&image_only).is_empty());

        // Non-image files & failed images stay visible as chips below the bubble.
        let mixed = vec![ready, hydrating, failed_cleared, pdf];
        assert!(has_thumbnail_attachments(&mixed));
        assert!(has_chip_attachments(&mixed));
        let chips = chip_attachments(&mixed);
        assert_eq!(chips.len(), 2);
        assert_eq!(chips[0].id, "a4");
        assert_eq!(chips[1].id, "a5");
    }

    #[test]
    fn viewed_image_card_size_preserves_aspect_ratio_and_never_upscales() {
        use super::viewed_image_card_size;

        // 4:3 large image shrinks within 260x180 while keeping 4:3 ratio (240x180).
        assert_eq!(
            viewed_image_card_size(Some((2048, 1536)), 320.0),
            (240.0, 180.0)
        );
        // Wide 16:9 image clamps by width to 260x146.
        assert_eq!(
            viewed_image_card_size(Some((3840, 2160)), 320.0),
            (260.0, 146.0)
        );
        // Narrow viewport clamps width cleanly.
        assert_eq!(
            viewed_image_card_size(Some((1600, 900)), 180.0),
            (180.0, 101.0)
        );
        // Small icon is never upscaled beyond its intrinsic pixels.
        assert_eq!(viewed_image_card_size(Some((64, 64)), 320.0), (64.0, 64.0));
        // Unknown dimensions produce a 16:10 fallback plate.
        assert_eq!(viewed_image_card_size(None, 320.0), (260.0, 163.0));
    }

    #[test]
    fn viewed_image_label_localizes_singular_plural_and_running_states() {
        use super::viewed_image_label_for_locale;
        use vibex_locale::locale::Locale;

        assert_eq!(
            viewed_image_label_for_locale(1, false, Locale::ZhCn),
            "已查看 1 张图像"
        );
        assert_eq!(
            viewed_image_label_for_locale(3, false, Locale::ZhCn),
            "已查看 3 张图像"
        );
        assert_eq!(
            viewed_image_label_for_locale(1, true, Locale::ZhCn),
            "正在查看 1 张图像"
        );
        assert_eq!(
            viewed_image_label_for_locale(2, true, Locale::ZhCn),
            "正在查看 2 张图像"
        );

        assert_eq!(
            viewed_image_label_for_locale(1, false, Locale::ZhTw),
            "已檢視 1 張圖像"
        );
        assert_eq!(
            viewed_image_label_for_locale(1, true, Locale::ZhTw),
            "正在檢視 1 張圖像"
        );

        assert_eq!(
            viewed_image_label_for_locale(1, false, Locale::En),
            "Viewed 1 image"
        );
        assert_eq!(
            viewed_image_label_for_locale(2, false, Locale::En),
            "Viewed 2 images"
        );
        assert_eq!(
            viewed_image_label_for_locale(1, true, Locale::En),
            "Viewing 1 image"
        );
        assert_eq!(
            viewed_image_label_for_locale(0, false, Locale::En),
            "Viewed 1 image"
        );
    }

    #[test]
    fn background_tasks_header_copy_formats_single_fallback_and_multi_task_summaries() {
        use super::{
            BackgroundTaskStatus, BackgroundTaskView, background_task_status_meta_for_locale,
            background_tasks_header_copy_for_locale,
        };
        use vibex_locale::locale::Locale;

        assert_eq!(
            background_tasks_header_copy_for_locale(&[], Locale::En),
            (String::new(), String::new())
        );

        let single = BackgroundTaskView {
            id: "bg-1".to_owned(),
            label: "Subagent".to_owned(),
            summary: "Explore workspace".to_owned(),
            status: BackgroundTaskStatus::Started,
            started_at_ms: 0,
        };
        assert_eq!(
            background_tasks_header_copy_for_locale(std::slice::from_ref(&single), Locale::En),
            ("Subagent".to_owned(), "Explore workspace".to_owned())
        );
        assert_eq!(
            background_task_status_meta_for_locale(&single, Locale::En),
            "Started"
        );

        let unlabeled = BackgroundTaskView {
            id: "bg-2".to_owned(),
            label: "   ".to_owned(),
            summary: "Indexing files".to_owned(),
            status: BackgroundTaskStatus::Running,
            started_at_ms: 1_000,
        };
        assert_eq!(
            background_tasks_header_copy_for_locale(std::slice::from_ref(&unlabeled), Locale::ZhCn),
            ("后台工作".to_owned(), "Indexing files".to_owned())
        );
        assert!(
            background_task_status_meta_for_locale(&unlabeled, Locale::ZhCn)
                .starts_with("进行中 · ")
        );

        let second = BackgroundTaskView {
            id: "bg-3".to_owned(),
            label: "Reviewer".to_owned(),
            summary: "Review diff".to_owned(),
            status: BackgroundTaskStatus::Running,
            started_at_ms: 2_000,
        };
        assert_eq!(
            background_tasks_header_copy_for_locale(&[single, second], Locale::En),
            (
                "Background work · 2".to_owned(),
                "Reviewer: Review diff".to_owned()
            )
        );
    }
}
