//! The session shell's flows, rendered headlessly through the real engine.
//!
//! The shell is mounted with a fixture host here: the sessions page opens, a
//! session opens its transcript, and the composer sends. The app's own wiring to the
//! remote backend is tested where that backend is available; these tests keep
//! the screen's behavior fixed as it grows.

use std::rc::Rc;

use nsh_core::prelude::*;
use nsh_engine::{EngineConfig, Root};
use nsh_testing::{DragOptions, Headless};
use vibex_mobile_ui::screens::connecting::ConnectionState;
use vibex_mobile_ui::screens::files::{FileEntry, FilePreview, FilePreviewKindView, FileSearchRow};
use vibex_mobile_ui::screens::git::{
    BranchRow, CommitDetailPreview, CommitRow, GitChangeRow, GitDiffPreview, GitRemoteActivity,
    WorktreeConflictRow, WorktreeOperationRow, WorktreeRow,
};
use vibex_mobile_ui::screens::new_session::{
    DirectoryEntry, NewSessionFilingChoice, NewSessionFilingTarget, ProjectBrowserHost,
    WorkspaceChoice,
};
use vibex_mobile_ui::screens::session::{
    self, ActivityDetail, ActivityGlyph, ActivityImagePreview, ActivityImageState, ActivityView,
    AttachmentItem, CommandEntry, ComposerHistoryEntry, ConversationState, EntryKind,
    GoalPhaseView, GoalView, PaletteStatus, PendingPermission, PendingQuestion, PermissionChoice,
    PermissionOption, PlanStepState, PlanStepView, PlanView, QuestionField, QuestionFieldKind,
    QueuedMessageView, RuntimeChoiceView, RuntimeOptionView, RuntimePickerHost, RuntimeSummaryView,
    SessionHost, SessionState, SessionSummary, SessionTerminalHost, SidebarRowKind, SidebarRowView,
    SidebarSectionKind, SidebarSectionView, SidebarTree, TimelineEntry, TokenUsageView,
    TurnFileChange,
};
use vibex_mobile_ui::screens::team::TeamTaskView;
use vibex_mobile_ui::screens::terminal::{
    Terminal, TerminalApi, TerminalChoice, TerminalSessionStopped,
};
use vibex_mobile_ui::theme;

const COMPOSER: &str = "text:/ commands @files & refs $skills";
/// The open session's own menu, on the conversation's header. Its name
/// carries the session's title after it.
const CONVERSATION_MENU: &str = "role:button[/^Conversation menu/]";
/// The control that starts a session, on the sessions page. The conversation's
/// header carries one of the same name, so the page says which.
const NEW_SESSION: &str = "id:sessions-page >> role:button[New session]";

/// Opens the find bar the way a reader does: from the open session's menu.
fn find_in_conversation(app: &mut Headless) {
    app.press(CONVERSATION_MENU).unwrap();
    app.press("role:button[Find in conversation]").unwrap();
    app.wait_for("text:Find in conversation").unwrap();
}

fn entry(id: &str, kind: EntryKind, title: &str, body: &str) -> TimelineEntry {
    TimelineEntry {
        id: id.to_owned(),
        kind,
        title: title.to_owned(),
        body: body.to_owned(),
        meta: String::new(),
        streaming: false,
        turn_id: id.to_owned(),
        expanded: false,
        expandable: false,
        attachments: Vec::new(),
        last_sequence: 0,
        started_at_ms: 0,
        ended_at_ms: 0,
        complete: true,
        ..TimelineEntry::default()
    }
}

fn sessions() -> Vec<SessionSummary> {
    vec![
        SessionSummary {
            id: "s1".to_owned(),
            title: "Good morning".to_owned(),
            agent: "Claude".to_owned(),
            meta: "2m".to_owned(),
            state: SessionState::Idle,
            terminal: false,
            project_id: "p1".to_owned(),
            project_name: "vibex".to_owned(),
            workspace_id: "w1".to_owned(),
            workspace_label: "main".to_owned(),
        },
        SessionSummary {
            id: "s2".to_owned(),
            title: "Fix the tests".to_owned(),
            agent: "Codex".to_owned(),
            meta: "1h".to_owned(),
            state: SessionState::Idle,
            terminal: false,
            project_id: "p1".to_owned(),
            project_name: "vibex".to_owned(),
            workspace_id: "w1".to_owned(),
            workspace_label: "main".to_owned(),
        },
    ]
}

fn transcript(session: &str) -> Vec<TimelineEntry> {
    match session {
        "s1" => vec![
            entry("s1:1", EntryKind::User, "", "Good morning"),
            entry(
                "s1:2",
                EntryKind::Agent,
                "Claude",
                "Morning. The build is green.",
            ),
            entry("s1:3", EntryKind::Tool, "cargo test", "Running 412 tests"),
        ],
        _ => vec![entry("s2:1", EntryKind::User, "", "Please fix the tests")],
    }
}

/// The shell over a fixture that behaves like the app's service for the parts
/// these tests cover.
#[component]
fn Shell() -> impl IntoElement {
    on_back_press(session::handle_back);
    session::session(host_with(None, None))
}

/// The same shell with a permission waiting for an answer.
#[component]
fn PermissionShell() -> impl IntoElement {
    session::session(host_with(
        Some(PendingPermission {
            request_id: "req_1".to_owned(),
            title: "Run cargo test?".to_owned(),
            details: vec!["Command: cargo test".to_owned()],
            options: vec![
                PermissionOption {
                    id: "approve".to_owned(),
                    label: "Allow".to_owned(),
                    choice: PermissionChoice::Allow,
                    provider_id: Some("approve".to_owned()),
                },
                PermissionOption {
                    id: "deny".to_owned(),
                    label: "Deny".to_owned(),
                    choice: PermissionChoice::Deny,
                    provider_id: Some("deny".to_owned()),
                },
            ],
        }),
        None,
    ))
}

/// The same shell with a question waiting for typed answers.
#[component]
fn QuestionShell() -> impl IntoElement {
    session::session(host_with(
        None,
        Some(PendingQuestion {
            request_id: "req_q".to_owned(),
            title: "Which branch?".to_owned(),
            message: "Pick the branch the Agent should work on.".to_owned(),
            fields: vec![QuestionField {
                id: "branch".to_owned(),
                title: "Branch".to_owned(),
                description: None,
                required: true,
                kind: QuestionFieldKind::Text { default: None },
            }],
        }),
    ))
}

/// A turn with a working fold and a picture in its user message.
#[component]
fn TurnShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let mut header = entry("h1", EntryKind::ProcessHeader, "Worked for 2s", "");
    let now = nsh_core::time::unix_ms() as i64;
    header.expanded = true;
    header.expandable = true;
    header.turn_id = "t1".to_owned();
    header.started_at_ms = now - 2_000;
    header.ended_at_ms = now;
    let mut user = entry("u1", EntryKind::User, "", "Look at this");
    user.turn_id = "t1".to_owned();
    user.last_sequence = 24;
    user.attachments = vec![AttachmentItem {
        id: "a1".to_owned(),
        label: "photo.jpg".to_owned(),
        mime_type: "image/jpeg".to_owned(),
        uri: "data:image/jpeg;base64,".to_owned(),
        thumbnail_uri: None,
    }];
    host.editable_sequence = signal(24);
    let preview = host.attachment_preview;
    host.on_open_attachment = Rc::new(move |item: &AttachmentItem| {
        preview.set(Some(item.clone()));
    });
    let mut tool = entry("t1", EntryKind::Tool, "cargo test", "Running");
    tool.expandable = true;
    let mut permission = entry(
        "p1",
        EntryKind::Permission,
        "Run cargo test?",
        "Command: cargo test",
    );
    permission.meta = "Allowed".to_owned();
    let mut changes = entry("c1", EntryKind::Changes, "1 file changed", "");
    changes.changed_files.push(TurnFileChange {
        path: "src/main.rs".to_owned(),
        row_id: tool.id.clone(),
        deleted: false,
    });
    // The answer is the turn's conclusion, so it is the row that carries the
    // actions; the process rows above it are the Agent's working notes.
    // A process row: the Agent thinking aloud between tool calls. It is prose
    // alone — no name above it, no actions under it.
    let mut process = entry(
        "pr1",
        EntryKind::Agent,
        "Claude",
        "Checking the build first.",
    );
    process.turn_id = "t1".to_owned();
    let mut answer = entry(
        "a1",
        EntryKind::Agent,
        "Claude",
        "![shot](https://example.com/shot.png)\nDone",
    );
    answer.conclusion = true;
    host.timeline = signal(vec![
        user, header, process, tool, permission, changes, answer,
    ]);
    session::session(host)
}

/// A shell with one authority folder.
#[component]
fn FolderShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sidebar_sections.set(vec![SidebarSectionView {
        kind: SidebarSectionKind::Folder,
        pinned: false,
        project_id: Some("p1".to_owned()),
        workspace_id: None,
        parent_id: None,
        depth: 0,
        collapsed: false,
        id: "folder-1".to_owned(),
        name: "Work".to_owned(),
        session_ids: vec!["s2".to_owned()],
        auto_archive_after_days: None,
        auto_continue: false,
    }]);
    session::session(host)
}

/// A shell whose first session is parked on the reader.
#[component]
fn WaitingShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sessions.update(|sessions| {
        if let Some(session) = sessions.first_mut() {
            session.state = SessionState::Waiting;
        }
    });
    session::session(host)
}

/// A title far wider than the drawer, for the ellipsis check.
const DRAWER_LONG_TITLE: &str =
    "A session title long enough that the drawer has to cut it with an ellipsis";

/// A shell whose first session has a title wider than the drawer.
#[component]
fn DrawerLongTitleShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sessions.update(|sessions| {
        if let Some(session) = sessions.first_mut() {
            session.title = DRAWER_LONG_TITLE.to_owned();
        }
    });
    session::session(host)
}

/// A shell with one session group.
#[component]
fn GroupShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sidebar_sections.set(vec![SidebarSectionView {
        kind: SidebarSectionKind::Group,
        pinned: false,
        project_id: Some("p1".to_owned()),
        workspace_id: None,
        parent_id: None,
        depth: 0,
        collapsed: false,
        id: "group-1".to_owned(),
        name: "Pair".to_owned(),
        session_ids: vec!["s1".to_owned(), "s2".to_owned()],
        auto_archive_after_days: None,
        auto_continue: false,
    }]);
    session::session(host)
}

/// A second title far wider than a group tab, so two adjacent tabs can be
/// checked for overflow into each other.
const GROUP_TAB_SECOND_LONG_TITLE: &str =
    "Another long session title that must stay inside its group switcher tab";

/// A shell with a session group whose member titles are wider than a tab.
#[component]
fn GroupLongTitleShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sessions.update(|sessions| {
        if let Some(first) = sessions.get_mut(0) {
            first.title = DRAWER_LONG_TITLE.to_owned();
        }
        if let Some(second) = sessions.get_mut(1) {
            second.title = GROUP_TAB_SECOND_LONG_TITLE.to_owned();
        }
    });
    host.sidebar_sections.set(vec![SidebarSectionView {
        kind: SidebarSectionKind::Group,
        pinned: false,
        project_id: Some("p1".to_owned()),
        workspace_id: None,
        parent_id: None,
        depth: 0,
        collapsed: false,
        id: "group-1".to_owned(),
        name: "Pair".to_owned(),
        session_ids: vec!["s1".to_owned(), "s2".to_owned()],
        auto_archive_after_days: None,
        auto_continue: false,
    }]);
    session::session(host)
}

/// A shell with a collapsed authority folder.
#[component]
fn CollapsedFolderShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sidebar_sections.set(vec![SidebarSectionView {
        kind: SidebarSectionKind::Folder,
        pinned: false,
        project_id: Some("p1".to_owned()),
        workspace_id: None,
        parent_id: None,
        depth: 0,
        collapsed: true,
        id: "folder-1".to_owned(),
        name: "Work".to_owned(),
        session_ids: vec!["s2".to_owned()],
        auto_archive_after_days: None,
        auto_continue: false,
    }]);
    session::session(host)
}

/// A shell with the active session pinned.
#[component]
fn PinnedShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.pinned.set(vec!["s1".to_owned()]);
    session::session(host)
}

/// A shell with its team sheet open.
#[component]
fn TeamShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.team_open.set(true);
    host.team_tasks.set(vec![
        TeamTaskView {
            id: "vibex://task/1".to_owned(),
            title: "Review the parser".to_owned(),
            phase: "Awaiting review".to_owned(),
            detail: "The child finished its changes.".to_owned(),
            can_accept: true,
            can_cancel: true,
            can_interrupt: true,
        },
        TeamTaskView {
            id: "vibex://task/2".to_owned(),
            title: "Port the tests".to_owned(),
            phase: "Active".to_owned(),
            detail: String::new(),
            can_accept: false,
            can_cancel: true,
            can_interrupt: true,
        },
    ]);
    session::session(host)
}

/// A shell with one discovered skill.
#[component]
fn SkillShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    host.skills = signal(vec![CommandEntry {
        id: "skill-1".to_owned(),
        label: "My skill".to_owned(),
        description: "A reusable skill".to_owned(),
        insertion: "$my-skill ".to_owned(),
    }]);
    session::session(host)
}

/// A shell with earlier prompts to recall.
#[component]
fn HistoryShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    host.history = signal(vec![ComposerHistoryEntry {
        id: "h1".to_owned(),
        text: "Ship it".to_owned(),
        sequence: 1,
    }]);
    host.history_open = signal(true);
    session::session(host)
}

/// A shell whose session has a runtime to change.
#[component]
fn RuntimeShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    host.runtime_summary = signal(Some(RuntimeSummaryView {
        agent_id: "claude".to_owned(),
        agent: "Claude".to_owned(),
        model_id: "claude-4".to_owned(),
        model: "Claude 4".to_owned(),
        reasoning: "High".to_owned(),
        mode: "Default".to_owned(),
        options_set: false,
        reasoning_set: true,
        mode_set: false,
        available: true,
    }));
    host.runtime_options = signal(vec![
        RuntimeOptionView {
            id: "0".to_owned(),
            agent_id: "claude".to_owned(),
            agent: "Claude".to_owned(),
            model: "Claude 4".to_owned(),
            detail: String::new(),
            selected: true,
            preferred: false,
            available: true,
            source_key: "provider:claude".to_owned(),
            source_label: "Pro".to_owned(),
            model_id: "claude-4".to_owned(),
        },
        RuntimeOptionView {
            id: "1".to_owned(),
            agent_id: "codex".to_owned(),
            agent: "Codex".to_owned(),
            model: "GPT-5".to_owned(),
            detail: String::new(),
            selected: false,
            preferred: false,
            available: true,
            source_key: "provider:codex".to_owned(),
            source_label: "Team".to_owned(),
            model_id: "gpt-5".to_owned(),
        },
        RuntimeOptionView {
            id: "2".to_owned(),
            agent_id: "codex".to_owned(),
            agent: "Codex".to_owned(),
            model: "o3".to_owned(),
            detail: String::new(),
            selected: false,
            preferred: false,
            available: true,
            source_key: "provider:openrouter".to_owned(),
            source_label: "OpenRouter".to_owned(),
            model_id: "openai/o3".to_owned(),
        },
    ]);
    host.agent_readiness = signal(std::collections::BTreeMap::from([
        (
            "claude".to_owned(),
            vibex_mobile_ui::screens::session::AgentReadinessView {
                origin_label: Some("Local CLI".to_owned()),
                plan_capsule: Some("Max".to_owned()),
                remaining_label: Some("72% left".to_owned()),
                reset_hint: Some("Resets in 2h".to_owned()),
                quota_tone: vibex_ui::AgentQuotaTone::Healthy,
                needs_sign_in: false,
            },
        ),
        (
            "codex".to_owned(),
            vibex_mobile_ui::screens::session::AgentReadinessView {
                origin_label: Some("Local CLI".to_owned()),
                plan_capsule: Some("Plus".to_owned()),
                remaining_label: Some("12% left".to_owned()),
                reset_hint: None,
                quota_tone: vibex_ui::AgentQuotaTone::Warning,
                needs_sign_in: false,
            },
        ),
    ]));
    host.runtime_reasoning = signal(vec![RuntimeChoiceView {
        value: "default".to_owned(),
        label: "Default".to_owned(),
        selected: false,
    }]);
    host.needs_continue = signal(true);
    host.token_usage = signal(Some(TokenUsageView {
        percent: Some(42),
        used: 42_000,
        size: 100_000,
        input: 10_000,
        output: 2_000,
    }));
    host.plan = signal(Some(PlanView {
        title: "Current plan".to_owned(),
        steps: vec![PlanStepView {
            title: "Inspect".to_owned(),
            state: PlanStepState::Running,
        }],
        completed: 0,
        current: 0,
    }));
    host.goal = signal(Some(GoalView {
        objective: "Ship P1".to_owned(),
        phase: GoalPhaseView::Active,
        progress: Some("2 rounds".to_owned()),
        can_pause: true,
        can_resume: false,
        can_clear: true,
    }));
    host.queued = signal(vec![QueuedMessageView {
        id: 1,
        text: "Hold this".to_owned(),
        attachment_count: 1,
        scheduled_at_ms: None,
        pending: false,
    }]);
    let runtime_open = signal(false);
    let close = runtime_open;
    host.runtime_open = runtime_open;
    host.on_open_runtime = Rc::new(move || runtime_open.set(true));
    host.on_close_runtime = Rc::new(move || close.set(false));
    session::session(host)
}

/// A transcript that knows it has older history, and is long enough to scroll.
#[component]
fn OlderShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    host.has_older = signal(true);
    // Enough turns to fill the viewport several times: a list that fits cannot
    // be scrolled, and the older page is asked for by scrolling.
    let mut entries = Vec::new();
    for index in 0..24 {
        // Each is a turn's answer, the row the reader came for.
        let mut answer = entry(
            &format!("s1:pad:{index}"),
            EntryKind::Agent,
            "Claude",
            &format!(
                "A paragraph of history, number {index}, long enough to take a row or two of the transcript."
            ),
        );
        answer.conclusion = true;
        entries.push(answer);
    }
    host.timeline = signal(entries);
    // The app's own seam: asking for the older page puts the strip up while the
    // page is in flight.
    let loading = signal(false);
    host.loading_older = loading;
    host.on_load_older = Rc::new(move || loading.set(true));
    session::session(host)
}

/// A short transcript that fits inside the viewport and therefore cannot scroll,
/// yet still has older pages on the server.
#[component]
fn ShortOlderShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let has_older = signal(true);
    let loading = signal(false);
    let mut latest = entry(
        "s1:latest",
        EntryKind::Agent,
        "Claude",
        "Latest collapsed tail.",
    );
    latest.conclusion = true;
    let timeline = signal(vec![latest]);
    let page = std::rc::Rc::new(std::cell::Cell::new(0u32));
    host.has_older = has_older;
    host.loading_older = loading;
    host.timeline = timeline;
    host.on_load_older = Rc::new(move || {
        loading.set(true);
        let step = page.get() + 1;
        page.set(step);
        spawn(async move {
            match step {
                1 => {
                    let mut middle = entry(
                        "s1:middle",
                        EntryKind::Agent,
                        "Claude",
                        "Middle turn that still fits.",
                    );
                    middle.conclusion = true;
                    timeline.update(|rows| rows.insert(0, middle));
                    loading.set(false);
                }
                _ => {
                    let earliest = entry(
                        "s1:earliest",
                        EntryKind::User,
                        "You",
                        "Earliest user prompt",
                    );
                    timeline.update(|rows| rows.insert(0, earliest));
                    has_older.set(false);
                    loading.set(false);
                }
            }
        });
    });
    session::session(host)
}

/// A short non-scrollable transcript whose older-page fetch fails transiently:
/// it must ask once and stop rather than spinning in a loop.
#[component]
fn ShortOlderFailingShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let has_older = signal(true);
    let loading = signal(false);
    let attempts = signal(0u32);
    let mut latest = entry(
        "s1:fail-latest",
        EntryKind::Agent,
        "Claude",
        "Only visible row",
    );
    latest.conclusion = true;
    host.has_older = has_older;
    host.loading_older = loading;
    host.timeline = signal(vec![latest]);
    host.on_load_older = Rc::new(move || {
        loading.set(true);
        attempts.update(|count| *count += 1);
        spawn(async move {
            loading.set(false);
        });
    });
    view()
        .flex_1()
        .child(session::session(host))
        .child(text(move || format!("older-attempts={}", attempts.get())))
}

/// The same shell while its runtime is unreachable and its transcript is on
/// screen: the conversation stays, with a reconnecting strip.
#[component]
fn OfflineTranscriptShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    host.connection = signal(ConnectionState::Offline);
    host.connection_error = signal(None);
    session::session(host)
}

/// The same shell while its runtime is unreachable.
#[component]
fn OfflineShell() -> impl IntoElement {
    let settings_opens = signal(0u32);
    let mut host = host_with(None, None);
    host.connection = signal(ConnectionState::Offline);
    host.connection_error = signal(Some(SharedString::from(
        "The runtime could not be reached.",
    )));
    host.timeline = signal(Vec::new());
    host.on_open_settings = Rc::new(move || settings_opens.update(|count| *count += 1));
    view()
        .size_full()
        .child(session::session(host))
        .child(text(move || {
            format!("offline-settings-opens={}", settings_opens.get())
        }))
}

fn sidebar_fixture(
    sessions: Signal<Vec<SessionSummary>>,
    active: Signal<Option<String>>,
    pinned: Signal<Vec<String>>,
    sections: Signal<Vec<SidebarSectionView>>,
) -> SidebarTree {
    let session_filters =
        signal(vibex_mobile_ui::screens::session::SidebarSessionFilters::default());
    let session_sort = signal(vibex_mobile_ui::screens::session::SidebarSessionSortMode::default());
    SidebarTree {
        rows: Rc::new(move |query| {
            let sessions = sessions.get();
            let sections = sections.get();
            let active = active.get();
            let pinned = pinned.get();
            let filters = session_filters.get();
            let sort = session_sort.get();
            let make_row = |session: &SessionSummary, indent: f32| SidebarRowView {
                id: session.id.clone(),
                title: session.title.clone(),
                detail: session.agent.clone(),
                metadata: session.meta.clone(),
                active: active.as_deref() == Some(&session.id),
                pinned: pinned.contains(&session.id),
                state: Some(session.state),
                indent,
                ..Default::default()
            };
            let query = query.to_lowercase();
            let matches = |session: &&SessionSummary| {
                if !session.title.to_lowercase().contains(&query) {
                    return false;
                }
                if !filters.narrowed() {
                    return true;
                }
                use vibex_mobile_ui::screens::session::SidebarSessionFilter;
                if filters.contains(SidebarSessionFilter::Today) && session.meta.ends_with('d') {
                    return false;
                }
                let posture_filters = filters.without(SidebarSessionFilter::Today);
                if !posture_filters.narrowed() {
                    return true;
                }
                (posture_filters.contains(SidebarSessionFilter::Running)
                    && session.state == SessionState::Running)
                    || (posture_filters.contains(SidebarSessionFilter::WaitingForYou)
                        && session.state == SessionState::Waiting)
                    || (posture_filters.contains(SidebarSessionFilter::Failed)
                        && session.state == SessionState::Failed)
                    || (posture_filters.contains(SidebarSessionFilter::Pinned)
                        && pinned.contains(&session.id))
            };
            let mut matched = sessions.iter().filter(matches).collect::<Vec<_>>();
            if sort == vibex_mobile_ui::screens::session::SidebarSessionSortMode::Title {
                matched.sort_by(|left, right| {
                    (!pinned.contains(&left.id))
                        .cmp(&!pinned.contains(&right.id))
                        .then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
                });
            }
            if filters.narrowed() && matched.is_empty() {
                return Vec::new();
            }
            let mut rows = vec![SidebarRowView {
                id: "p1".to_owned(),
                kind: SidebarRowKind::Project,
                title: "vibex".to_owned(),
                count: sessions.len(),
                ..Default::default()
            }];
            rows.extend(
                matched
                    .iter()
                    .copied()
                    .filter(|session| {
                        !sections
                            .iter()
                            .any(|section| section.session_ids.contains(&session.id))
                    })
                    .map(|session| make_row(session, 12.0)),
            );
            for section in sections {
                let members = matched
                    .iter()
                    .copied()
                    .filter(|session| section.session_ids.contains(&session.id))
                    .collect::<Vec<_>>();
                if filters.narrowed() && members.is_empty() {
                    continue;
                }
                rows.push(SidebarRowView {
                    id: section.id.clone(),
                    kind: if section.kind == SidebarSectionKind::Group {
                        SidebarRowKind::Group
                    } else {
                        SidebarRowKind::Folder
                    },
                    title: section.name,
                    collapsed: section.collapsed,
                    indent: 12.0,
                    ..Default::default()
                });
                if !section.collapsed {
                    rows.extend(
                        members
                            .into_iter()
                            // A folder's sessions hang one step in from it, as
                            // they do in the app: the step is what tells a
                            // folder's subtree from the rows around it.
                            .map(|session| {
                                make_row(
                                    session,
                                    12.0 + vibex_mobile_ui::theme::SIDEBAR_FOLDER_CHILD_INDENT,
                                )
                            }),
                    );
                }
            }
            rows
        }),
        detailed: signal(false),
        session_filters,
        session_sort,
        on_toggle_filter: Rc::new(move |filter| {
            session_filters.update(|filters| filters.flip(filter));
        }),
        on_clear_filters: Rc::new(move || {
            session_filters.set(Default::default());
        }),
        on_set_sort: Rc::new(move |sort| {
            session_sort.set(sort);
        }),
        on_toggle_hierarchy: Rc::new(|| {}),
        on_toggle_row: Rc::new(move |row| {
            sections.update(|sections| {
                if let Some(section) = sections.iter_mut().find(|section| section.id == row.id) {
                    section.collapsed = !section.collapsed;
                }
            })
        }),
        on_collapse_all: Rc::new(|| {}),
        on_reveal_active: Rc::new(|| {}),
        on_move_row: Rc::new(|_, _| {}),
        on_move_row_step: Rc::new(|_, _| {}),
        row_move_targets: Rc::new(|_| (false, false)),
        on_new_session: Rc::new(|_| {}),
        on_new_folder: Rc::new(|_| {}),
        batch_scope: Rc::new(move |row| {
            if row.kind == SidebarRowKind::Project {
                sessions
                    .with(|sessions| sessions.iter().map(|session| session.id.clone()).collect())
            } else {
                Vec::new()
            }
        }),
    }
}

/// One row of the files fixture: a directory or a file at `depth`.
fn file_row_fixture(path: &str, directory: bool, depth: usize, expanded: bool) -> FileEntry {
    FileEntry {
        path: path.to_owned(),
        name: path.rsplit('/').next().unwrap_or(path).to_owned(),
        directory,
        depth,
        expanded,
        loading: false,
        git: None,
        icon: Default::default(),
        ignored: false,
    }
}

fn host_with(pending: Option<PendingPermission>, question: Option<PendingQuestion>) -> SessionHost {
    let sessions = signal(sessions());
    let active = signal(Some("s1".to_owned()));
    let pinned = signal(Vec::new());
    let auto_continue_sessions = signal(Vec::new());
    let sidebar_sections = signal(Vec::<SidebarSectionView>::new());
    let folder_open = signal(false);
    let folder_name = signal(String::new());
    let move_open = signal(None::<String>);
    let timeline = signal(transcript("s1"));
    let draft = signal(String::new());
    let sending = signal(false);
    let error = signal(None::<SharedString>);
    let connection = signal(ConnectionState::Online);
    let connection_error = signal(None::<SharedString>);
    let has_older = signal(false);
    let loading_older = signal(false);
    let runtime_summary = signal(None);
    let runtime_options = signal(Vec::new());
    let runtime_reasoning = signal(Vec::new());
    let runtime_modes = signal(Vec::new());
    let runtime_features = signal(Vec::new());
    let git_amend = signal(false);
    let git_push_after = signal(false);
    let git_remote_busy = signal(None::<GitRemoteActivity>);
    let git_branches = signal(vec![BranchRow {
        name: "main".to_owned(),
        current: true,
        detail: "origin/main".to_owned(),
        ahead: 2,
        behind: 1,
    }]);
    let git_branch_menu = signal(false);
    let worktrees = signal(vec![WorktreeRow {
        id: "wt1".to_owned(),
        branch: "feature/tree".to_owned(),
        path: "/tmp/vibex-tree".to_owned(),
        status: "Active".to_owned(),
        can_archive: true,
        can_restore: false,
        can_merge: true,
        can_discard: false,
    }]);
    let worktree_menu = signal(false);
    let worktree_busy = signal(false);
    let worktree_error = signal(None::<SharedString>);
    let worktree_operations = signal(vec![WorktreeOperationRow {
        id: "op1".to_owned(),
        label: "feature/tree".to_owned(),
        status: "Needs resolution".to_owned(),
        can_continue: true,
        can_abort: true,
        conflicts: vec![WorktreeConflictRow {
            path: "src/lib.rs".to_owned(),
        }],
    }]);
    let runtime_open = signal(false);
    let runtime_busy = signal(false);
    let token_usage = signal(None);
    let needs_continue = signal(false);
    let team_open = signal(false);
    let team_tasks = signal(Vec::new());
    let team_busy = signal(false);
    let team_error = signal(None::<SharedString>);
    let attachment_preview = signal(None::<AttachmentItem>);
    let show_token_usage = signal(true);
    let show_plan_goal = signal(true);
    let show_generation_status = signal(true);
    let find_open = signal(false);
    let show_reasoning = signal(true);
    let auto_continue = signal(false);
    let plan = signal(None);
    let goal = signal(None);
    let history = signal(Vec::new());
    let history_open = signal(false);
    let queued = signal(Vec::new());
    let queue_paused = signal(false);
    let queue_manual = signal(false);
    let editable_sequence = signal(0);
    let schedule_open = signal(false);
    let scheduled = signal(false);
    let editing = signal(false);
    let runtime = signal(Some(SharedString::from("desktop · reachable")));
    let pending = signal(pending);
    let question = signal(question);
    let resolving = signal(false);
    let commands = signal(Vec::new());
    let mentions = signal(Vec::new());
    let skills = signal(Vec::new());
    let new_title = signal(String::new());
    let new_prompt = signal(String::new());
    let new_attachments = signal(Vec::new());
    let attachments = signal(Vec::new());
    let on_attach_image = Rc::new(move || {
        attachments.update(|items| {
            items.push(AttachmentItem {
                id: "attachment-1".to_owned(),
                label: "photo.jpg".to_owned(),
                mime_type: "image/jpeg".to_owned(),
                uri: "data:image/jpeg;base64,".to_owned(),
                thumbnail_uri: None,
            });
        });
    });
    let on_remove_attachment = Rc::new(move |id: &str| {
        attachments.update(|items| items.retain(|item| item.id != id));
    });
    let terminal_open = signal(false);
    let terminal_title = signal(Some(SharedString::from("Terminal")));
    let terminal_error = signal(None::<SharedString>);
    let terminal_ref = component_ref::<Terminal>();
    let terminal_choices = signal(vec![
        TerminalChoice {
            id: "t1".to_owned(),
            title: "Terminal".to_owned(),
            status: "running".to_owned(),
        },
        TerminalChoice {
            id: "t2".to_owned(),
            title: "Build".to_owned(),
            status: "running".to_owned(),
        },
    ]);
    let terminal_id = signal(Some("t1".to_owned()));
    let on_select_terminal = Rc::new(move |id: &str| {
        if let Some(choice) = terminal_choices.with(|choices| {
            choices
                .iter()
                .find(|choice| choice.id == id)
                .map(|choice| choice.title.clone())
        }) {
            terminal_title.set(Some(choice.into()));
            terminal_id.set(Some(id.to_owned()));
        }
    });
    let files_open = signal(false);
    let files_entries = signal(vec![
        FileEntry {
            path: "src".to_owned(),
            name: "src".to_owned(),
            directory: true,
            depth: 1,
            expanded: false,
            loading: false,
            git: None,
            icon: Default::default(),
            ignored: false,
        },
        FileEntry {
            path: "README.md".to_owned(),
            name: "README.md".to_owned(),
            directory: false,
            depth: 1,
            expanded: false,
            loading: false,
            git: None,
            icon: Default::default(),
            ignored: false,
        },
    ]);
    let files_preview = signal(None::<FilePreview>);
    let files_path = signal(None::<String>);
    let files_search = signal(vec![FileSearchRow {
        path: "src/main.rs".to_owned(),
        name: "main.rs".to_owned(),
        line: Some(3),
        snippet: "hello".to_owned(),
    }]);
    let files_error = signal(None::<SharedString>);
    let on_open_dir = Rc::new(move |path: &str| {
        files_entries.update(|rows| {
            let Some(index) = rows.iter().position(|row| row.path == path) else {
                return;
            };
            rows[index].expanded = !rows[index].expanded;
            if rows[index].expanded {
                rows.insert(
                    index + 1,
                    FileEntry {
                        path: "src/main.rs".to_owned(),
                        name: "main.rs".to_owned(),
                        directory: false,
                        depth: 2,
                        expanded: false,
                        loading: false,
                        git: None,
                        icon: Default::default(),
                        ignored: false,
                    },
                );
            } else {
                rows.remove(index + 1);
            }
        });
    });
    let on_open_file = Rc::new(move |path: &str, line| {
        let markdown = path.ends_with(".md");
        files_path.set(Some(path.to_owned()));
        files_preview.set(Some(FilePreview {
            title: path.rsplit('/').next().unwrap_or(path).to_owned(),
            body: if markdown {
                "# Hello".to_owned()
            } else {
                "fn main() {\n    let greeting = \"hello\";\n    println!(\"{greeting}\");\n}"
                    .to_owned()
            },
            truncated: false,
            language: if markdown { "markdown" } else { "rust" }.to_owned(),
            kind: if markdown {
                FilePreviewKindView::Markdown
            } else {
                FilePreviewKindView::Text
            },
            image_uri: None,
            line,
        }));
    });
    let on_files_back = Rc::new(move || {
        files_preview.set(None);
        files_path.set(None);
    });
    let git_open = signal(false);
    let git_branch = signal(Some(SharedString::from("main")));
    let git_changes = signal(vec![GitChangeRow {
        path: "src/main.rs".to_owned(),
        name: "main.rs".to_owned(),
        directory: false,
        depth: 0,
        expanded: false,
        segments: Vec::new(),
        selection: Default::default(),
        status: "M".to_owned(),
        staged: false,
        unstaged: true,
        additions: 3,
        deletions: 1,
    }]);
    let git_diff = signal(None::<GitDiffPreview>);
    let git_error = signal(None::<SharedString>);
    let on_open_git_diff = Rc::new(move |path: &str, _staged: bool| {
        git_diff.set(Some(GitDiffPreview {
            title: path.to_owned(),
            body: "diff --git a/src/main.rs b/src/main.rs".to_owned(),
            truncated: false,
            path: path.to_owned(),
            staged: false,
        }));
    });
    let on_git_back = Rc::new(move || git_diff.set(None));
    let git_selected = signal(vec!["src/main.rs".to_owned()]);
    let git_message = signal(String::new());
    let git_committing = signal(false);
    let initial_commits = vec![CommitRow {
        hash: "abc123".to_owned(),
        short_hash: "abc123".to_owned(),
        subject: "Initial commit".to_owned(),
        detail: "Ada".to_owned(),
        authored_at_ms: Some(1_700_000_000_000),
    }];
    let git_history = signal(initial_commits.clone());
    let git_show_history = signal(false);
    let git_history_more = signal(false);
    let git_history_loading = signal(false);
    let git_history_query = signal(String::new());
    let git_commit_detail = signal(None::<CommitDetailPreview>);
    let on_open_git_commit = Rc::new(move |hash: &str| {
        git_commit_detail.set(Some(CommitDetailPreview {
            title: hash.to_owned(),
            body: "commit detail body".to_owned(),
            truncated: false,
            subject: "Initial commit".to_owned(),
            message_body: "Detailed explanation of the commit\nwith a second line.".to_owned(),
            author: "Ada".to_owned(),
            authored_at: "2026-11-26 20:00".to_owned(),
            files: Vec::new(),
        }));
    });
    let on_revert_git = Rc::new(move |_path: &str| git_diff.set(None));
    let on_commit_git = Rc::new(move || {
        if !git_message.get_untracked().trim().is_empty() {
            git_message.set(String::new());
        }
    });
    let on_toggle_git_history = Rc::new(move || {
        git_show_history.set(!git_show_history.get_untracked());
    });
    // The real service asks the runtime, which filters the whole history; the
    // fixture answers from the rows it holds.
    let all_git_history = git_history;
    let on_search_git_history = Rc::new(move |query: &str| {
        git_history_query.set(query.to_owned());
        let needle = query.trim().to_lowercase();
        git_history.set(
            all_git_history
                .get_untracked()
                .into_iter()
                .filter(|commit| {
                    needle.is_empty()
                        || commit.subject.to_lowercase().contains(&needle)
                        || commit.detail.to_lowercase().contains(&needle)
                        || commit.short_hash.to_lowercase().contains(&needle)
                        || commit.hash.to_lowercase().contains(&needle)
                })
                .collect(),
        );
    });
    let on_stage = Rc::new(move |path: &str| {
        git_changes.update(|changes| {
            if let Some(change) = changes.iter_mut().find(|change| change.path == path) {
                change.staged = true;
            }
        });
    });
    let on_unstage = Rc::new(move |path: &str| {
        git_changes.update(|changes| {
            if let Some(change) = changes.iter_mut().find(|change| change.path == path) {
                change.staged = false;
            }
        });
    });
    let session_actions = signal(None::<String>);
    let session_rename = signal(String::new());
    let session_busy = signal(false);
    let on_session_menu = Rc::new(move |id: &str, title: &str| {
        session_rename.set(title.to_owned());
        session_actions.set(Some(id.to_owned()));
    });
    let on_rename_session = Rc::new(move || {
        let Some(id) = session_actions.get_untracked() else {
            return;
        };
        let title = session_rename.get_untracked();
        sessions.update(|sessions| {
            if let Some(session) = sessions.iter_mut().find(|session| session.id == id) {
                session.title = title.clone();
            }
        });
        session_actions.set(None);
    });
    let on_archive_session = Rc::new(move || {
        let Some(id) = session_actions.get_untracked() else {
            return;
        };
        sessions.update(|sessions| sessions.retain(|session| session.id != id));
        session_actions.set(None);
    });
    let on_delete_session = Rc::new(move || {
        let Some(id) = session_actions.get_untracked() else {
            return;
        };
        sessions.update(|sessions| sessions.retain(|session| session.id != id));
        session_actions.set(None);
    });
    let new_session_open = signal(false);
    let new_workspaces = signal(vec![WorkspaceChoice {
        id: "w1".to_owned(),
        project_id: "p1".to_owned(),
        name: "Vibex".to_owned(),
        detail: "/code/vibex".to_owned(),
    }]);
    let new_workspace = signal(Some("w1".to_owned()));
    let new_filing_choices = signal(Vec::<NewSessionFilingChoice>::new());
    let new_filing_target = signal(None::<NewSessionFilingTarget>);
    let new_runtime_open = signal(false);
    let new_runtime_summary = signal(Some(RuntimeSummaryView {
        agent_id: "claude".to_owned(),
        agent: "Claude".to_owned(),
        model_id: "claude-sonnet-4".to_owned(),
        model: "Sonnet".to_owned(),
        reasoning: "Default".to_owned(),
        mode: "Default".to_owned(),
        options_set: false,
        reasoning_set: false,
        mode_set: false,
        available: true,
    }));
    let new_runtime_options = signal(vec![
        RuntimeOptionView {
            id: "0".to_owned(),
            agent_id: "claude".to_owned(),
            agent: "Claude".to_owned(),
            model: "Sonnet".to_owned(),
            detail: String::new(),
            selected: true,
            preferred: false,
            available: true,
            source_key: "provider:claude".to_owned(),
            source_label: "Pro".to_owned(),
            model_id: "claude-sonnet-4".to_owned(),
        },
        RuntimeOptionView {
            id: "1".to_owned(),
            agent_id: "codex".to_owned(),
            agent: "Codex".to_owned(),
            model: "GPT-5".to_owned(),
            detail: String::new(),
            selected: false,
            preferred: false,
            available: true,
            source_key: "provider:codex".to_owned(),
            source_label: "Team".to_owned(),
            model_id: "gpt-5".to_owned(),
        },
    ]);
    let new_runtime_reasoning = signal(vec![
        RuntimeChoiceView {
            value: "default".to_owned(),
            label: "Default".to_owned(),
            selected: true,
        },
        RuntimeChoiceView {
            value: "high".to_owned(),
            label: "High".to_owned(),
            selected: false,
        },
    ]);
    let new_runtime = RuntimePickerHost {
        summary: new_runtime_summary,
        options: new_runtime_options,
        readiness: signal(std::collections::BTreeMap::new()),
        reasoning: new_runtime_reasoning,
        modes: signal(Vec::new()),
        features: signal(Vec::new()),
        open: new_runtime_open,
        busy: signal(false),
        on_open: Rc::new(move || new_runtime_open.set(true)),
        on_close: Rc::new(move || new_runtime_open.set(false)),
        on_choose_agent: None,
        on_choose_runtime: Rc::new(move |id: &str| {
            let mut chosen = None;
            new_runtime_options.update(|options| {
                for option in options.iter_mut() {
                    option.selected = option.id == id;
                    if option.selected {
                        chosen = Some(option.clone());
                    }
                }
            });
            if let Some(option) = chosen {
                new_runtime_summary.update(|summary| {
                    if let Some(summary) = summary.as_mut() {
                        summary.agent_id = option.agent_id;
                        summary.agent = option.agent;
                        summary.model_id = option.model_id;
                        summary.model = option.model;
                    }
                });
            }
        }),
        on_choose_reasoning: Rc::new(move |value: &str| {
            let mut label = "Default".to_owned();
            new_runtime_reasoning.update(|choices| {
                for choice in choices.iter_mut() {
                    choice.selected = choice.value == value;
                    if choice.selected {
                        label = choice.label.clone();
                    }
                }
            });
            new_runtime_summary.update(|summary| {
                if let Some(summary) = summary.as_mut() {
                    summary.reasoning = label;
                    summary.reasoning_set = value != "default";
                }
            });
        }),
        on_choose_mode: Rc::new(|_| {}),
        on_choose_feature: Rc::new(|_, _| {}),
    };
    let new_busy = signal(false);
    let new_error = signal(None::<SharedString>);
    let new_worktree_branch = signal(String::new());
    let new_base_ref = signal(String::new());
    let project_dirs = signal(vec![DirectoryEntry {
        name: "demo".to_owned(),
        path: "/workspace/demo".to_owned(),
    }]);
    let project_browser_open = signal(false);
    let project_dir_path = signal(Some("/workspace".to_owned()));
    let project_dir_parent = signal(None);
    // Two roots, as a runtime configured with more than its home offers: the
    // sheet lists them so the reader can jump between them.
    let project_roots = signal(vec!["/workspace".to_owned(), "/srv/projects".to_owned()]);
    let on_create_worktree_session = Rc::new(move || {
        if new_worktree_branch.get_untracked().trim().is_empty() {
            return;
        }
        sessions.update(|sessions| {
            sessions.insert(
                0,
                SessionSummary {
                    id: "s4".to_owned(),
                    title: "Worktree session".to_owned(),
                    agent: "Claude".to_owned(),
                    meta: "now".to_owned(),
                    state: SessionState::Idle,
                    terminal: false,
                    project_id: "p1".to_owned(),
                    project_name: "vibex".to_owned(),
                    workspace_id: "w1".to_owned(),
                    workspace_label: "main".to_owned(),
                },
            );
        });
        active.set(Some("s4".to_owned()));
        timeline.set(transcript("s4"));
        new_session_open.set(false);
    });
    let on_create_session = Rc::new(move || {
        sessions.update(|sessions| {
            sessions.insert(
                0,
                SessionSummary {
                    id: "s3".to_owned(),
                    title: "Created session".to_owned(),
                    agent: "Claude".to_owned(),
                    meta: "now".to_owned(),
                    state: SessionState::Idle,
                    terminal: false,
                    project_id: "p1".to_owned(),
                    project_name: "vibex".to_owned(),
                    workspace_id: "w1".to_owned(),
                    workspace_label: "main".to_owned(),
                },
            );
        });
        active.set(Some("s3".to_owned()));
        timeline.set(transcript("s3"));
        new_session_open.set(false);
    });

    let select = Rc::new(move |id: &str| {
        active.set(Some(id.to_owned()));
        timeline.set(transcript(id));
    });
    let send = Rc::new(move |text: &str| {
        draft.set(String::new());
        let sequence = timeline.with(|timeline| timeline.len() + 1);
        let body = if text.is_empty() {
            "sent an attachment".to_owned()
        } else {
            text.to_owned()
        };
        timeline.update(|timeline| {
            timeline.push(entry(
                &format!("sent:{sequence}"),
                EntryKind::User,
                "",
                &body,
            ))
        });
    });
    let on_permission = Rc::new(move |_: &str, _: &PermissionOption| {
        pending.set(None);
    });
    let on_question = Rc::new(move |_: &str, _| {
        question.set(None);
    });
    let on_mention_query = Rc::new(move |_: &str| {
        mentions.set(vec![CommandEntry {
            id: "file:src/main.rs".to_owned(),
            label: "src/main.rs".to_owned(),
            description: "Workspace file".to_owned(),
            insertion: "@src/main.rs ".to_owned(),
        }]);
    });
    let on_command_query = Rc::new(move |_: &str| {
        commands.set(vec![CommandEntry {
            id: "review".to_owned(),
            label: "Review changes".to_owned(),
            description: "Ask the Agent to review the working tree".to_owned(),
            insertion: "/review ".to_owned(),
        }]);
    });
    let on_skill_query = Rc::new(move |_: &str| {
        skills.set(vec![CommandEntry {
            id: "skill:audit".to_owned(),
            label: "$audit".to_owned(),
            description: "Run repository audit skill".to_owned(),
            insertion: "$audit ".to_owned(),
        }]);
    });
    let on_open_terminal = Rc::new(move || terminal_open.set(true));
    let on_new_session = Rc::new(move || new_session_open.set(true));
    let on_interrupt = Rc::new(move || {
        sessions.update(|sessions| {
            if let Some(session) = sessions.first_mut() {
                session.state = SessionState::Idle;
            }
        });
    });
    SessionHost {
        sessions,
        active,
        pinned,
        auto_continue_sessions,
        sidebar: sidebar_fixture(sessions, active, pinned, sidebar_sections),
        on_set_session_auto_continue: Rc::new(|_, _| {}),
        sidebar_sections,
        folder_open,
        folder_name,
        on_open_folder: Rc::new(move || folder_open.set(true)),
        on_open_subfolder: Rc::new(|_| {}),
        on_close_folder: Rc::new(move || folder_open.set(false)),
        on_create_folder: Rc::new(|| {}),
        on_rename_folder: Rc::new(|_, _| {}),
        on_archive_folder: Rc::new(|_| {}),
        on_delete_folder: Rc::new(|_| {}),
        on_rename_group: Rc::new(|_, _| {}),
        on_archive_group: Rc::new(|_| {}),
        on_delete_group: Rc::new(|_| {}),
        on_set_group_members: Rc::new(|_, _| {}),
        on_set_group_pinned: Rc::new(|_, _| {}),
        on_set_group_auto_continue: Rc::new(|_, _| {}),
        on_create_group: Rc::new(|_, _| {}),
        move_open,
        on_open_move: Rc::new(move || {
            if let Some(id) = session_actions.get_untracked() {
                move_open.set(Some(id));
            }
        }),
        on_close_move: Rc::new(move || move_open.set(None)),
        on_move_session: Rc::new(|_, _| {}),
        on_toggle_pin: Rc::new(|_| {}),
        timeline,
        conversation: signal(ConversationState::Ready),
        draft,
        sending,
        error,
        connection,
        connection_error,
        has_older,
        loading_older,
        timeline_syncing: signal(false),
        runtime_summary,
        runtime_options,
        agent_readiness: signal(std::collections::BTreeMap::new()),
        runtime_reasoning,
        runtime_modes,
        runtime_features,
        runtime_open,
        runtime_busy,
        token_usage,
        needs_continue,
        on_continue_turn: Rc::new(|| {}),
        team_open,
        team_tasks,
        team_busy,
        team_error,
        on_open_team: Rc::new(|| {}),
        on_close_team: Rc::new(|| {}),
        on_refresh_team: Rc::new(|| {}),
        on_accept_team: Rc::new(|_| {}),
        on_cancel_team: Rc::new(|_| {}),
        on_interrupt_team: Rc::new(|_| {}),
        attachment_preview,
        on_open_attachment: Rc::new(|_| {}),
        on_close_attachment: Rc::new(|| {}),
        show_token_usage,
        show_plan_goal,
        show_generation_status,
        find_open,
        show_reasoning,
        auto_continue,
        on_toggle_auto_continue: Rc::new(|| {}),
        on_toggle_find: Rc::new(move || find_open.update(|open| *open = !*open)),
        plan,
        goal,
        background_tasks: signal(Vec::new()),
        predicted_input: signal(None),
        history,
        history_open,
        queued,
        queue_paused,
        queue_manual,
        on_toggle_queue_manual: Rc::new(move || queue_manual.update(|manual| *manual = !*manual)),
        editable_sequence,
        editing,
        on_edit_message: Rc::new(|_, _| {}),
        on_cancel_edit: Rc::new(|| {}),
        on_replace_message: Rc::new(|_| {}),
        on_send_queued: Rc::new(|_| {}),
        on_remove_queued: Rc::new(|_| {}),
        on_move_queued: Rc::new(|_, _| {}),
        on_edit_queued: Rc::new(|_, _| {}),
        on_schedule_queued: Rc::new(|_, _| {}),
        schedule_open,
        scheduled,
        on_open_schedule: Rc::new(move || schedule_open.set(true)),
        on_close_schedule: Rc::new(move || schedule_open.set(false)),
        on_schedule: Rc::new(move |_| {
            schedule_open.set(false);
            scheduled.set(true);
        }),
        on_cancel_schedule: Rc::new(move || scheduled.set(false)),
        on_clear_queue: Rc::new(|| {}),
        on_toggle_queue_paused: Rc::new(|| {}),
        on_open_history: Rc::new(|| {}),
        on_close_history: Rc::new(|| {}),
        on_recall_history: Rc::new(|_| {}),
        on_goal_control: Rc::new(|_| {}),
        on_open_runtime: Rc::new(|| {}),
        on_close_runtime: Rc::new(|| {}),
        on_choose_runtime: Rc::new(|_| {}),
        on_choose_reasoning: Rc::new(|_| {}),
        on_choose_mode: Rc::new(|_| {}),
        on_choose_feature: Rc::new(|_, _| {}),
        on_retry: Rc::new(|| {}),
        runtime,
        pending,
        question,
        ui_surface: signal(None),
        commands,
        commands_status: signal(PaletteStatus::Idle),
        mentions,
        mentions_status: signal(PaletteStatus::Idle),
        skills,
        skills_status: signal(PaletteStatus::Idle),
        on_skill_query,
        on_arm_entry: Rc::new(|_| {}),
        attachments,
        on_attach_image,
        on_attach_camera: Rc::new(|| {}),
        on_attach_file: Rc::new(|| {}),
        on_remove_attachment,
        resolving,
        on_select: select,
        on_send: send,
        on_refresh: Rc::new(|| {}),
        on_disconnect: Rc::new(|| {}),
        on_permission,
        on_question,
        on_ui_surface: Rc::new(|_| {}),
        on_command_query,
        on_mention_query,
        on_new_session,
        on_new_project: Rc::new(move || project_browser_open.set(true)),
        on_open_settings: Rc::new(|| {}),
        on_toggle_turn: Rc::new(|_| {}),
        on_reveal_row: Rc::new(|_, _| {}),
        on_toggle_detail: Rc::new(|_, _| {}),
        on_retry_activity_image: Rc::new(|_, _| {}),
        on_fork: Rc::new(|_| {}),
        on_load_older: Rc::new(|| {}),
        session_terminal: SessionTerminalHost {
            visible: signal(false),
            title: signal(Some("Agent terminal".into())),
            error: signal(None),
            term_ref: component_ref::<Terminal>(),
            active: signal(Some("session-term-1".to_owned())),
            busy: signal(false),
            output_revision: signal(0),
            stopped: signal(None),
            restarting: signal(false),
            on_data: Rc::new(|_| {}),
            on_resize: Rc::new(|_, _| {}),
            on_title: Rc::new(|_| {}),
            on_retry: Rc::new(|| {}),
            on_restart: Rc::new(|| {}),
        },
        terminal_open,
        terminal_visible: signal(false),
        terminal_title,
        terminal_error,
        terminal_ref,
        on_open_terminal,
        on_terminal_data: Rc::new(|_| {}),
        on_terminal_resize: Rc::new(|_, _| {}),
        on_terminal_title: Rc::new(|_| {}),
        on_interrupt,
        on_switch_runtime: Rc::new(|| {}),
        terminal_choices,
        terminal_id,
        terminal_busy: signal(false),
        terminal_output_revision: signal(0),
        on_retry_terminal: Rc::new(|| {}),
        on_kill_terminal: Rc::new(move |id| {
            terminal_choices.update(|choices| choices.retain(|choice| choice.id != id));
        }),
        on_select_terminal,
        on_new_terminal: Rc::new(|| {}),
        files_open,
        files_entries,
        files_search,
        files_searching: signal(false),
        files_path,
        on_search_files: Rc::new(|_, _| {}),
        files_preview,
        files_error,
        on_open_files: Rc::new(move || files_open.set(true)),
        on_refresh_files: Rc::new(|| {}),
        on_collapse_files: {
            // The real service flips every folder open or closed; the fixture
            // keeps the same two-way behavior over its own rows.
            let entries = files_entries;
            Rc::new(move || {
                let expand = !entries
                    .get_untracked()
                    .iter()
                    .filter(|row| row.directory)
                    .all(|row| row.expanded);
                entries.set(if expand {
                    vec![
                        file_row_fixture("src", true, 1, true),
                        file_row_fixture("src/main.rs", false, 2, false),
                        file_row_fixture("README.md", false, 1, false),
                    ]
                } else {
                    vec![
                        file_row_fixture("src", true, 1, false),
                        file_row_fixture("README.md", false, 1, false),
                    ]
                });
            })
        },
        on_open_dir,
        on_open_file,
        on_files_back,
        git_open,
        git_branch,
        git_totals: signal((3, 1)),
        git_changes,
        git_diff,
        git_error,
        on_open_git: Rc::new(move || git_open.set(true)),
        on_open_git_diff,
        on_stage_git: on_stage,
        on_unstage_git: on_unstage,
        git_selected,
        on_toggle_git_selection: Rc::new(move |_| {
            git_selected.update(|paths| {
                if paths.is_empty() {
                    paths.push("src/main.rs".to_owned());
                } else {
                    paths.clear();
                }
            });
        }),
        on_toggle_git_directory: Rc::new(|_| {}),
        on_toggle_git_directories: Rc::new(|| {}),
        on_revert_git_selection: Rc::new(move |paths| {
            git_changes.update(|rows| rows.retain(|row| !paths.iter().any(|p| p == &row.path)));
            git_selected.update(|selected| selected.retain(|p| !paths.iter().any(|r| r == p)));
        }),
        git_message,
        git_committing,
        git_amend,
        git_push_after,
        git_remote_busy,
        git_remote_sync_prompt: signal(None),
        git_branches,
        git_branch_menu,
        on_open_git_branches: Rc::new(move || git_branch_menu.set(true)),
        on_close_git_branches: Rc::new(move || git_branch_menu.set(false)),
        on_select_git_branch: Rc::new(|_| {}),
        worktrees,
        worktree_menu,
        worktree_busy,
        worktree_operations,
        worktree_error,
        on_open_worktrees: Rc::new(move || worktree_menu.set(true)),
        on_close_worktrees: Rc::new(move || worktree_menu.set(false)),
        on_archive_worktree: Rc::new(|_| {}),
        on_merge_worktree: Rc::new(|_| {}),
        on_discard_worktree: Rc::new(|_| {}),
        on_continue_worktree: Rc::new(|_| {}),
        on_abort_worktree: Rc::new(|_| {}),
        on_resolve_worktree: Rc::new(|_, _, _| {}),
        on_restore_worktree: Rc::new(|_| {}),
        on_toggle_git_amend: Rc::new(|| {}),
        on_toggle_git_push_after: Rc::new(|| {}),
        on_prime_git: Rc::new(|| {}),
        on_git_push: Rc::new(move || git_remote_busy.set(Some(GitRemoteActivity::Push))),
        on_git_pull: Rc::new(move || git_remote_busy.set(Some(GitRemoteActivity::Pull))),
        on_git_pull_with_strategy: Rc::new(move |_| {
            git_remote_busy.set(Some(GitRemoteActivity::Pull));
        }),
        on_git_pull_and_push: Rc::new(move |_| {
            git_remote_busy.set(Some(GitRemoteActivity::Push));
        }),
        on_dismiss_git_remote_sync_prompt: Rc::new(|| {}),
        on_git_fetch: Rc::new(move || git_remote_busy.set(Some(GitRemoteActivity::Fetch))),
        git_history,
        git_show_history,
        git_history_more,
        git_history_loading,
        git_history_query,
        git_commit_detail,
        on_commit_git,
        on_toggle_git_history,
        on_load_more_git_history: Rc::new(|| {}),
        on_search_git_history,
        on_open_git_commit,
        on_revert_git,
        on_git_back,
        on_refresh_git: Rc::new(|| {}),
        #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
        phone_control: None,
        notification_setup: None,
        voice: None,
        bot: vibex_mobile_ui::screens::session::BotSessionHost::inert(),
        forge: vibex_mobile_ui::screens::forge::ForgeHost::empty(),
        management: {
            let mut m = vibex_mobile_ui::screens::management::ManagementHost::empty();
            let open = m.open;
            let active_tab = m.active_tab;
            m.on_open = Rc::new(move || open.set(true));
            m.on_close = Rc::new(move || open.set(false));
            m.on_select_tab = Rc::new(move |tab| active_tab.set(tab));
            m
        },
        usage: {
            let mut u = vibex_mobile_ui::screens::usage::UsageHost::empty();
            let open = u.open;
            let range = u.range;
            u.on_open = Rc::new(move || open.set(true));
            u.on_close = Rc::new(move || open.set(false));
            u.on_select_range = Rc::new(move |next| range.set(next));
            u
        },
        workflow: {
            let mut wf = vibex_mobile_ui::screens::workflow::WorkflowHost::empty();
            let open = wf.open;
            wf.on_open = Rc::new(move || open.set(true));
            wf.on_close = Rc::new(move || open.set(false));
            wf
        },
        session_actions,
        session_rename,
        session_busy,
        auto_continue_paused: signal(Vec::new()),
        scheduled_sends: signal(Vec::new()),
        on_resume_auto_continue: Rc::new(|_| {}),
        on_cancel_scheduled_send: Rc::new(|_, _| {}),
        on_reschedule_scheduled_send: Rc::new(|_, _, _| {}),
        on_set_folder_auto_archive: Rc::new(|_, _| {}),
        on_toggle_project_new_session_location: Rc::new(|_| {}),
        on_remove_project: Rc::new(|_| {}),
        on_session_menu,
        on_close_session_actions: Rc::new(|| {}),
        on_rename_session,
        on_archive_session,
        on_pin_sessions: Rc::new(|_| {}),
        on_fork_sessions: Rc::new(|_| {}),
        on_archive_sessions: Rc::new(|_| {}),
        on_delete_sessions: Rc::new(|_| {}),
        on_delete_session,
        new_session_open,
        new_creation_mode: signal(vibex_mobile_ui::screens::new_session::NewSessionMode::Session),
        new_bot: None,
        new_bot_room: None,
        new_workspaces,
        new_workspace,
        new_filing_choices,
        new_filing_target,
        new_runtime,
        new_busy,
        new_error,
        on_create_session,
        on_create_temporary_session: Rc::new(|| {}),
        project_browser: ProjectBrowserHost {
            open: project_browser_open,
            dirs: project_dirs,
            current: project_dir_path,
            parent: project_dir_parent,
            roots: project_roots,
            busy: signal(false),
            error: signal(None),
            on_browse: Rc::new(move |path| project_dir_path.set(path.map(str::to_owned))),
            on_open: Rc::new(move |path| {
                assert_eq!(path, "/workspace/demo");
                project_browser_open.set(false);
            }),
        },
        new_worktree_branch,
        new_base_ref,
        new_title,
        new_prompt,
        new_attachments,
        on_attach_new_image: Rc::new(|| {}),
        on_attach_new_file: Rc::new(|| {}),
        on_remove_new_attachment: Rc::new(|_| {}),
        on_create_worktree_session,
        on_close_new_session: Rc::new(move || new_session_open.set(false)),
    }
}

fn start() -> Headless {
    let mut config = EngineConfig::new(Root::of::<Shell>());
    // A tall phone: the transcript's rows all mount in the list's window.
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app
}

#[test]
fn the_shell_opens_on_the_first_session() {
    let app = start();
    assert!(app.screen().shows("Vibex") || app.screen().shows("Good morning"));
    assert!(app.screen().shows("Morning. The build is green."));
    assert!(app.screen().shows("cargo test"));
}

#[test]
fn an_unreachable_runtime_shows_the_connecting_pages_ways_back() {
    let mut config = EngineConfig::new(Root::of::<OfflineShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Desktop is unavailable").unwrap();
    assert!(app.screen().shows("The runtime could not be reached."));
    for action in ["Retry", "Switch runtime", "Disconnect"] {
        assert!(
            app.screen().shows(action),
            "`{action}` is offered on the unavailable page"
        );
    }
    app.wait_for("role:button[Settings]").unwrap();
    app.press("role:button[Settings]").unwrap();
    app.wait_for("offline-settings-opens=1").unwrap();
}

#[test]
fn a_dropped_connection_keeps_the_transcript_and_offers_retry() {
    let mut config = EngineConfig::new(Root::of::<OfflineTranscriptShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Desktop is unavailable").unwrap();
    assert!(app.screen().shows("Morning. The build is green."));
    assert!(app.screen().shows("Retry"));
}

#[test]
fn the_composer_opens_the_runtime_choices() {
    let mut config = EngineConfig::new(Root::of::<RuntimeShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Claude 4").unwrap();
    app.wait_for("role:button[Token usage]").unwrap();
    assert!(app.screen().shows("Ship P1"));
    assert!(app.screen().shows("Continue"));
    assert!(app.screen().shows("Current plan"));
    assert!(app.screen().shows("Pause"));
    assert!(app.screen().shows("Auto"));
    assert!(!app.screen().shows("Manual"));
    app.press("role:button[Auto]").unwrap();
    app.wait_for("Manual").unwrap();
    assert!(!app.screen().shows("Auto"));
    app.press("role:button[Manual]").unwrap();
    app.wait_for("Auto").unwrap();
    assert!(app.screen().shows("Queued · 1"));
    assert!(app.screen().shows("Hold this (+1)"));
    for step in ["Move up", "Move down", "Send now", "Remove"] {
        assert!(
            app.screen()
                .matches(&format!("role:button[{step}]"))
                .unwrap(),
            "a queued prompt offers {step}"
        );
    }
    // Tapping the queue header collapses the list while keeping the count and
    // top-level actions visible; tapping again expands it back.
    app.press("id:queued-toggle-collapse").unwrap();
    app.wait_for_gone("role:button[Send now]", std::time::Duration::from_secs(2))
        .unwrap();
    assert!(app.screen().shows("Queued · 1"));
    assert!(!app.screen().matches("role:button[Remove]").unwrap());
    app.press("id:queued-toggle-collapse").unwrap();
    app.wait_for("role:button[Send now]").unwrap();
    assert!(app.screen().matches("role:button[Remove]").unwrap());
    // The standalone Agent options button is gone: reasoning depth is shown on
    // the right side of the single runtime trigger pill instead.
    assert!(
        !app.screen().matches("role:button[Agent options]").unwrap(),
        "normal composer should not render a separate Agent options button"
    );
    let model_bounds = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|node| {
            node.text
                .as_ref()
                .is_some_and(|text| text.text.text == "Claude 4")
        })
        .map(|node| node.bounds)
        .expect("Claude 4 label on composer pill");
    let reasoning_bounds = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|node| {
            node.text
                .as_ref()
                .is_some_and(|text| text.text.text == "High")
        })
        .map(|node| node.bounds)
        .expect("High reasoning depth on composer pill");
    assert!(
        reasoning_bounds.origin.x.0 > model_bounds.origin.x.0,
        "reasoning depth should sit to the right of the model name ({model_bounds:?} vs {reasoning_bounds:?})"
    );
    app.press("Claude 4").unwrap();
    app.wait_for("Session settings").unwrap();
    // Compact readiness strip displays the selected Agent's plan, remaining quota, and origin.
    assert!(app.screen().shows("Max"));
    assert!(app.screen().shows("72% left · Resets in 2h"));
    assert!(app.screen().shows("Local CLI"));
    // The fold header shows the provider's name ("Pro"), not the Agent's name.
    assert!(app.screen().shows("Pro"));
    assert!(!app.screen().shows("GPT-5"));
    app.press("role:button[Codex]").unwrap();
    // The picker groups models under their provider, expanding the preferred or
    // first provider ("Team") while keeping sibling providers ("OpenRouter")
    // folded, and provider fold headers never repeat the Agent name.
    app.wait_for("role:button[Team]").unwrap();
    assert!(app.screen().shows("Plus"));
    assert!(app.screen().shows("12% left"));
    assert!(app.screen().shows("OpenRouter"));
    assert!(
        !app.screen().matches("role:button[Codex] >> nth=1").unwrap(),
        "provider fold headers must not repeat the Agent name"
    );
    app.wait_for("GPT-5").unwrap();
    assert!(
        !app.screen().matches("role:button[GPT-5 Team]").unwrap(),
        "the provider name stays on the fold header rather than inside the model row"
    );
    // Reasoning lives inside the same Session settings sheet as a segment tab
    // and selecting an option keeps the sheet open until manually closed.
    app.press("role:button[Reasoning]").unwrap();
    app.wait_for("Default").unwrap();
    app.press("Default").unwrap();
    assert!(app.screen().shows("Session settings"));
    assert!(app.screen().shows("Default"));
    app.press("role:button[Close]").unwrap();
    app.wait_for_gone("Session settings", std::time::Duration::from_secs(3))
        .unwrap();
}

#[test]
fn the_attachment_sheet_explains_the_three_sources_and_keeps_the_draft() {
    let mut app = start();
    app.type_text(COMPOSER, "Keep this draft").unwrap();
    app.press("role:button[Add to message]").unwrap();
    app.wait_for("role:button[Photo]").unwrap();
    assert!(app.screen().shows("Scaled down before it is sent"));
    app.wait_for("role:button[Camera]").unwrap();
    assert!(app.screen().shows("Sent as it is, up to 8 MB"));
    app.press("role:button[Close]").unwrap();
    assert_eq!(
        app.screen().input_text("text:Keep this draft").unwrap(),
        Some("Keep this draft")
    );
}

#[test]
fn the_team_sheet_lists_tasks_and_their_actions() {
    let mut config = EngineConfig::new(Root::of::<TeamShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Review the parser").unwrap();
    assert!(app.screen().shows("Awaiting review"));
    assert!(app.screen().shows("Accept"));
    assert!(app.screen().shows("Interrupt"));
    assert!(app.screen().shows("Port the tests"));
}

#[test]
fn the_dollar_palette_inserts_a_skill() {
    let mut config = EngineConfig::new(Root::of::<SkillShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.type_text(COMPOSER, "$").unwrap();
    app.wait_for("My skill").unwrap();
    app.press("My skill").unwrap();
    app.wait_for("$my-skill").unwrap();
}

#[test]
fn the_history_sheet_lists_earlier_prompts() {
    let mut config = EngineConfig::new(Root::of::<HistoryShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Earlier messages").unwrap();
    assert!(app.screen().shows("Ship it"));
}

#[test]
fn older_history_loads_itself_as_the_reader_scrolls_to_the_top() {
    let mut config = EngineConfig::new(Root::of::<OlderShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    // No button to press: the older messages come when the reader reaches for
    // them, so the strip is not in the way of the transcript.
    assert!(
        !app.screen().shows("Load earlier messages"),
        "the older messages are not behind a button"
    );
    // Scrolling up is what asks for them.
    app.scroll("id:transcript", px(-2000.0)).unwrap();
    app.wait_for("Loading earlier...").unwrap();
    app.wait_for("id:transcript-loading-older-spinner").unwrap();

    // The loading row must sit below the floating header bar (not hidden under
    // the status bar/header at y = 0) and directly above the first loaded message.
    let loader_bounds = app
        .screen()
        .layout("id:transcript-loading-older")
        .unwrap()
        .expect("older history loader row")
        .bounds;
    let first_row_bounds = app
        .screen()
        .layout(
            "id:transcript >> text:A paragraph of history, number 0, long enough to take a row or two of the transcript.",
        )
        .unwrap()
        .expect("first loaded history row")
        .bounds;
    assert!(
        loader_bounds.origin.y.0 >= theme::HEADER_HEIGHT - 1.0,
        "older loader should clear the floating header bar: loader={loader_bounds:?}"
    );
    assert!(
        loader_bounds.origin.y.0 + loader_bounds.size.height.0 <= first_row_bounds.origin.y.0 + 1.0,
        "older loader should sit above the first history row: loader={loader_bounds:?}, first={first_row_bounds:?}"
    );
}

#[component]
fn OlderAnchorShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let has_older = signal(true);
    let loading = signal(false);
    let delivered = signal(0u32);
    let mut entries = Vec::new();
    for index in 0..24 {
        let mut answer = entry(
            &format!("s1:cur:{index}"),
            EntryKind::Agent,
            "Claude",
            &format!(
                "Current history row {index}, long enough to take a couple of lines in the transcript."
            ),
        );
        answer.conclusion = true;
        entries.push(answer);
    }
    let timeline = signal(entries);
    host.has_older = has_older;
    host.loading_older = loading;
    host.timeline = timeline;
    host.on_load_older = Rc::new(move || loading.set(true));

    view()
        .relative()
        .size_full()
        .child(session::session(host))
        .child(
            view()
                .test_id("deliver-older-page")
                .absolute()
                .bottom(px(8.0))
                .right(px(8.0))
                .z_index(10)
                .on_press(move || {
                    let page = delivered.get_untracked() + 1;
                    delivered.set(page);
                    let mut older = Vec::new();
                    for index in 0..12 {
                        let mut answer = entry(
                            &format!("s1:older:{page}:{index}"),
                            EntryKind::Agent,
                            "Claude",
                            &format!(
                                "Older page {page} row {index}, prepended above what the reader was viewing."
                            ),
                        );
                        answer.conclusion = true;
                        older.push(answer);
                    }
                    timeline.update(|rows| {
                        older.append(rows);
                        *rows = older;
                    });
                    if page >= 2 {
                        has_older.set(false);
                    }
                    loading.set(false);
                })
                .child(text(move || format!("older-delivered={}", delivered.get()))),
        )
}

#[test]
fn loading_older_history_keeps_reading_position_anchored() {
    let mut config = EngineConfig::new(Root::of::<OlderAnchorShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(900.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();

    // Scroll all the way to the top so row 0 is at the top of the viewport and
    // older-history loading is triggered.
    app.scroll("id:transcript", px(-3000.0)).unwrap();
    app.wait_for("Loading earlier...").unwrap();
    let anchor_selector = "id:transcript >> text:Current history row 0, long enough to take a couple of lines in the transcript.";
    let before = app
        .screen()
        .layout(anchor_selector)
        .unwrap()
        .expect("anchor row before older page lands")
        .bounds;

    // Page 1 arrives while `has_older` stays true: the reader's anchor row must
    // remain in place instead of jumping to `Older page 1 row 0`.
    app.press("id:deliver-older-page").unwrap();
    app.wait_for("older-delivered=1").unwrap();
    let after_page_1 = app
        .screen()
        .layout(anchor_selector)
        .unwrap()
        .expect("anchor row must stay visible after older page 1 lands")
        .bounds;
    assert!(
        (after_page_1.origin.y.0 - before.origin.y.0).abs() <= 4.0,
        "reading position jumped after prepending older page 1: before={before:?}, after={after_page_1:?}"
    );
    assert!(
        !app.screen()
            .shows("Older page 1 row 0, prepended above what the reader was viewing."),
        "viewport should not jump to the earliest newly loaded message"
    );

    // Scroll to the top of page 1, trigger page 2 where `has_older` flips to
    // false (collapsing the header), and verify page 1's first row stays
    // anchored too.
    app.scroll("id:transcript", px(-3000.0)).unwrap();
    app.wait_for("Loading earlier...").unwrap();
    let page1_anchor =
        "id:transcript >> text:Older page 1 row 0, prepended above what the reader was viewing.";
    let before_page_2 = app
        .screen()
        .layout(page1_anchor)
        .unwrap()
        .expect("page 1 first row before page 2 lands")
        .bounds;

    app.press("id:deliver-older-page").unwrap();
    app.wait_for("older-delivered=2").unwrap();
    let after_page_2 = app
        .screen()
        .layout(page1_anchor)
        .unwrap()
        .expect("page 1 first row must stay visible after older page 2 lands")
        .bounds;
    assert!(
        (after_page_2.origin.y.0 - before_page_2.origin.y.0).abs() <= 4.0,
        "reading position jumped after prepending final older page: before={before_page_2:?}, after={after_page_2:?}"
    );
    assert!(
        !app.screen()
            .shows("Older page 2 row 0, prepended above what the reader was viewing."),
        "viewport should not jump to the earliest message on the final older page"
    );
}

#[component]
fn PrefetchOlderShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let has_older = signal(true);
    let loading = signal(false);
    let mut entries = Vec::new();
    for index in 0..36 {
        let mut answer = entry(
            &format!("s1:prefetch:{index}"),
            EntryKind::Agent,
            "Claude",
            &format!(
                "Prefetch transcript row {index}, long enough to span a couple of lines in the viewport."
            ),
        );
        answer.conclusion = true;
        entries.push(answer);
    }
    host.has_older = has_older;
    host.loading_older = loading;
    host.timeline = signal(entries);
    host.on_load_older = Rc::new(move || loading.set(true));
    view()
        .size_full()
        .child(session::session(host))
        .child(text(move || format!("prefetch-loading={}", loading.get())))
}

#[test]
fn older_history_prefetches_ahead_of_top_scroll_trigger() {
    let mut config = EngineConfig::new(Root::of::<PrefetchOlderShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(700.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();

    // At rest on the latest turn, `on_prefetch` looks downward (towards the end)
    // and must not eagerly fetch older history.
    assert!(
        app.screen().shows("prefetch-loading=false"),
        "older history should not prefetch while idle at the bottom"
    );

    // Scroll upward partway through the transcript in moderate steps so the
    // upward lookahead reaches row 0 before row 0 itself enters the viewport.
    let mut triggered_before_top = false;
    for _ in 0..20 {
        app.scroll("id:transcript", px(-220.0)).unwrap();
        if app.screen().shows("prefetch-loading=true") {
            triggered_before_top = !app.screen().shows(
                "Prefetch transcript row 0, long enough to span a couple of lines in the viewport.",
            );
            break;
        }
    }
    assert!(
        app.screen().shows("prefetch-loading=true"),
        "scrolling upward should trigger older-history loading"
    );
    assert!(
        triggered_before_top,
        "List::on_prefetch should start loading older history before row 0 reaches the viewport"
    );
}

#[test]
fn short_non_scrollable_transcript_auto_loads_older_history() {
    let mut config = EngineConfig::new(Root::of::<ShortOlderShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(900.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Latest collapsed tail.").unwrap();
    // Without any scroll gesture (the list fits inside the viewport and cannot
    // scroll), older pages load automatically across multiple pages until
    // history is exhausted or the list overflows.
    app.wait_for("Middle turn that still fits.").unwrap();
    app.wait_for("Earliest user prompt").unwrap();
}

#[test]
fn short_non_scrollable_transcript_does_not_loop_when_load_older_fails() {
    let mut config = EngineConfig::new(Root::of::<ShortOlderFailingShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(900.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Only visible row").unwrap();
    app.wait_for("older-attempts=1").unwrap();
    // Pump extra frames to confirm the failed load does not re-trigger in a loop.
    std::thread::sleep(std::time::Duration::from_millis(120));
    assert!(app.screen().shows("older-attempts=1"));
    assert!(!app.screen().shows("older-attempts=2"));
}

#[component]
fn ShortOlderSyncGatedShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let has_older = signal(true);
    let loading = signal(false);
    let syncing = signal(true);
    let attempts = signal(0u32);
    let mut latest = entry(
        "s1:sync-latest",
        EntryKind::Agent,
        "Claude",
        "Cached short tail",
    );
    latest.conclusion = true;
    host.has_older = has_older;
    host.loading_older = loading;
    host.timeline_syncing = syncing;
    host.timeline = signal(vec![latest]);
    host.on_load_older = Rc::new(move || {
        loading.set(true);
        attempts.update(|count| *count += 1);
    });
    view()
        .relative()
        .size_full()
        .child(session::session(host))
        .child(
            view()
                .test_id("finish-sync")
                .absolute()
                .bottom(px(8.0))
                .right(px(8.0))
                .z_index(10)
                .on_press(move || syncing.set(false))
                .child(text(move || {
                    format!("sync-older-attempts={}", attempts.get())
                })),
        )
}

#[test]
fn short_non_scrollable_transcript_waits_for_sync_before_auto_loading_older() {
    let mut config = EngineConfig::new(Root::of::<ShortOlderSyncGatedShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(900.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Cached short tail").unwrap();
    app.wait_for("sync-older-attempts=0").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(120));
    assert!(
        app.screen().shows("sync-older-attempts=0"),
        "older history must not auto-load while initial sync is still in flight"
    );
    app.press("id:finish-sync").unwrap();
    app.wait_for("sync-older-attempts=1").unwrap();
}

#[test]
fn a_turn_shows_its_fold_and_the_attachments_it_carried() {
    let mut config = EngineConfig::new(Root::of::<TurnShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Worked for 2s").unwrap();
    assert!(app.screen().shows("cargo test"));
    app.wait_for("role:button[cargo test]").unwrap();
    assert!(app.screen().shows("1 file changed"));
    assert!(app.screen().shows("Run cargo test?"));
    assert!(app.screen().shows("Allowed"));
    assert!(app.screen().shows("photo.jpg"));
    for action in ["Edit", "Copy", "Share", "Fork"] {
        assert!(
            app.screen()
                .matches(&format!("role:button[{action}]"))
                .unwrap()
        );
    }
    app.press("photo.jpg").unwrap();
    app.wait_for("Attachment").unwrap();
}

#[test]
fn a_changed_file_in_the_timeline_opens_the_workbench_reader() {
    let mut config = EngineConfig::new(Root::of::<TurnShell>());
    config.viewport = nsh_core::geometry::Size::new(px(320.0), px(900.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[src/main.rs]").unwrap();
    app.press("role:button[src/main.rs]").unwrap();
    app.wait_for("role:button[Files]").unwrap();
    app.wait_for("role:button[Find in file]").unwrap();
    app.wait_for("main.rs").unwrap();
}

#[component]
fn ActivityTimelineShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let mut fold = entry(
        "turn-header:example",
        EntryKind::ProcessHeader,
        "Worked for 2s",
        "",
    );
    fold.expandable = true;
    fold.started_at_ms = 1_000;
    fold.ended_at_ms = 3_000;
    let mut group = entry(
        "activity-group:one",
        EntryKind::ActivityGroup,
        "Read 2 files",
        "",
    );
    group.expandable = true;
    group.parent_id = Some(fold.id.clone());
    let reads = ["src/model.rs", "src/sidebar.rs"]
        .into_iter()
        .map(|path| {
            let mut row = entry(path, EntryKind::Tool, "Read", "");
            row.parent_id = Some(group.id.clone());
            row.expandable = true;
            row.activity = Some(ActivityView {
                glyph: ActivityGlyph::Read,
                target: path.split('/').next_back().unwrap().to_owned(),
                path: Some(path.to_owned()),
                failed: false,
                error: None,
                duration: None,
                added_lines: None,
                removed_lines: None,
                details_pending: false,
                details_loading: false,
                details: vec![ActivityDetail {
                    label: "Output".to_owned(),
                    text: format!("Contents of {path}\nFetched from the worktree"),
                    copy: format!("Contents of {path}\nFetched from the worktree"),
                }],
                images: ActivityImageState::None,
            });
            row
        })
        .collect::<Vec<_>>();
    let timeline = signal(vec![
        fold,
        group,
        reads[0].clone(),
        reads[1].clone(),
        entry("answer", EntryKind::Agent, "Claude", "Here is the answer."),
    ]);
    host.timeline = timeline;
    host.on_reveal_row = Rc::new(move |id, detail| {
        if id.starts_with("src/") {
            timeline.update(|rows| {
                rows[0].expanded = true;
                rows[1].expanded = true;
                if detail && let Some(row) = rows.iter_mut().find(|row| row.id == id) {
                    row.expanded = true;
                }
            });
        }
    });
    let toggle = move |id: &str| {
        timeline.update(|rows| {
            if let Some(row) = rows.iter_mut().find(|row| row.id == id) {
                row.expanded = !row.expanded;
            }
        });
    };
    host.on_toggle_turn = Rc::new(toggle);
    host.on_toggle_detail = Rc::new(move |id, _| toggle(id));
    session::session(host)
}

#[test]
fn searching_reveals_a_collapsed_activity_without_expanding_its_siblings() {
    let mut config = EngineConfig::new(Root::of::<ActivityTimelineShell>());
    config.viewport = nsh_core::geometry::Size::new(px(320.0), px(860.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Here is the answer.").unwrap();
    assert!(!app.screen().shows("Read 2 files"));
    find_in_conversation(&mut app);
    app.type_text("text:Find in conversation", "src/model.rs")
        .unwrap();
    app.wait_for("1/1").unwrap();
    app.wait_for("Read 2 files").unwrap();
    app.wait_for("role:button[Read src/model.rs]").unwrap();
    app.press("role:button[Read src/model.rs]").unwrap();
    app.wait_for("text:Contents of src/model.rs\nFetched from the worktree")
        .unwrap();
    app.press("role:button[Copy Output]").unwrap();
    assert_eq!(
        app.screen().clipboard(),
        Some("Contents of src/model.rs\nFetched from the worktree")
    );
    assert!(
        app.screen()
            .shows("Contents of src/model.rs\nFetched from the worktree")
    );
    assert!(
        !app.screen()
            .shows("Contents of src/sidebar.rs\nFetched from the worktree")
    );
    app.press("role:button[Read 2 files]").unwrap();
    app.wait_for_gone(
        "text:Contents of src/model.rs\nFetched from the worktree",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    assert!(app.screen().shows("Read 2 files"));
}

#[test]
fn a_match_in_tool_output_opens_only_the_matching_detail() {
    let mut config = EngineConfig::new(Root::of::<ActivityTimelineShell>());
    config.viewport = nsh_core::geometry::Size::new(px(320.0), px(860.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Here is the answer.").unwrap();
    find_in_conversation(&mut app);
    app.type_text("text:Find in conversation", "Fetched from the worktree")
        .unwrap();
    app.wait_for("1/2").unwrap();
    app.wait_for("role:button[Copy Output]").unwrap();
    assert!(
        !app.screen()
            .shows("Contents of src/sidebar.rs\nFetched from the worktree")
    );
    app.press("role:button[Next match]").unwrap();
    app.wait_for("2/2").unwrap();
    app.wait_for("text:Contents of src/sidebar.rs\nFetched from the worktree")
        .unwrap();
}

#[test]
fn a_photo_alone_can_be_sent() {
    let mut app = start();
    app.press("role:button[Add to message]").unwrap();
    app.press("role:button[Photo]").unwrap();
    app.wait_for_gone("Photo", std::time::Duration::from_secs(3))
        .unwrap();
    app.press("role:button[Send]").unwrap();
    app.wait_for("sent an attachment").unwrap();
}

#[test]
fn the_drawer_lists_sessions_and_switching_one_swaps_the_transcript() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Fix the tests").unwrap();
    assert!(
        app.screen().enabled("role:button[Settings]").unwrap(),
        "the drawer carries the way into settings"
    );
    assert!(app.screen().shows("vibex"), "the project groups the rows");
    app.type_text("text:Search sessions", "zzz").unwrap();
    app.wait_for_gone("Fix the tests", std::time::Duration::from_secs(5))
        .unwrap();
    app.press("role:button[Clear search]").unwrap();
    app.wait_for("Fix the tests").unwrap();
    app.press("Fix the tests").unwrap();
    app.wait_for("Please fix the tests").unwrap();
    app.wait_for_gone(
        "Morning. The build is green.",
        std::time::Duration::from_secs(5),
    )
    .unwrap();
}

#[test]
fn selected_sessions_can_become_a_group() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.press("role:button[Sidebar options]").unwrap();
    app.press("Select or reorder").unwrap();
    app.wait_for("Fix the tests").unwrap();
    app.press("Fix the tests").unwrap();
    app.wait_for("1 selected").unwrap();
    assert!(!app.screen().enabled("role:button[Group]").unwrap());
    app.press("role:button[Select: vibex]").unwrap();
    app.wait_for("2 selected").unwrap();
    app.press("role:button[Group]").unwrap();
    app.wait_for("Group name").unwrap();
}

#[test]
fn a_collapsed_folder_hides_its_sessions() {
    let mut config = EngineConfig::new(Root::of::<CollapsedFolderShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Work").unwrap();
    assert!(!app.screen().shows("Fix the tests"));
}

#[test]
fn a_long_row_title_is_ellipsized_instead_of_widening_the_drawer() {
    let mut config = EngineConfig::new(Root::of::<DrawerLongTitleShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for(DRAWER_LONG_TITLE).unwrap();
    let node = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|node| {
            node.text
                .as_ref()
                .is_some_and(|text| text.text.text == DRAWER_LONG_TITLE)
        })
        .expect("the long title is on screen");
    let text = node.text.expect("the node carries its text");
    assert_eq!(text.text.max_lines, 1, "the title is one line");
    assert_eq!(text.text.ellipsize, nsh_core::EllipsizeMode::Tail);
    assert!(
        text.content.size.width.0 < 340.0,
        "the title is cut to the row, not laid out at {}pt wide",
        text.content.size.width.0
    );
}

#[test]
fn a_group_opens_its_actions() {
    let mut config = EngineConfig::new(Root::of::<GroupShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Pair").unwrap();
    app.long_press("role:button[Pair]").unwrap();
    app.wait_for("Pin").unwrap();
    assert!(app.screen().shows("Auto continue"));
    assert!(app.screen().shows("Archive group and its sessions"));
    assert!(app.screen().shows("Dissolve group"));
    app.press("Edit members").unwrap();
    app.wait_for("Group members").unwrap();
}

#[test]
fn a_long_group_tab_title_stays_inside_its_tab() {
    let mut config = EngineConfig::new(Root::of::<GroupLongTitleShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for(GROUP_TAB_SECOND_LONG_TITLE).unwrap();
    let nodes = app.screen().layout_nodes();
    let by_id: std::collections::HashMap<_, _> = nodes.iter().map(|node| (node.id, node)).collect();
    let tab_pair = |title: &str| {
        nodes
            .iter()
            .filter(|node| {
                !node.hidden
                    && node
                        .text
                        .as_ref()
                        .is_some_and(|text| text.text.text == title)
            })
            .filter_map(|text_node| {
                let button = by_id.get(&text_node.parent).copied()?;
                // A group tab is capped at 170pt wide; the conversation header
                // pill sits above it and spans wider than a tab.
                (button.bounds.size.width.0 <= 170.5 && button.bounds.origin.x.0 >= 0.0)
                    .then_some((text_node, button))
            })
            .next()
            .unwrap_or_else(|| panic!("group tab for {title:?} is on screen"))
    };

    let (first_text, first_tab) = tab_pair(DRAWER_LONG_TITLE);
    let (second_text, second_tab) = tab_pair(GROUP_TAB_SECOND_LONG_TITLE);

    for (label, text_node, tab_button) in [
        ("first", first_text, first_tab),
        ("second", second_text, second_tab),
    ] {
        let text = text_node.text.as_ref().expect("tab title carries text");
        assert_eq!(text.text.max_lines, 1, "{label} tab title is one line");
        assert_eq!(
            text.text.ellipsize,
            nsh_core::EllipsizeMode::Tail,
            "{label} tab title truncates at the tail"
        );
        let text_right = text_node.bounds.origin.x.0 + text_node.bounds.size.width.0;
        let tab_right = tab_button.bounds.origin.x.0 + tab_button.bounds.size.width.0;
        assert!(
            text_right <= tab_right - 11.0,
            "{label} tab title right edge ({text_right}pt, width {}pt) overflows tab right edge ({tab_right}pt, width {}pt)",
            text_node.bounds.size.width.0,
            tab_button.bounds.size.width.0
        );
        assert!(
            text.content.size.width.0 <= text_node.bounds.size.width.0 + 0.5,
            "{label} tab text content width ({}pt) exceeds its box ({}pt)",
            text.content.size.width.0,
            text_node.bounds.size.width.0
        );
    }

    let first_text_right = first_text.bounds.origin.x.0 + first_text.bounds.size.width.0;
    assert!(
        first_text_right < second_tab.bounds.origin.x.0,
        "first tab title ({first_text_right}pt) must not overlap second tab ({}pt)",
        second_tab.bounds.origin.x.0
    );
}

#[test]
fn a_folder_can_be_named_from_the_drawer() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.long_press("Projects").unwrap();
    app.wait_for("New folder").unwrap();
    app.press("New folder").unwrap();
    app.wait_for("Folder name").unwrap();
    app.type_text("text:Folder name", "Work").unwrap();
    assert!(app.screen().shows("Create"));
}

/// A sheet's field stays above the software keyboard.
///
/// A sheet is its own modal window on Android, so the activity's keyboard
/// inset never sees the keyboard that window raises: the field inside it laid
/// out under the keys until the platform reported the modal's own keyboard.
/// The sheet lifts by that inset, so its field's bottom has to stay above the
/// keyboard's top edge.
#[test]
fn a_sheets_field_stays_above_the_keyboard() {
    const HEIGHT: f32 = 844.0;
    const KEYBOARD: f32 = 340.0;
    // Realistic Android phone dimensions with system bar insets: previously
    // padding inside the sheet collided with `nsh-base`'s `max_h`, pushing the
    // action button below the field behind the keyboard.
    let mut config = EngineConfig::new(Root::of::<Shell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(HEIGHT));
    config.environment.os = nsh_core::platform::Os::Android;
    config.environment.safe_area.top = px(44.0);
    config.environment.safe_area.bottom = px(24.0);
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.long_press("Projects").unwrap();
    app.wait_for("New folder").unwrap();
    app.press("New folder").unwrap();
    app.wait_for("Folder name").unwrap();

    let bounds_of = |app: &Headless, query: &str| {
        app.screen()
            .layout(query)
            .unwrap()
            .unwrap_or_else(|| panic!("expected `{query}` on screen"))
            .bounds
    };
    let field_at_rest = bounds_of(&app, "text:Folder name");
    let button_at_rest = bounds_of(&app, "role:button[Create]");
    app.set_environment("keyboard up", |env| env.keyboard_height = px(KEYBOARD))
        .unwrap();
    let field_lifted = bounds_of(&app, "text:Folder name");
    let button_lifted = bounds_of(&app, "role:button[Create]");
    let keyboard_top = HEIGHT - KEYBOARD;
    assert!(
        field_lifted.origin.y.0 + field_lifted.size.height.0 <= keyboard_top + 0.5,
        "the field ends above the keyboard: {field_lifted:?}, keyboard top {keyboard_top}"
    );
    assert!(
        button_lifted.origin.y.0 + button_lifted.size.height.0 <= keyboard_top + 0.5,
        "the action button below the field ends above the keyboard: {button_lifted:?}, keyboard top {keyboard_top}"
    );
    assert!(
        field_lifted.origin.y.0 < field_at_rest.origin.y.0
            && button_lifted.origin.y.0 < button_at_rest.origin.y.0,
        "the whole sheet rose with the keyboard: field {field_at_rest:?} -> {field_lifted:?}, button {button_at_rest:?} -> {button_lifted:?}"
    );
}

#[test]
fn add_project_opens_the_chosen_runtime_directory() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.press("role:button[New project]").unwrap();
    app.press("demo").unwrap();
    app.wait_for("/workspace/demo").unwrap();
    app.press("role:button[Open project]").unwrap();
    app.wait_for_gone("/workspace/demo", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("role:button[Back to session]").unwrap();
}

#[test]
fn a_sidebar_folder_groups_its_sessions() {
    let mut config = EngineConfig::new(Root::of::<FolderShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Work").unwrap();
    assert!(app.screen().shows("Fix the tests"));
    app.long_press("role:button[Work]").unwrap();
    app.wait_for("Rename").unwrap();
}

#[test]
fn the_project_row_menu_carries_the_desktop_actions() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("role:button[vibex]").unwrap();
    app.long_press("role:button[vibex]").unwrap();
    app.wait_for("New session").unwrap();
    assert!(app.screen().shows("New folder"));
    assert!(app.screen().shows("Start sessions in a new worktree"));
    assert!(app.screen().shows("Remove project"));
}

#[component]
fn RemovableProjectShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let removed = signal(Vec::<String>::new());
    let base_rows = host.sidebar.rows.clone();
    host.sidebar.rows = Rc::new(move |query| {
        let removed = removed.get();
        base_rows(query)
            .into_iter()
            .filter(|row| {
                !removed.iter().any(|project_id| {
                    row.id == *project_id || row.project_id.as_deref() == Some(project_id.as_str())
                })
            })
            .collect()
    });
    let sessions = host.sessions;
    host.on_remove_project = Rc::new(move |project_id: &str| {
        let project_id = project_id.to_owned();
        removed.update(|list| list.push(project_id.clone()));
        sessions.update(|list| list.retain(|session| session.project_id != project_id));
    });
    session::session(host)
}

#[test]
fn a_project_can_be_removed_from_the_drawer_with_one_confirmation() {
    let mut config = EngineConfig::new(Root::of::<RemovableProjectShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    let dialogs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let dialogs_cb = dialogs.clone();
    app.on_dialog(move |dialog| {
        dialogs_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let remove = dialog
            .buttons
            .iter()
            .find(|button| button.text == "Remove")
            .expect("the alert offers Remove");
        nsh_testing::DialogAnswer::Press(remove.text.clone())
    });
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("role:button[vibex]").unwrap();
    app.long_press("role:button[vibex]").unwrap();
    app.wait_for("Remove project").unwrap();
    app.press("role:button[Remove project]").unwrap();
    app.wait_until(
        "the project row leaves the drawer",
        std::time::Duration::from_secs(5),
        |screen| screen.texts().iter().all(|text| *text != "vibex"),
    )
    .unwrap();
    assert_eq!(
        dialogs.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "removing a project should prompt for confirmation exactly once"
    );
}

#[test]
fn the_folder_row_menu_carries_the_desktop_actions() {
    let mut config = EngineConfig::new(Root::of::<FolderShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Work").unwrap();
    app.long_press("role:button[Work]").unwrap();
    app.wait_for("New chat in folder Work").unwrap();
    assert!(app.screen().shows("Scheduled archive · Off"));
    assert!(app.screen().shows("Archive folder"));
    assert!(app.screen().shows("Delete"));
}

#[test]
fn the_session_row_menu_carries_the_desktop_actions() {
    let mut config = EngineConfig::new(Root::of::<OneSessionShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Sessions").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.long_press("role:button[Fix the tests]").unwrap();
    app.wait_for("Fork session").unwrap();
    assert!(app.screen().shows("Auto continue"));
    assert!(app.screen().shows("Pin"));
}

#[test]
fn a_pinned_session_keeps_its_marker() {
    let mut config = EngineConfig::new(Root::of::<PinnedShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("label:Pinned").unwrap();
}

#[test]
fn the_drawer_selects_sessions_for_a_batch() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Fix the tests").unwrap();
    app.wait_for("role:button[New session here]").unwrap();
    app.press("role:button[Sidebar options]").unwrap();
    app.press("Select or reorder").unwrap();
    app.wait_for("Archive").unwrap();
    app.wait_for_gone(
        "role:button[New session here]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.press("Fix the tests").unwrap();
    app.wait_for("1 selected").unwrap();
    app.press("role:button[Done]").unwrap();
    app.wait_for_gone("role:button[Archive]", std::time::Duration::from_secs(5))
        .unwrap();
    app.wait_for("role:button[New session here]").unwrap();
}

#[test]
fn a_message_can_be_scheduled() {
    let mut app = start();
    app.type_text(COMPOSER, "Later").unwrap();
    app.press("role:button[Add to message]").unwrap();
    app.press("role:button[Schedule message]").unwrap();
    app.wait_for("In 5 minutes").unwrap();
    app.press("In 5 minutes").unwrap();
    app.wait_for("Message scheduled").unwrap();
}

#[test]
fn the_conversation_can_be_searched() {
    let mut app = start();
    find_in_conversation(&mut app);
    app.type_text("text:Find in conversation", "green").unwrap();
    app.wait_for("1/1").unwrap();
    app.press("role:button[Next match]").unwrap();
    app.press("Close").unwrap();
    app.wait_for_gone("1/1", std::time::Duration::from_secs(5))
        .unwrap();
}

#[test]
fn the_composer_appends_what_was_sent() {
    let mut app = start();
    app.type_text(COMPOSER, "Ship it").unwrap();
    app.press("role:button[Send]").unwrap();
    app.wait_for("Ship it").unwrap();
    assert_eq!(app.screen().input_text(COMPOSER).unwrap(), Some(""));
}

/// The app switches to the shell inside a `when` region; that branch creates
/// the session service, which makes signals and starts a task. This keeps that
/// pattern covered even though a real runtime is not reachable from a test.
#[component]
fn Branch() -> impl IntoElement {
    let connected = signal(false);
    view()
        .flex_1()
        .child(
            nsh_base::button()
                .on_press(move || connected.set(!connected.get_untracked()))
                .child(text("toggle")),
        )
        .child(when(
            move || connected.get(),
            || {
                let name = signal("Laptop");
                spawn(async move {
                    name.set("Laptop, reachable");
                });
                view().child(text(move || name.get()))
            },
        ))
}

#[test]
fn a_branch_may_build_a_service_and_start_its_task() {
    let mut app = Headless::start(EngineConfig::new(Root::of::<Branch>())).unwrap();
    app.wait_for("toggle").unwrap();
    app.press("toggle").unwrap();
    app.wait_for("Laptop, reachable").unwrap();
}

#[test]
fn a_permission_card_is_answered_and_leaves() {
    let mut config = EngineConfig::new(Root::of::<PermissionShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Run cargo test?").unwrap();
    app.press("role:button[Allow]").unwrap();
    app.wait_for_gone("Run cargo test?", std::time::Duration::from_secs(5))
        .unwrap();
}

#[test]
fn a_question_collects_an_answer_and_leaves() {
    let mut config = EngineConfig::new(Root::of::<QuestionShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Which branch?").unwrap();
    app.type_text("text:Branch", "main").unwrap();
    app.press("role:button[Submit]").unwrap();
    app.wait_for_gone("Which branch?", std::time::Duration::from_secs(5))
        .unwrap();
}

#[test]
fn the_slash_palette_inserts_a_command() {
    let mut app = start();
    app.type_text(COMPOSER, "/").unwrap();
    app.wait_for("Review changes").unwrap();
    app.press("Review changes").unwrap();
    app.wait_for("text:/review ").unwrap();
}

#[test]
fn a_new_session_picks_a_workspace_and_runtime_then_opens() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Fix the tests").unwrap();
    assert!(
        app.screen().enabled("role:button[Settings]").unwrap(),
        "the drawer carries the way into settings"
    );
    assert!(app.screen().shows("vibex"), "the project groups the rows");
    app.type_text("text:Search sessions", "zzz").unwrap();
    app.wait_for_gone("Fix the tests", std::time::Duration::from_secs(5))
        .unwrap();
    app.press(NEW_SESSION).unwrap();
    // The session is written on the conversation page, which the sessions
    // page gives way to.
    app.wait_for("Sonnet").unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    assert!(app.screen().shows("Start something new"));
    assert!(app.screen().shows("with"));
    assert!(!app.screen().shows("Tour this project"));
    app.press("role:button[Create]").unwrap();
    app.wait_for("Created session").unwrap();
}

/// The new-session page is a page, not a one-shot: closing it and asking
/// again must show it again.
#[test]
fn the_new_session_page_opens_again_after_it_is_closed() {
    let mut app = start();
    for attempt in 1..=2 {
        app.press("role:button[Sessions]").unwrap();
        app.wait_for("role:button[New session]").unwrap();
        app.press(NEW_SESSION).unwrap();
        app.wait_for("role:button[Choose workspace]").unwrap();
        app.wait_for_gone(
            "role:button[Back to session]",
            std::time::Duration::from_secs(3),
        )
        .unwrap();
        assert!(
            app.screen().shows("Start something new") && app.screen().shows("with"),
            "the page is shown on attempt {attempt}"
        );
        app.press("role:button[Cancel]").unwrap();
        app.wait_for("Morning. The build is green.").unwrap();
        assert!(
            !app.screen()
                .matches("role:button[Choose workspace]")
                .unwrap(),
            "the page is gone on attempt {attempt}"
        );
    }
}

#[test]
fn a_session_is_written_under_the_conversations_own_header() {
    let mut app = start();
    // "New session" lives in the drawer: the conversation's header has no
    // second way to the same page.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("role:button[New session]").unwrap();
    app.press("role:button[New session]").unwrap();
    app.wait_for("role:button[Choose workspace]").unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    // The transcript gives its place to the blank page, and comes back when
    // the session is given up.
    assert!(!app.screen().shows("Morning. The build is green."));
    // The centered Agent mark opens Session settings directly, and `/`, `@`, `$`
    // palettes work in the new-session composer.
    assert!(app.screen().shows("Start something new"));
    assert!(app.screen().shows("with"));
    app.press("id:new-session-agent-mark").unwrap();
    app.wait_for("Session settings").unwrap();
    app.press("role:button[Close]").unwrap();
    app.wait_for_gone("Session settings", std::time::Duration::from_secs(3))
        .unwrap();
    app.type_text(COMPOSER, "/").unwrap();
    app.wait_for("Review changes").unwrap();
    app.press("Review changes").unwrap();
    app.wait_for("text:/review ").unwrap();
    app.type_text("text:/review ", "@").unwrap();
    app.wait_for("src/main.rs").unwrap();
    app.press("src/main.rs").unwrap();
    app.wait_for(r"text:/main\.rs /").unwrap();
    app.type_text(r"text:/main\.rs /", "$").unwrap();
    app.wait_for("$audit").unwrap();
    app.press("$audit").unwrap();
    app.wait_for_gone(
        "Run repository audit skill",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    assert_eq!(
        app.screen().input_text(r"text:/\$audit /").unwrap(),
        Some("/review @src/main.rs $audit ")
    );
    app.press("role:button[Cancel]").unwrap();
    app.wait_for("Morning. The build is green.").unwrap();
    assert!(
        !app.screen()
            .matches("role:button[Choose workspace]")
            .unwrap()
    );
}

/// The shell with its terminal open; it writes a line into the terminal after
/// the first frame, as the runtime's snapshot would.
#[component]
fn TerminalShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    on_back_press(session::handle_back);
    host.terminal_open.set(true);
    let terminal_ref = host.terminal_ref;
    host.on_terminal_data = Rc::new(move |data| {
        if let Some(api) = terminal_ref.api::<TerminalApi>() {
            let display = data
                .replace('\r', "[return]")
                .replace('\u{7f}', "[delete]")
                .replace('\u{3}', "[ctrl-c]");
            api.write(format!("\r\ninput: {display}"));
        }
    });
    set_timeout(std::time::Duration::from_millis(50), move || {
        if let Some(api) = terminal_ref.api::<TerminalApi>() {
            api.write("hello from the pty\n".to_owned());
        }
    });
    session::session(host)
}

/// A character the PTY splits across two reads is still one character on
/// screen: the emulator parses bytes, so the frames go to it as bytes.
///
/// The old path decoded each frame to a `String` first, which turned a split
/// character into a replacement mark — the mojibake a reader saw whenever a
/// program wrote non-ASCII text.
#[component]
fn SplitCharacterShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.terminal_open.set(true);
    let terminal_ref = host.terminal_ref;
    set_timeout(std::time::Duration::from_millis(50), move || {
        if let Some(api) = terminal_ref.api::<TerminalApi>() {
            let bytes = "中文终端".as_bytes();
            for byte in bytes {
                api.write_bytes(&[*byte]);
            }
        }
    });
    session::session(host)
}

#[test]
fn a_character_split_across_frames_is_not_mangled() {
    let mut config = EngineConfig::new(Root::of::<SplitCharacterShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("中文终端").unwrap();
}

#[test]
fn the_terminal_opens_and_shows_the_programs_output() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("hello from the pty").unwrap();
    assert!(app.screen().shows("Esc"));
    assert!(app.screen().shows("Ctrl"));
    app.press("role:button[Find in terminal]").unwrap();
    app.type_text("text:Find in terminal", "hello").unwrap();
    app.wait_for("1 matches").unwrap();
    app.back().unwrap();
    app.wait_for_gone("1 matches", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("role:button[Keyboard]").unwrap();
}

/// A terminal has to look like one: monospaced cells on a row ladder of their
/// own, not prose set in the app's body face.
///
/// The grid is the emulator's, so these props are what it draws with — and
/// what the PTY is measured against.
#[test]
fn the_terminal_is_drawn_as_a_terminal() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(900.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("hello from the pty").unwrap();
    let cell = app.screen().span_style("hello from the pty").unwrap();
    let family = cell
        .font_family
        .map(|family| family.name().to_string())
        .unwrap_or_default();
    assert!(
        family.contains("Mono") || family.contains("mono") || family.contains("Menlo"),
        "the grid draws with a monospaced face, not {family:?}"
    );
    // The cells are set below the body ladder: a terminal is a grid of columns,
    // and a shell's 80 columns have to fit across the phone before they wrap.
    let body = vibex_mobile_ui::theme::font_body();
    assert!(
        cell.font_size.0 > 0.0 && cell.font_size.0 < body,
        "the grid draws at a terminal's size ({}), not body copy's ({body})",
        cell.font_size.0
    );
}

/// A tap on the grid is what puts the caret in the terminal: it has to be
/// enough on its own, without the Keyboard button, because that is the gesture
/// a reader makes when the program is waiting for an answer.
#[test]
fn tapping_the_terminal_grid_takes_the_keyboard() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("hello from the pty").unwrap();
    app.press("Terminal grid").unwrap();
    app.press_key("l").unwrap();
    app.wait_for("text:input: l").unwrap();
}

#[test]
fn the_terminal_keyboard_sends_native_edits_and_return() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(320.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Keyboard]").unwrap();
    app.press("role:button[Keyboard]").unwrap();
    app.press_key("x").unwrap();
    app.wait_for("text:input: x").unwrap();
    app.press_key("backspace").unwrap();
    app.wait_for("text:input: [delete]").unwrap();
    app.press_key("enter").unwrap();
    app.wait_for("text:input: [return]").unwrap();
}

/// Tapping directly on rendered output text inside the grid must also focus
/// the terminal keyboard rather than being swallowed by the selectable text
/// node.
#[test]
fn tapping_terminal_text_takes_the_keyboard() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("hello from the pty").unwrap();
    app.press("hello from the pty").unwrap();
    app.press_key("a").unwrap();
    app.wait_for("text:input: a").unwrap();
}

/// Switching away from Terminal to Files or Changes hides the terminal behind
/// `Display::None`, which reports zero bounds on layout. Returning to Terminal
/// must preserve the existing screen intact and keep keyboard input working.
#[test]
fn switching_workbench_tabs_keeps_terminal_content_and_input() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("hello from the pty").unwrap();

    app.press("role:button[Files]").unwrap();
    app.wait_for("README.md").unwrap();
    app.press("role:button[Changes]").unwrap();
    app.wait_for("src/main.rs").unwrap();
    app.press("role:button[Terminal]").unwrap();

    app.wait_for("hello from the pty").unwrap();
    app.press("hello from the pty").unwrap();
    app.press_key("z").unwrap();
    app.wait_for("text:input: z").unwrap();
    app.press_key("backspace").unwrap();
    app.wait_for("text:input: [delete]").unwrap();
    app.press_key("enter").unwrap();
    app.wait_for("text:input: [return]").unwrap();
}

/// Repeated Backspace presses across the hidden input's re-seed threshold must
/// keep delivering delete bytes and leave subsequent typing and Return intact.
#[test]
fn terminal_keyboard_handles_repeated_backspaces_across_reseed() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(320.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Keyboard]").unwrap();
    app.press("role:button[Keyboard]").unwrap();
    for _ in 0..12 {
        app.press_key("backspace").unwrap();
    }
    app.wait_for("text:input: [delete]").unwrap();
    app.press_key("k").unwrap();
    app.wait_for("text:input: k").unwrap();
    app.press_key("enter").unwrap();
    app.wait_for("text:input: [return]").unwrap();
    assert!(
        !app.screen().shows("[delete][delete]"),
        "re-seeding must never emit spurious multi-delete bursts"
    );
}

/// Running one command (`pwd` + Enter) and immediately typing a second (`ls`)
/// must never replay the previous command's text (`pwdls`), whether submitted
/// with the keyboard Return key or the terminal key-bar Enter chip.
#[test]
fn terminal_sequential_commands_do_not_replay_previous_input() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Keyboard]").unwrap();
    app.press("role:button[Keyboard]").unwrap();

    for key in ["p", "w", "d", "enter"] {
        app.press_key(key).unwrap();
    }
    app.wait_for("text:input: [return]").unwrap();

    for key in ["l", "s"] {
        app.press_key(key).unwrap();
    }
    app.wait_for("text:input: s").unwrap();
    assert!(
        !app.screen().shows("pwdl") && !app.screen().shows("pwdls"),
        "second command must not replay the first command"
    );

    // Also verify submitting via the shortcut bar's Enter chip clears cleanly.
    app.press("Enter").unwrap();
    for key in ["i", "d"] {
        app.press_key(key).unwrap();
    }
    app.wait_for("text:input: d").unwrap();
    assert!(
        !app.screen().shows("lsi") && !app.screen().shows("pwd"),
        "subsequent command after Enter chip must not replay prior text"
    );
}

#[test]
fn the_at_palette_inserts_a_workspace_reference() {
    let mut app = start();
    app.type_text(COMPOSER, "@src").unwrap();
    app.wait_for("src/main.rs").unwrap();
    app.press("src/main.rs").unwrap();
    app.wait_for("text:@src/main.rs ").unwrap();
}

/// The shell with its files surface open.
#[component]
fn FilesShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.files_open.set(true);
    session::session(host)
}

#[test]
fn the_files_surface_lists_a_directory_and_reads_a_file() {
    let mut config = EngineConfig::new(Root::of::<FilesShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("README.md").unwrap();
    app.press("src").unwrap();
    app.wait_for("main.rs").unwrap();
    assert!(app.screen().shows("README.md"));
    app.press("src").unwrap();
    app.wait_for_gone("main.rs", std::time::Duration::from_secs(3))
        .unwrap();
    app.press("src").unwrap();
    app.press("main.rs").unwrap();
    app.wait_for("role:button[Go to line]").unwrap();
    assert!(!app.screen().matches("role:button[Save]").unwrap());
}

/// The one control that opens or closes every folder at once.
///
/// It used to only ever collapse, so a second press did nothing and the tree
/// could not be opened in one step. It now flips between the two.
#[test]
fn the_folders_button_opens_and_closes_the_whole_tree() {
    let mut config = EngineConfig::new(Root::of::<FilesShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("README.md").unwrap();
    assert!(!app.screen().shows("main.rs"));

    app.press("role:button[Expand or collapse folders]")
        .unwrap();
    app.wait_for("main.rs").unwrap();

    app.press("role:button[Expand or collapse folders]")
        .unwrap();
    app.wait_for_gone("main.rs", std::time::Duration::from_secs(3))
        .unwrap();
}

/// The shell with its Git surface open.
#[component]
fn GitShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.git_open.set(true);
    session::session(host)
}

#[test]
fn the_file_browser_searches_content() {
    let mut config = EngineConfig::new(Root::of::<FilesShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("README.md").unwrap();
    app.press("role:button[Content]").unwrap();
    app.wait_for("role:button[Case sensitive]").unwrap();
    app.type_text("text:Search files", "hello").unwrap();
    app.wait_for("main.rs:3").unwrap();
    app.press("main.rs:3").unwrap();
    app.wait_for("role:button[Go to line]").unwrap();
}

#[test]
fn a_markdown_file_is_drawn_as_markdown() {
    let mut config = EngineConfig::new(Root::of::<FilesShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("README.md").unwrap();
    app.press("README.md").unwrap();
    app.wait_for("Hello").unwrap();
}

#[test]
fn the_git_worktree_sheet_lists_managed_worktrees() {
    let mut config = EngineConfig::new(Root::of::<GitShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("src/main.rs").unwrap();
    app.press("role:button[Worktrees]").unwrap();
    app.wait_for("/tmp/vibex-tree").unwrap();
    assert!(app.screen().shows("Merge"));
    assert!(app.screen().shows("Continue"));
    assert!(app.screen().shows("Abort"));
    assert!(app.screen().shows("src/lib.rs"));
    assert!(app.screen().shows("Target"));
}

#[test]
fn the_git_branch_sheet_lists_local_branches() {
    let mut config = EngineConfig::new(Root::of::<GitShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("src/main.rs").unwrap();
    app.press("role:button[Branches]").unwrap();
    app.wait_for("origin/main").unwrap();
}

#[test]
fn the_git_surface_lists_changes_and_shows_a_diff() {
    let mut config = EngineConfig::new(Root::of::<GitShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("src/main.rs").unwrap();
    for tool in ["Fetch", "Pull", "Push", "Amend", "Push after"] {
        assert!(
            app.screen()
                .matches(&format!("role:button[{tool}]"))
                .unwrap(),
            "the Git tools offer {tool}"
        );
    }
    app.press("src/main.rs").unwrap();
    app.wait_for("diff --git a/src/main.rs b/src/main.rs")
        .unwrap();
}

#[test]
fn a_git_change_can_be_staged_from_the_surface() {
    let mut config = EngineConfig::new(Root::of::<GitShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("src/main.rs").unwrap();
    app.press("role:button[Stage]").unwrap();
    app.wait_for("role:button[Unstage]").unwrap();
}

#[test]
fn the_git_surface_commits_and_shows_history() {
    let mut config = EngineConfig::new(Root::of::<GitShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Commit").unwrap();
    app.type_text("text:Commit message", "init").unwrap();
    app.press("role:button[Commit]").unwrap();
    // The composer clears when the commit is accepted.
    app.wait_for("text:Commit message").unwrap();
    app.press("role:button[Commits]").unwrap();
    app.wait_for("Initial commit").unwrap();
    app.type_text("text:Search commits", "zzz").unwrap();
    app.wait_for_gone("Initial commit", std::time::Duration::from_secs(5))
        .unwrap();
}

#[test]
fn the_read_only_file_viewer_can_find_in_source() {
    let mut config = EngineConfig::new(Root::of::<FilesShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("README.md").unwrap();
    app.press("src").unwrap();
    app.wait_for("main.rs").unwrap();
    app.press("main.rs").unwrap();
    app.wait_for("role:button[Find in file]").unwrap();
    app.press("role:button[Find in file]").unwrap();
    app.type_text("text:Find in file", "greeting").unwrap();
    app.wait_for("0/2").unwrap();
    app.press("role:button[Next match]").unwrap();
    app.wait_for("1/2").unwrap();
}

#[test]
fn a_history_row_opens_the_commit_detail() {
    let mut config = EngineConfig::new(Root::of::<GitShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Commit").unwrap();
    app.press("role:button[Commits]").unwrap();
    app.wait_for("Initial commit").unwrap();
    app.press("Initial commit").unwrap();
    app.wait_for("commit detail body").unwrap();
}

#[test]
fn a_photo_can_be_attached_and_removed() {
    let mut app = start();
    app.press("role:button[Add to message]").unwrap();
    app.press("role:button[Photo]").unwrap();
    app.wait_for_gone("Photo", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("photo.jpg").unwrap();
    app.press("role:button[Remove]").unwrap();
    app.wait_until(
        "the chip leaves",
        std::time::Duration::from_secs(5),
        |screen| screen.texts().iter().all(|text| *text != "photo.jpg"),
    )
    .unwrap();
}

/// The shell with a single session, so the drawer's action button is unique.
#[component]
fn OneSessionShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sessions.set(vec![SessionSummary {
        id: "s1".to_owned(),
        title: "Fix the tests".to_owned(),
        agent: "Claude".to_owned(),
        meta: "2m".to_owned(),
        state: SessionState::Running,
        terminal: false,
        project_id: "p1".to_owned(),
        project_name: "vibex".to_owned(),
        workspace_id: "w1".to_owned(),
        workspace_label: "main".to_owned(),
    }]);
    session::session(host)
}

#[component]
fn AgentTerminalShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sessions.update(|sessions| sessions[0].terminal = true);
    host.timeline.set(Vec::new());
    session::session(host)
}

#[component]
fn StoppedAgentTerminalShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    host.sessions.update(|sessions| sessions[0].terminal = true);
    host.timeline.set(Vec::new());
    host.session_terminal.active.set(None);
    host.session_terminal
        .stopped
        .set(Some(TerminalSessionStopped::Exited));
    let stopped = host.session_terminal.stopped;
    let active = host.session_terminal.active;
    host.session_terminal.on_restart = Rc::new(move || {
        stopped.set(None);
        active.set(Some("session-term-restarted".to_owned()));
    });
    session::session(host)
}

#[component]
fn FailedConversationShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    host.timeline.set(Vec::new());
    host.conversation
        .set(ConversationState::Failed("Conversation read failed".into()));
    let status = host.conversation;
    host.on_refresh = Rc::new(move || status.set(ConversationState::Ready));
    session::session(host)
}

#[test]
fn a_session_can_be_renamed_from_the_drawer() {
    let mut config = EngineConfig::new(Root::of::<OneSessionShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Sessions").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.long_press("role:button[Fix the tests]").unwrap();
    app.press("role:button[Rename]").unwrap();
    app.wait_for("Rename session").unwrap();
    app.type_text("text:Fix the tests", " v2").unwrap();
    app.press("role:button[Save]").unwrap();
    app.wait_for("Fix the tests v2").unwrap();
}

#[test]
fn a_session_can_be_archived_from_the_drawer() {
    let mut config = EngineConfig::new(Root::of::<OneSessionShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Sessions").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.long_press("role:button[Fix the tests]").unwrap();
    app.press("role:button[Archive]").unwrap();
    app.wait_until(
        "the row leaves",
        std::time::Duration::from_secs(5),
        |screen| screen.texts().iter().all(|text| *text != "Fix the tests"),
    )
    .unwrap();
}

#[test]
fn a_session_can_be_deleted_from_the_drawer() {
    let mut config = EngineConfig::new(Root::of::<OneSessionShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    // Deleting is confirmed once before it happens: the drawer's menu asks via
    // native alert and the service executes directly without prompting again.
    let dialogs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let dialogs_cb = dialogs.clone();
    app.on_dialog(move |dialog| {
        dialogs_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let delete = dialog
            .buttons
            .iter()
            .find(|button| button.text == "Delete")
            .expect("the alert offers Delete");
        nsh_testing::DialogAnswer::Press(delete.text.clone())
    });
    app.wait_for("Sessions").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.long_press("role:button[Fix the tests]").unwrap();
    app.press("role:button[Delete]").unwrap();
    app.wait_until(
        "the row leaves",
        std::time::Duration::from_secs(5),
        |screen| screen.texts().iter().all(|text| *text != "Fix the tests"),
    )
    .unwrap();
    assert_eq!(
        dialogs.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "deleting a session should prompt for confirmation exactly once"
    );
}

#[test]
fn a_running_turn_can_be_stopped_from_the_composer() {
    let mut config = EngineConfig::new(Root::of::<OneSessionShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Stop]").unwrap();
    app.press("role:button[Stop]").unwrap();
    app.wait_for("role:button[Send]").unwrap();
}

#[test]
fn a_draft_can_be_submitted_while_a_turn_is_running() {
    let mut app = Headless::start(EngineConfig::new(Root::of::<OneSessionShell>())).unwrap();
    app.wait_for("role:button[Stop]").unwrap();
    app.type_text(COMPOSER, "Run the next check").unwrap();
    app.press("role:button[Queue for the turn]").unwrap();
    app.wait_for("Run the next check").unwrap();
    app.wait_for("role:button[Stop]").unwrap();
}

#[test]
fn both_side_pages_open_and_close_with_horizontal_drags() {
    let mut app = start();
    let travel = |distance| nsh_core::geometry::Point::new(px(distance), px(0.0));
    app.drag(
        "role:button[Sessions]",
        travel(130.0),
        DragOptions::default(),
    )
    .unwrap();
    app.wait_for("role:button[Back to session]").unwrap();
    app.drag(
        "role:button[Back to session]",
        travel(-130.0),
        DragOptions::default(),
    )
    .unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.drag(
        "role:button[Files, Git, and terminal]",
        travel(-130.0),
        DragOptions::default(),
    )
    .unwrap();
    app.wait_for("role:button[Changes]").unwrap();
    app.drag(
        "role:button[Changes]",
        travel(130.0),
        DragOptions::default(),
    )
    .unwrap();
    app.wait_for_gone("role:button[Changes]", std::time::Duration::from_secs(3))
        .unwrap();
}

#[test]
fn vertical_drag_keeps_the_conversation_open() {
    let mut app = start();
    app.drag(
        "role:button[Sessions]",
        nsh_core::geometry::Point::new(px(20.0), px(130.0)),
        DragOptions::default(),
    )
    .unwrap();
    assert!(
        app.screen()
            .matches("role:button[Files, Git, and terminal]")
            .unwrap()
    );
    assert!(
        !app.screen()
            .matches("role:button[Back to session]")
            .unwrap()
    );
    assert!(!app.screen().matches("role:button[Changes]").unwrap());
}

#[test]
fn back_closes_the_drawer_menu_before_the_drawer() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.long_press("Projects").unwrap();
    app.wait_for("Select or reorder").unwrap();
    app.back().unwrap();
    app.wait_for_gone("Select or reorder", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("role:button[Back to session]").unwrap();
    app.back().unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
}

#[test]
fn a_terminal_session_renders_in_main_view_with_independent_workbench() {
    let mut app = Headless::start(EngineConfig::new(Root::of::<AgentTerminalShell>())).unwrap();
    app.wait_for("id:session-terminal-panel").unwrap();
    app.wait_for("role:button[Find in terminal]").unwrap();
    assert!(
        !app.screen().matches("role:button[Changes]").unwrap(),
        "a native terminal session must stay on the main view instead of auto-opening the workbench"
    );
    assert!(
        !app.screen().matches(COMPOSER).unwrap(),
        "a native terminal session must not show the ACP message composer"
    );
    assert!(
        !app.screen().matches("role:button[New terminal]").unwrap(),
        "the main session terminal must not show workspace shell creation"
    );
    // The right-screen workbench still exposes Files, Changes, and an independent
    // workspace Terminal surface.
    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("role:button[Files]").unwrap();
    app.wait_for("role:button[Changes]").unwrap();
    app.wait_for("role:button[Terminal]").unwrap();
    app.press("role:button[Terminal]").unwrap();
    app.wait_for("id:terminal-panel").unwrap();
    app.wait_for("role:button[New terminal]").unwrap();
}

#[test]
fn a_stopped_terminal_session_offers_restart_agent() {
    let mut app =
        Headless::start(EngineConfig::new(Root::of::<StoppedAgentTerminalShell>())).unwrap();
    app.wait_for("The Agent has exited.").unwrap();
    app.wait_for("role:button[Restart Agent]").unwrap();
    assert!(!app.screen().matches(COMPOSER).unwrap());
    app.press("role:button[Restart Agent]").unwrap();
    app.wait_for_gone("The Agent has exited.", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("id:session-terminal-panel").unwrap();
}

#[test]
fn a_failed_conversation_is_not_presented_as_empty() {
    let mut app =
        Headless::start(EngineConfig::new(Root::of::<FailedConversationShell>())).unwrap();
    app.wait_for("Conversation read failed").unwrap();
    assert!(!app.screen().shows("No messages yet"));
    app.press("role:button[Retry]").unwrap();
    app.wait_for("No messages yet").unwrap();
}

#[test]
fn the_rail_tabs_are_reachable_on_a_narrow_phone() {
    let mut config = EngineConfig::new(Root::of::<Shell>());
    config.viewport = nsh_core::geometry::Size::new(px(320.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Files, Git, and terminal]")
        .unwrap();
    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("role:button[Terminal]").unwrap();
    app.press("role:button[Terminal]").unwrap();
    app.wait_for("role:button[Find in terminal]").unwrap();
    app.press("role:button[Close]").unwrap();
    app.wait_for("role:button[Send]").unwrap();
}

#[test]
fn workspace_tabs_keep_the_preview_and_the_conversation_draft() {
    let mut app = start();
    app.type_text(COMPOSER, "Keep this draft").unwrap();
    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("README.md").unwrap();
    app.press("README.md").unwrap();
    app.wait_for("Hello").unwrap();
    app.press("role:button[Changes]").unwrap();
    app.wait_for("src/main.rs").unwrap();
    app.wait_for("↓1").unwrap();
    app.wait_for("↑2").unwrap();
    app.press("role:button[Files]").unwrap();
    app.wait_for("Hello").unwrap();
    app.back().unwrap();
    app.wait_for_gone("Hello", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("role:button[Changes]").unwrap();
    app.back().unwrap();
    app.wait_for_gone("role:button[Changes]", std::time::Duration::from_secs(3))
        .unwrap();
    assert_eq!(
        app.screen().input_text("text:Keep this draft").unwrap(),
        Some("Keep this draft")
    );
}

#[test]
fn terminal_tabs_switch_and_can_close_a_terminal() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Close terminal: Build]").unwrap();
    app.press("Build").unwrap();
    app.press("role:button[Close terminal: Build]").unwrap();
    app.wait_for("Close this terminal and stop its running process?")
        .unwrap();
    app.press("Cancel").unwrap();
    app.wait_for_gone(
        "Close this terminal and stop its running process?",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("role:button[Close terminal: Build]").unwrap();
    app.press("role:button[Close terminal: Build]").unwrap();
    app.press("Close terminal").unwrap();
    app.wait_for_gone(
        "role:button[Close terminal: Build]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
}

#[test]
fn a_new_worktree_session_can_be_started_from_the_creation_page() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.press(NEW_SESSION).unwrap();
    app.wait_for("role:button[Choose workspace]").unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.press("role:button[Choose workspace]").unwrap();
    app.press("New worktree").unwrap();
    app.wait_for("text:Branch name").unwrap();
    app.type_text("text:Branch name", "feat/mobile").unwrap();
    app.press("role:button[Create]").unwrap();
    app.wait_for("Worktree session").unwrap();
}

#[test]
fn backing_out_of_creation_returns_to_the_open_conversation() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.press(NEW_SESSION).unwrap();
    app.wait_for("role:button[Choose workspace]").unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.back().unwrap();
    app.wait_for_gone(
        "role:button[Choose workspace]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("Morning. The build is green.").unwrap();
    assert!(
        !app.screen()
            .matches("role:button[Back to session]")
            .unwrap()
    );
}

#[component]
fn LongTitleShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sessions.update(|sessions| {
        sessions[0].title =
            "A very long session title that must not cover the controls ".repeat(12);
    });
    session::session(host)
}

#[test]
fn a_long_title_does_not_push_header_controls_out_of_reach() {
    let mut config = EngineConfig::new(Root::of::<LongTitleShell>());
    config.viewport = nsh_core::geometry::Size::new(px(320.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Sessions]").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("role:button[Back to session]").unwrap();
    app.press("role:button[Back to session]").unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    find_in_conversation(&mut app);
    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("role:button[Terminal]").unwrap();
}

#[test]
fn dragging_an_open_folder_row_collapses_it_and_carries_the_row_with_the_finger() {
    let mut config = EngineConfig::new(Root::of::<FolderShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("role:button[Work]").unwrap();
    assert!(
        app.screen().shows("Fix the tests"),
        "the folder starts open"
    );
    // Every node drawing the folder's title, top to bottom: the row's own
    // place and, once it is carried, the copy the page draws under the
    // finger.
    let rows = |app: &Headless| {
        let mut tops: Vec<f32> = app
            .screen()
            .layout_nodes()
            .into_iter()
            .filter(|node| {
                node.text
                    .as_ref()
                    .is_some_and(|text| text.text.text == "Work")
            })
            .map(|node| node.bounds.origin.y.0)
            .collect();
        tops.sort_by(|a, b| a.partial_cmp(b).expect("row tops are finite"));
        tops
    };
    let resting = rows(&app);
    assert_eq!(resting.len(), 1, "the folder row is on screen once");
    app.long_press("role:button[Work]").unwrap();
    app.wait_for("Rename").unwrap();
    app.drag_and_hold(
        "role:button[Work]",
        nsh_core::geometry::Point::new(px(0.0), px(80.0)),
        DragOptions::default(),
    )
    .unwrap();
    // The row is carried with the finger: the page draws it where the finger
    // is, not where it was picked up.
    let carried = rows(&app);
    let followed = carried
        .iter()
        .any(|top| (top - resting[0] - 70.0).abs() < 12.0);
    assert!(
        followed,
        "the carried row follows the finger: it rested at {resting:?} and is at {carried:?}"
    );
    // The menu gives way to the drag, and the open folder's children leave
    // the list so the row is carried alone.
    assert!(!app.screen().shows("Rename"), "the drag puts the menu away");
    assert!(
        !app.screen().shows("Fix the tests"),
        "an open folder's children collapse as it is carried"
    );
    app.drop_held().unwrap();
    assert!(
        !app.screen().shows("Fix the tests"),
        "the folder stays collapsed once the row is dropped"
    );
}

#[test]
fn a_waiting_session_row_draws_the_desktops_question_mark_icon() {
    let mut config = EngineConfig::new(Root::of::<WaitingShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("role:button[Good morning]").unwrap();
    // The desktop marks the state with `icons/circle-question-mark.svg`; the
    // phone typed a "?" glyph instead, which is the one thing a shared mark
    // must not be. The mark is an icon, so the row carries no "?" text.
    let question_texts: Vec<_> = app
        .screen()
        .layout_nodes()
        .into_iter()
        .filter(|node| {
            node.text
                .as_ref()
                .is_some_and(|text| text.text.text.trim() == "?")
        })
        .collect();
    assert!(
        question_texts.is_empty(),
        "the waiting mark is the desktop's icon, not a typed glyph"
    );
}

#[test]
fn the_new_project_sheet_offers_the_runtimes_places_and_a_path_to_type() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.press("role:button[New project]").unwrap();
    app.wait_for("demo").unwrap();
    // The roots the runtime allows are listed, so a reader can jump to one
    // instead of climbing back to it.
    // Each place is named by its last segment, as a file browser names them.
    assert!(
        app.screen().shows("workspace") && app.screen().shows("projects"),
        "both browse roots are offered as places"
    );
    // And the path is a field: a directory the list would take many steps to
    // reach can be typed instead.
    // The path is the field: tapping it turns the line into an input, so a
    // directory the list would take many steps to reach can be typed.
    // The field opens on the directory being browsed, so the reader edits a
    // path rather than retyping one.
    app.press("text:/workspace").unwrap();
    app.clear("id:project-path").unwrap();
    app.type_text("id:project-path", "/srv/projects/vibex")
        .unwrap();
    app.press("role:button[Open]").unwrap();
    app.wait_for("/srv/projects/vibex").unwrap();
}

#[test]
fn the_conversation_header_raises_itself_when_its_menu_opens() {
    let mut app = start();
    app.wait_for("Good morning").unwrap();
    // The header is a bar on the page until its menu is asked for; opening the
    // menu lifts it out of the page the way a held drawer row is lifted.
    let header_text = |app: &Headless| {
        app.screen()
            .layout_nodes()
            .into_iter()
            .filter(|node| {
                node.text
                    .as_ref()
                    .is_some_and(|text| text.text.text == "Good morning")
            })
            .map(|node| node.bounds.origin.y.0)
            .collect::<Vec<_>>()
    };
    let before = header_text(&app);
    app.press(CONVERSATION_MENU).unwrap();
    app.wait_for("Find in conversation").unwrap();
    let after = header_text(&app);
    // The lifted card is drawn over the page, so the title appears twice: once
    // in the header's place and once in the card standing over it.
    assert!(
        after.len() > before.len(),
        "the header is lifted into a card: {before:?} -> {after:?}"
    );
}

/// The bar's three controls and the prompt card are one instrument, so they
/// wear one fill.
///
/// The dark appearance is where this shows: the card tone the panes used to
/// take sits a step below the composer surface, which left the menu, the title
/// and the workbench reading as three dimmer blocks pinned over the field they
/// belong to. The assertion is a comparison rather than a literal so a palette
/// change moves both ends together.
#[test]
fn the_header_panes_wear_the_prompt_cards_own_fill() {
    // The app's own palette, not the UI set's defaults: `composer_surface` is
    // a blend of `card` toward `secondary`, and without the generated theme
    // those names resolve to a fallback that hides the step this test is about.
    let mut config = EngineConfig::new(
        Root::of::<Shell>().tokens(
            nsh_base::Theme::from_json(include_str!("../../theme.json"))
                .expect("theme.json is generated by gen-theme")
                .into_tokens(),
        ),
    );
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Sessions]").unwrap();
    for (what, color_scheme) in [
        ("light", nsh_core::platform::ColorScheme::Light),
        ("dark", nsh_core::platform::ColorScheme::Dark),
    ] {
        app.set_environment(what, |env| env.color_scheme = color_scheme)
            .unwrap();
        let composer = app
            .screen()
            .view_style("id:composer-card")
            .unwrap()
            .and_then(|style| style.background_color)
            .unwrap_or_else(|| panic!("the prompt card is filled in {what}"));
        for control in [
            "role:button[Sessions]",
            "role:button[/^Conversation menu/]",
            "role:button[Files, Git, and terminal]",
        ] {
            let pane = app
                .screen()
                .view_style(control)
                .unwrap()
                .and_then(|style| style.background_color)
                .unwrap_or_else(|| panic!("`{control}` is a filled pane in {what}"));
            assert_eq!(
                pane, composer,
                "`{control}` wears the prompt card's fill in {what}"
            );
        }
    }
}

/// The drawer's new-session mark lightens with the light appearance, and the
/// dark one keeps the ink it had.
///
/// The mark is a duotone bubble: its own quarter-opacity wash sits under a thin
/// stroke, and both are the ink. On the light page that wash showed as a grey
/// plate, which made a quiet glyph read as a filled control; the dark page
/// swallows the wash, so there the ink is already right and must not move.
///
/// The ink is read off a probe text rather than recomputed here: the point is
/// what the screen is told to draw, not a second copy of the blend.
#[component]
fn DuotoneInkProbe() -> impl IntoElement {
    // The id has to sit on a *nested* span: on a text view's root it names the
    // view, and `span_style` only reads the spans inside one.
    view()
        .size_full()
        .bg(theme::block_page_adaptive())
        .child(
            text("duotone ").child(
                text("probe")
                    .test_id("duotone-ink")
                    .text_color(theme::sidebar_duotone_ink),
            ),
        )
        .child(
            text("muted ").child(
                text("probe")
                    .test_id("muted-ink")
                    .text_color(theme::muted_foreground),
            ),
        )
}

#[test]
fn the_drawers_new_session_mark_lightens_only_in_the_light_appearance() {
    let mut config = EngineConfig::new(
        Root::of::<DuotoneInkProbe>().tokens(
            nsh_base::Theme::from_json(include_str!("../../theme.json"))
                .expect("theme.json is generated by gen-theme")
                .into_tokens(),
        ),
    );
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("duotone probe").unwrap();

    let ink = |app: &Headless, id: &str| {
        app.screen()
            .span_style(&format!("id:{id}"))
            .unwrap()
            .color
            .0
    };
    // Lighter is a higher packed value in the grey the palette uses: compare
    // luminance, not the packed integer, so a hue change cannot invert the
    // answer.
    let luminance = |packed: u32| {
        let channel = |shift: u32| {
            let c = ((packed >> shift) & 0xff) as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(24) + 0.7152 * channel(16) + 0.0722 * channel(8)
    };

    let dark_muted = {
        app.set_environment("dark", |env| {
            env.color_scheme = nsh_core::platform::ColorScheme::Dark
        })
        .unwrap();
        (ink(&app, "duotone-ink"), ink(&app, "muted-ink"))
    };
    assert_eq!(
        dark_muted.0, dark_muted.1,
        "the dark page keeps the muted ink the mark already read well in"
    );

    app.set_environment("light", |env| {
        env.color_scheme = nsh_core::platform::ColorScheme::Light
    })
    .unwrap();
    let light_muted = ink(&app, "muted-ink");
    let light_ink = ink(&app, "duotone-ink");
    assert!(
        luminance(light_ink) > luminance(light_muted),
        "the mark is lighter than the muted ink on the light page"
    );
    // Lighter, not washed out: a graphical object still has to be seen. The
    // page is near-white, so 3:1 is the floor to hold.
    let page = 1.0;
    let contrast = (page + 0.05) / (luminance(light_ink) + 0.05);
    assert!(
        contrast >= 3.0,
        "the mark keeps a graphical object's contrast on the light page, got {contrast:.2}"
    );
}

#[test]
fn a_process_row_is_its_prose_without_a_name_or_actions() {
    let mut config = EngineConfig::new(Root::of::<TurnShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Worked for 2s").unwrap();
    // The turn's answer carries the actions; the process rows above it do not
    // repeat them, so the transcript has one set of controls per turn.
    assert!(
        app.screen().matches("role:button[Fork]").unwrap(),
        "the answer keeps the row actions"
    );
    // The prose is the prose: the Agent is named by the turn's fold above, so
    // no paragraph — the answer's included — repeats its name.
    let named = app
        .screen()
        .layout_nodes()
        .into_iter()
        .filter(|node| {
            node.text
                .as_ref()
                .is_some_and(|text| text.text.text == "Claude")
        })
        .count();
    assert_eq!(named, 0, "no paragraph repeats the Agent's name");
}

#[component]
fn ManyAgentsRuntimeShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let runtime_open = signal(false);
    host.runtime_open = runtime_open;
    host.on_open_runtime = Rc::new(move || runtime_open.set(true));
    host.on_close_runtime = Rc::new(move || runtime_open.set(false));
    let agents = [
        (
            "deepseek-harness",
            "DeepSeek Harness",
            "DeepSeek",
            "deepseek-chat",
            false,
        ),
        ("claude-code", "Claude Code", "Anthropic", "Claude 4", false),
        ("codex", "OpenAI Codex", "OpenAI", "GPT-5", false),
        ("gemini", "Gemini CLI", "Google", "Gemini 2.5 Pro", false),
        ("opencode", "OpenCode", "OpenRouter", "Sonnet 4", false),
        (
            "antigravity",
            "Google Antigravity",
            "Antigravity",
            "Gemini 3 Pro",
            true,
        ),
    ];
    host.runtime_options.set(
        agents
            .into_iter()
            .map(
                |(agent_id, agent, provider, model, selected)| RuntimeOptionView {
                    id: format!("{agent_id}:{model}"),
                    agent_id: agent_id.to_owned(),
                    agent: agent.to_owned(),
                    model_id: model.to_lowercase().replace(' ', "-"),
                    model: model.to_owned(),
                    source_key: format!("provider:{agent_id}"),
                    source_label: provider.to_owned(),
                    detail: String::new(),
                    available: true,
                    preferred: false,
                    selected,
                },
            )
            .collect(),
    );
    session::session(host)
}

#[test]
fn opening_agent_settings_reveals_an_offscreen_selected_agent_chip() {
    let mut config = EngineConfig::new(Root::of::<ManyAgentsRuntimeShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Model").unwrap();
    app.press("Model").unwrap();
    app.wait_for("Session settings").unwrap();

    let chip_bounds = |app: &Headless, label: &str| {
        app.screen()
            .layout_nodes()
            .into_iter()
            .find(|node| {
                node.text
                    .as_ref()
                    .is_some_and(|text| text.text.text == label)
            })
            .map(|node| node.bounds)
            .unwrap_or_else(|| panic!("expected chip label `{label}` in layout tree"))
    };

    let selected = chip_bounds(&app, "Google Antigravity");
    let first = chip_bounds(&app, "DeepSeek Harness");
    assert!(
        selected.origin.x.0 >= 0.0 && selected.origin.x.0 + selected.size.width.0 <= 390.0,
        "selected Agent chip must scroll into the 390px viewport on open, got {selected:?}"
    );
    assert!(
        first.origin.x.0 < 0.0,
        "leading Agent chip should have scrolled left out of the viewport, got {first:?}"
    );
    assert!(
        app.screen().commands().iter().any(|(_, command)| matches!(
            command,
            nsh_core::Command::ScrollTo {
                x,
                animated: false,
                ..
            } if x.0 > 0.0
        )),
        "opening the sheet should jump the horizontal Agent strip without animation"
    );
}

#[test]
fn composer_input_defaults_to_a_single_line_and_grows_for_multiline_text() {
    let mut app = start();
    app.wait_for(COMPOSER).unwrap();
    let input_id = app.screen().id(COMPOSER).unwrap();
    let nodes = app.screen().layout_nodes();
    let input_node = nodes
        .iter()
        .find(|node| node.id == input_id)
        .expect("composer input node");
    let composer_container = nodes
        .iter()
        .find(|node| node.id == input_node.parent)
        .expect("composer card node");
    let initial_height = input_node.bounds.size.height.0;
    assert!(
        initial_height < 42.0,
        "empty composer input should default to a single line with breathing padding, got {initial_height}pt"
    );
    assert!(
        input_node.bounds.origin.y.0 >= composer_container.bounds.origin.y.0 + 7.5,
        "composer input should have breathing room from the top of the card ({:?} inside {:?})",
        input_node.bounds,
        composer_container.bounds
    );
    app.type_text(COMPOSER, "Line one\nLine two\nLine three")
        .unwrap();
    let multiline_height = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|node| node.id == input_id)
        .map(|node| node.bounds.size.height.0)
        .expect("multiline composer input node");
    assert!(
        multiline_height > initial_height + 20.0,
        "multiline text should expand the composer input ({initial_height}pt -> {multiline_height}pt)"
    );
}

#[test]
fn new_session_places_workspace_above_composer_and_uses_unified_agent_settings() {
    let mut app = start();
    app.press("role:button[Sessions]").unwrap();
    app.press(NEW_SESSION).unwrap();
    app.wait_for("role:button[Choose workspace]").unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for(COMPOSER).unwrap();

    let workspace_id = app.screen().id("role:button[Choose workspace]").unwrap();
    let composer_id = app.screen().id(COMPOSER).unwrap();
    let nodes = app.screen().layout_nodes();
    let workspace_bounds = nodes
        .iter()
        .find(|node| node.id == workspace_id)
        .map(|node| node.bounds)
        .expect("workspace trigger on new-session page");
    let composer_bounds = nodes
        .iter()
        .find(|node| node.id == composer_id)
        .map(|node| node.bounds)
        .expect("new-session composer input");
    assert!(
        workspace_bounds.origin.y.0 + workspace_bounds.size.height.0 < composer_bounds.origin.y.0,
        "workspace picker must live on the page above the composer ({workspace_bounds:?} vs {composer_bounds:?})"
    );

    // Tapping the new-session runtime pill opens the unified Session settings sheet,
    // not the removed "Agent and model" picker.
    app.press("Sonnet").unwrap();
    app.wait_for("Session settings").unwrap();
    assert!(!app.screen().shows("Agent and model"));
    assert!(app.screen().shows("Pro"));
    app.press("role:button[Codex]").unwrap();
    app.wait_for("role:button[Team]").unwrap();
    app.wait_for("GPT-5").unwrap();
    app.press("GPT-5").unwrap();
    app.press("role:button[Reasoning]").unwrap();
    app.wait_for("High").unwrap();
    app.press("High").unwrap();
    assert!(app.screen().shows("Session settings"));
    app.press("role:button[Close]").unwrap();
    app.wait_for_gone("Session settings", std::time::Duration::from_secs(3))
        .unwrap();

    // The composer pill reflects both the new model and the reasoning depth on its right.
    assert!(app.screen().shows("GPT-5"));
    assert!(app.screen().shows("High"));
}

#[test]
fn deleting_a_session_asks_before_it_happens() {
    let mut config = EngineConfig::new(Root::of::<OneSessionShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.answer_dialogs_myself();
    app.wait_for("Sessions").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.long_press("role:button[Fix the tests]").unwrap();
    app.press("role:button[Delete]").unwrap();
    // The row is still there, and the alert is what asks: a long press
    // followed by a tap is one slip away from losing a conversation.
    let dialog = app
        .pending_dialog()
        .expect("deleting a session asks first")
        .clone();
    assert_eq!(dialog.title.as_deref(), Some("Delete this session?"));
    assert!(
        dialog
            .buttons
            .iter()
            .any(|button| button.style == nsh_core::DialogButtonStyle::Destructive),
        "the alert's own button is the one that deletes"
    );
    assert!(app.screen().shows("Fix the tests"));
    app.answer_dialog(nsh_testing::DialogAnswer::Press("Delete".into()))
        .unwrap();
    app.wait_for_gone("text:Fix the tests", std::time::Duration::from_secs(5))
        .unwrap();
}

#[test]
fn dissolving_a_group_and_deleting_a_folder_ask_first() {
    for (shell, row, entry, title) in [
        ("group", "Pair", "Dissolve group", "Dissolve this group?"),
        ("folder", "Work", "Delete", "Delete this folder?"),
    ] {
        let mut config = match shell {
            "group" => EngineConfig::new(Root::of::<GroupShell>()),
            _ => EngineConfig::new(Root::of::<FolderShell>()),
        };
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
        let mut app = Headless::start(config).unwrap();
        app.answer_dialogs_myself();
        app.wait_for("Sessions").unwrap();
        app.press("role:button[Sessions]").unwrap();
        app.long_press(&format!("role:button[{row}]")).unwrap();
        app.press(&format!("role:button[{entry}]")).unwrap();
        let dialog = app
            .pending_dialog()
            .expect("a destructive command asks first")
            .clone();
        assert_eq!(dialog.title.as_deref(), Some(title), "{shell}");
        app.answer_dialog(nsh_testing::DialogAnswer::Press("Cancel".into()))
            .unwrap();
        assert!(
            app.pending_dialog().is_none(),
            "{shell}: cancelling runs nothing"
        );
        assert!(app.screen().shows(row), "{shell}: the row is still there");
    }
}

/// A drawer long enough to scroll, so a carried row can be pushed past what is
/// on screen and the list has to move under it.
#[component]
fn LongListShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.sessions.set(
        (1..=12)
            .map(|n| SessionSummary {
                id: format!("s{n}"),
                title: format!("Session {n}"),
                agent: "Claude".to_owned(),
                meta: "2m".to_owned(),
                state: SessionState::Idle,
                terminal: false,
                project_id: "p1".to_owned(),
                project_name: "vibex".to_owned(),
                workspace_id: "w1".to_owned(),
                workspace_label: "main".to_owned(),
            })
            .collect(),
    );
    session::session(host)
}

#[test]
fn a_carried_row_lands_and_the_next_drag_is_accepted() {
    // Carrying a row and putting it down has to end the carry: the page's card
    // leaves with the finger, and the next gesture is taken by its own row. A
    // carry that never ended kept the card over the page and refused every
    // later drag as "already carrying".
    let mut config = EngineConfig::new(Root::of::<LongListShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(700.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Sessions").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Session 1").unwrap();
    // Carry a row far enough that the list scrolls under it.
    app.drag(
        "role:button[Session 12]",
        nsh_core::geometry::Point::new(px(0.0), px(-620.0)),
        DragOptions::default().hold(std::time::Duration::from_millis(900)),
    )
    .unwrap();
    // The carried card is gone with the finger: the row reads once.
    assert_eq!(
        app.screen()
            .texts()
            .iter()
            .filter(|text| **text == "Session 12")
            .count(),
        1,
        "the carried card is not left over the page"
    );
    // And the next drag is taken by its own row rather than refused.
    app.drag(
        "role:button[Session 2]",
        nsh_core::geometry::Point::new(px(0.0), px(-90.0)),
        DragOptions::default().hold(std::time::Duration::from_millis(700)),
    )
    .unwrap();
    assert!(app.screen().shows("Session 2"), "the drawer is drawn again");
}

#[test]
fn git_remote_buttons_spin_only_the_pressed_action_and_disable_siblings() {
    let mut app = start();
    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("role:button[Changes]").unwrap();
    app.press("role:button[Changes]").unwrap();
    app.wait_for("role:button[Fetch]").unwrap();

    // Initially none of the remote buttons is spinning.
    assert!(!app.screen().matches("id:git-remote-spinner-fetch").unwrap());
    assert!(!app.screen().matches("id:git-remote-spinner-pull").unwrap());
    assert!(!app.screen().matches("id:git-remote-spinner-push").unwrap());

    // Pressing Pull spins only Pull and disables Fetch and Push.
    app.press("role:button[Pull]").unwrap();
    app.wait_for("id:git-remote-spinner-pull").unwrap();
    assert!(
        !app.screen().matches("id:git-remote-spinner-fetch").unwrap(),
        "Fetch must not spin while Pull is running"
    );
    assert!(
        !app.screen().matches("id:git-remote-spinner-push").unwrap(),
        "Push must not spin while Pull is running"
    );
    // Pressing a sibling while Pull is busy must not switch the spinner to Fetch.
    let _ = app.press("role:button[Fetch]");
    assert!(app.screen().matches("id:git-remote-spinner-pull").unwrap());
    assert!(!app.screen().matches("id:git-remote-spinner-fetch").unwrap());
}

#[test]
fn commit_detail_collapses_message_body_by_default_and_toggles_on_press() {
    let mut app = start();
    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("role:button[Changes]").unwrap();
    app.press("role:button[Changes]").unwrap();
    app.wait_for("role:button[Commits]").unwrap();
    app.press("role:button[Commits]").unwrap();
    app.wait_for("Initial commit").unwrap();
    app.press("Initial commit").unwrap();

    // Subject and expand toggle appear, while the multi-line body starts collapsed.
    app.wait_for("id:commit-message-toggle").unwrap();
    assert!(app.screen().shows("Initial commit"));
    assert!(
        !app.screen().matches("id:commit-message-body").unwrap(),
        "commit message body must start collapsed"
    );

    // Tapping the commit header expands the full commit message body.
    app.press("id:commit-message-toggle").unwrap();
    app.wait_for("id:commit-message-body").unwrap();
    assert!(
        app.screen()
            .shows("Detailed explanation of the commit\nwith a second line.")
    );

    // Tapping again collapses the body back to subject-only.
    app.press("id:commit-message-toggle").unwrap();
    app.wait_for_gone("id:commit-message-body", std::time::Duration::from_secs(3))
        .unwrap();
}

#[test]
fn readonly_file_viewer_supports_selection_and_copy_without_editing() {
    let mut config = EngineConfig::new(Root::of::<Shell>());
    config.environment.os = nsh_core::platform::Os::Android;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Files, Git, and terminal]")
        .unwrap();
    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("README.md").unwrap();
    app.press("src").unwrap();
    app.wait_for("main.rs").unwrap();
    app.press("main.rs").unwrap();
    app.wait_for("fn main() {").unwrap();

    // The read-only source viewer mounts no `<input>` inside the document so
    // tapping file content never raises the soft keyboard on mobile.
    assert_eq!(
        app.screen()
            .count("id:file-content >> role:textbox")
            .unwrap(),
        0
    );
    assert_eq!(app.screen().count("role:textbox").unwrap(), 0);

    // Code lines live inside a native `SelectableView` (supporting OS selection
    // handles, Copy, and Select All), while the line-number gutter stays outside.
    assert!(app.screen().in_selectable_view("fn main() {").unwrap());
    assert!(!app.screen().in_selectable_view("id:file-gutter").unwrap());

    // Tapping file content keeps zero textboxes mounted and leaves the file untouched.
    app.press("fn main() {").unwrap();
    assert_eq!(app.screen().count("role:textbox").unwrap(), 0);
    assert!(app.screen().shows("fn main() {"));
}

#[test]
fn the_git_rollback_button_tracks_selection_and_reverts_on_confirm() {
    let mut app = start();
    let dialogs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = dialogs.clone();
    app.on_dialog(move |dialog| {
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let rollback = dialog
            .buttons
            .iter()
            .find(|button| button.text == "Rollback")
            .expect("the alert offers Rollback");
        nsh_testing::DialogAnswer::Press(rollback.text.clone())
    });

    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("role:button[Changes]").unwrap();
    app.press("role:button[Changes]").unwrap();
    app.wait_for("src/main.rs").unwrap();

    // Deselecting all changes disables the rollback control; selecting them
    // again enables it.
    app.press("role:button[Select all changes]").unwrap();
    assert!(
        app.press("role:button[Rollback selected]").is_err(),
        "rollback must be disabled when no changes are selected"
    );
    app.press("role:button[Select all changes]").unwrap();

    // Pressing rollback while selected opens one confirmation dialog and
    // discards the selected change once confirmed.
    app.press("role:button[Rollback selected]").unwrap();
    app.wait_for("No changes").unwrap();
    assert_eq!(dialogs.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn the_git_commit_message_stays_above_the_keyboard() {
    const HEIGHT: f32 = 844.0;
    const KEYBOARD: f32 = 340.0;
    let mut config = EngineConfig::new(Root::of::<Shell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(HEIGHT));
    config.environment.os = nsh_core::platform::Os::Android;
    config.environment.safe_area.top = px(44.0);
    config.environment.safe_area.bottom = px(24.0);
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Files, Git, and terminal]")
        .unwrap();
    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("role:button[Changes]").unwrap();
    app.press("role:button[Changes]").unwrap();
    app.wait_for("text:Commit message").unwrap();

    let bounds_of = |app: &Headless, query: &str| {
        app.screen()
            .layout(query)
            .unwrap()
            .unwrap_or_else(|| panic!("expected `{query}` on screen"))
            .bounds
    };
    let field_at_rest = bounds_of(&app, "text:Commit message");
    let commit_at_rest = bounds_of(&app, "role:button[Commit]");

    app.set_environment("keyboard up", |env| env.keyboard_height = px(KEYBOARD))
        .unwrap();

    let field_lifted = bounds_of(&app, "text:Commit message");
    let commit_lifted = bounds_of(&app, "role:button[Commit]");
    let keyboard_top = HEIGHT - KEYBOARD;
    let field_bottom = field_lifted.origin.y.0 + field_lifted.size.height.0;
    let commit_bottom = commit_lifted.origin.y.0 + commit_lifted.size.height.0;
    assert!(
        field_bottom <= keyboard_top + 0.5,
        "commit message input must stay above the keyboard: {field_lifted:?}, keyboard top {keyboard_top}"
    );
    assert!(
        commit_bottom <= keyboard_top + 0.5,
        "commit button must stay above the keyboard: {commit_lifted:?}, keyboard top {keyboard_top}"
    );
    assert!(
        field_lifted.origin.y.0 < field_at_rest.origin.y.0
            && commit_lifted.origin.y.0 < commit_at_rest.origin.y.0,
        "commit bar must lift with the keyboard: field {field_at_rest:?} -> {field_lifted:?}, button {commit_at_rest:?} -> {commit_lifted:?}"
    );
    assert!(
        keyboard_top - field_bottom <= 16.0,
        "commit bar must not double-pad for the bottom safe area while the keyboard is up: bottom {field_bottom}, keyboard top {keyboard_top}"
    );
}

#[component]
fn SwitcherShell() -> impl IntoElement {
    let switched = signal(false);
    let mut host = host_with(None, None);
    host.on_switch_runtime = Rc::new(move || switched.set(true));
    on_back_press(session::handle_back);
    view()
        .size_full()
        .child(session::session(host))
        .child(when(move || switched.get(), || text("switcher-opened")))
}

#[test]
fn opening_runtime_switcher_from_left_pane_keeps_left_pane_open() {
    let config = EngineConfig::new(Root::of::<SwitcherShell>());
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Sessions]").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("role:button[Switch runtime]").unwrap();
    let before = app
        .screen()
        .layout("id:sessions-page")
        .unwrap()
        .unwrap()
        .bounds;

    app.press("role:button[Switch runtime]").unwrap();
    app.wait_for("switcher-opened").unwrap();

    // The pager must stay on the left pane so returning from the switcher lands
    // back on the left pane rather than the main conversation screen.
    let after = app
        .screen()
        .layout("id:sessions-page")
        .unwrap()
        .unwrap()
        .bounds;
    assert!(
        (after.origin.x.0 - before.origin.x.0).abs() < 1.0,
        "sessions pane must stay open when entering runtime switcher: before {before:?}, after {after:?}"
    );
}

#[component]
fn UpdateShell() -> impl IntoElement {
    let installed = signal(None::<SharedString>);
    vibex_mobile_ui::update::status().set(vibex_mobile_ui::update::Availability::Available {
        version: "9.9.9".to_owned(),
        download: Some("https://example.com/vibex-9.9.9.apk".to_owned()),
    });
    spawn(async move {
        loop {
            timer(std::time::Duration::from_millis(20)).await;
            if let Some(url) = vibex_mobile_ui::update::take_install() {
                installed.set(Some(url.into()));
                break;
            }
        }
    });
    on_back_press(session::handle_back);
    view()
        .size_full()
        .child(session::session(host_with(None, None)))
        .child(when(
            move || installed.get().is_some(),
            move || text(move || installed.get().unwrap_or_default()),
        ))
}

#[test]
fn update_button_sits_left_of_settings_in_drawer_footer_and_queues_install() {
    let config = EngineConfig::new(Root::of::<UpdateShell>());
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Sessions]").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("role:button[Install update]").unwrap();

    let update_bounds = app
        .screen()
        .layout("id:sessions-page >> role:button[Install update]")
        .unwrap()
        .expect("update button in drawer footer")
        .bounds;
    let settings_bounds = app
        .screen()
        .layout("id:sessions-page >> role:button[Settings]")
        .unwrap()
        .expect("settings button in drawer footer")
        .bounds;
    assert!(
        update_bounds.origin.x.0 + update_bounds.size.width.0 <= settings_bounds.origin.x.0,
        "drawer update button must sit to the left of Settings: update={update_bounds:?}, settings={settings_bounds:?}"
    );
    assert!(
        (update_bounds.origin.y.0 - settings_bounds.origin.y.0).abs() < 1.0,
        "drawer update button must align vertically with Settings: update={update_bounds:?}, settings={settings_bounds:?}"
    );

    app.press("id:sessions-page >> role:button[Install update]")
        .unwrap();
    app.wait_for("text:https://example.com/vibex-9.9.9.apk")
        .unwrap();
}

#[test]
fn the_drawer_filter_and_sort_sheet_narrows_sorts_and_resets_from_empty_state() {
    let config = EngineConfig::new(Root::of::<Shell>());
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Sessions]").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:sidebar-session-filter").unwrap();

    // Open the filter & sort sheet from the Projects header funnel button.
    app.press("id:sidebar-session-filter").unwrap();
    app.wait_for("id:sidebar-session-filter-today").unwrap();
    app.wait_for("id:sidebar-session-filter-running").unwrap();
    app.wait_for("id:sidebar-session-sort-title").unwrap();

    // Narrow to Today first, then combine with Running: sheet stays open so
    // filters can be combined without reopening.
    app.press("id:sidebar-session-filter-today").unwrap();
    app.press("id:sidebar-session-filter-running").unwrap();
    app.wait_for("id:sidebar-session-filter-failed").unwrap();

    // Narrow to Failed instead (no sessions in fixture are Failed) -> empty state.
    app.press("id:sidebar-session-filter-today").unwrap();
    app.press("id:sidebar-session-filter-running").unwrap();
    app.press("id:sidebar-session-filter-failed").unwrap();

    // Back closes the filter sheet without leaving the drawer.
    app.back().unwrap();
    app.wait_for_gone(
        "id:sidebar-session-filter-all",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("id:sidebar-clear-session-filter").unwrap();

    // Tapping "Show all sessions" in the empty state restores every session row.
    app.press("id:sidebar-clear-session-filter").unwrap();
    app.wait_for("id:sessions-page >> text:Good morning")
        .unwrap();
    app.wait_for("id:sessions-page >> text:Fix the tests")
        .unwrap();

    // Sort by Title puts "Fix the tests" above "Good morning".
    app.press("id:sidebar-session-filter").unwrap();
    app.wait_for("id:sidebar-session-sort-title").unwrap();
    app.press("id:sidebar-session-sort-title").unwrap();
    app.back().unwrap();
    app.wait_for_gone(
        "id:sidebar-session-filter-all",
        std::time::Duration::from_secs(3),
    )
    .unwrap();

    let fix_bounds = app
        .screen()
        .layout("id:sessions-page >> text:Fix the tests")
        .unwrap()
        .expect("Fix the tests row")
        .bounds;
    let morning_bounds = app
        .screen()
        .layout("id:sessions-page >> text:Good morning")
        .unwrap()
        .expect("Good morning row")
        .bounds;
    assert!(
        fix_bounds.origin.y.0 < morning_bounds.origin.y.0,
        "Title sort should place 'Fix the tests' above 'Good morning': fix={fix_bounds:?}, morning={morning_bounds:?}"
    );
}

static LOCATE_REVEAL_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[component]
fn LocateSessionShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    host.sidebar.on_reveal_active = Rc::new(|| {
        LOCATE_REVEAL_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    session::session(host)
}

#[component]
fn NoActiveSessionLocateShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.active.set(None);
    session::session(host)
}

#[test]
fn the_drawer_locate_button_sits_left_of_filter_and_reveals_the_active_session() {
    LOCATE_REVEAL_COUNT.store(0, std::sync::atomic::Ordering::SeqCst);
    let config = EngineConfig::new(Root::of::<LocateSessionShell>());
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Sessions]").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:sidebar-locate-session").unwrap();
    app.wait_for("id:sidebar-session-filter").unwrap();

    // Locate icon button sits immediately to the left of the filter icon button,
    // aligned on the same Projects header row.
    let locate_bounds = app
        .screen()
        .layout("id:sidebar-locate-session")
        .unwrap()
        .expect("locate button")
        .bounds;
    let filter_bounds = app
        .screen()
        .layout("id:sidebar-session-filter")
        .unwrap()
        .expect("filter button")
        .bounds;
    assert!(
        locate_bounds.origin.x.0 + locate_bounds.size.width.0 <= filter_bounds.origin.x.0,
        "locate button must sit to the left of filter button: locate={locate_bounds:?}, filter={filter_bounds:?}"
    );
    assert!(
        (locate_bounds.origin.y.0 - filter_bounds.origin.y.0).abs() < 1.0,
        "locate button must align vertically with filter button: locate={locate_bounds:?}, filter={filter_bounds:?}"
    );
    assert!(app.screen().enabled("id:sidebar-locate-session").unwrap());

    // Typing a search that hides the active session and pressing locate clears
    // the search and calls on_reveal_active.
    app.type_text("text:Search sessions", "Fix the tests")
        .unwrap();
    app.wait_for_gone(
        "id:sessions-page >> text:Good morning",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.press("id:sidebar-locate-session").unwrap();
    app.wait_for("id:sessions-page >> text:Good morning")
        .unwrap();
    assert_eq!(
        LOCATE_REVEAL_COUNT.load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    // Locate current session is no longer duplicated in the Sidebar options menu.
    app.press("role:button[Sidebar options]").unwrap();
    app.wait_for("Select or reorder").unwrap();
    assert!(!app.screen().shows("Locate current session"));

    // Without an active session, the locate icon button is disabled.
    let no_active = EngineConfig::new(Root::of::<NoActiveSessionLocateShell>());
    let mut app_no_active = Headless::start(no_active).unwrap();
    app_no_active.wait_for("role:button[Sessions]").unwrap();
    app_no_active.press("role:button[Sessions]").unwrap();
    app_no_active.wait_for("id:sidebar-locate-session").unwrap();
    assert!(
        !app_no_active
            .screen()
            .enabled("id:sidebar-locate-session")
            .unwrap()
    );
}

/// A turn that is still running, so its fold prints a live count.
#[component]
fn RunningTurnShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let now = nsh_core::time::unix_ms() as i64;
    let mut header = entry("h1", EntryKind::ProcessHeader, "Working for 0s", "");
    header.expanded = true;
    header.expandable = true;
    header.turn_id = "t1".to_owned();
    header.started_at_ms = now;
    header.ended_at_ms = 0;
    header.complete = false;
    let mut user = entry("u1", EntryKind::User, "", "Start the build");
    user.turn_id = "t1".to_owned();
    let mut tool = entry("t1", EntryKind::Tool, "cargo test", "Running");
    tool.streaming = true;
    tool.parent_id = Some(header.id.clone());
    host.timeline = signal(vec![user, header, tool]);
    session::session(host)
}

/// A running turn's "worked for" follows the clock once a second.
///
/// On the desktop a running turn's duration is rebuilt by a one-second tick, so
/// the number goes up while the Agent works. The phone had no such tick: its
/// label only changed when some other event happened to redraw the row, which is
/// why an open session's count sat still for seconds and then jumped. The
/// header now reads a tick of its own, and a minute of app time must show as
/// fifty-nine seconds more than the start.
#[test]
fn a_running_turn_counts_its_seconds() {
    let mut config = EngineConfig::new(Root::of::<RunningTurnShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    config.clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Working for 0s").unwrap();
    app.run_for(std::time::Duration::from_secs(3)).unwrap();
    app.wait_for("Working for 3s").unwrap();
    app.run_for(std::time::Duration::from_secs(9)).unwrap();
    app.wait_for("Working for 12s").unwrap();
    // The tick stops with the turn: nothing is armed once it settles, so a
    // page left open on a finished conversation does not wake every second.
    assert!(
        app.screen().shows("Working for 12s"),
        "the count keeps the last second the tick wrote"
    );
}

/// A settled turn keeps the span it finished with, whatever the clock does.
#[test]
fn a_finished_turn_keeps_its_worked_for() {
    let mut config = EngineConfig::new(Root::of::<TurnShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    config.clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Worked for 2s").unwrap();
    app.run_for(std::time::Duration::from_secs(30)).unwrap();
    assert!(
        app.screen().shows("Worked for 2s"),
        "a finished turn reports the time it worked, not the time since"
    );
}

/// A turn whose thought is open, so its body hangs off the brain.
#[component]
fn OpenThoughtShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let mut header = entry("h1", EntryKind::ProcessHeader, "Worked for 2s", "");
    header.expanded = true;
    header.expandable = true;
    header.turn_id = "t1".to_owned();
    header.started_at_ms = 1_000;
    header.ended_at_ms = 3_000;
    let mut thought = entry(
        "r1",
        EntryKind::Reasoning,
        "Thought",
        "Looking at the parser before changing it.",
    );
    thought.parent_id = Some(header.id.clone());
    thought.expanded = true;
    thought.expandable = true;
    thought.turn_id = "t1".to_owned();
    let mut answer = entry("a1", EntryKind::Agent, "Claude", "Done");
    answer.conclusion = true;
    answer.turn_id = "t1".to_owned();
    host.timeline = signal(vec![header, thought, answer]);
    session::session(host)
}

/// An opened thought hangs off a line under its icon, as on the desktop.
///
/// The desktop draws a hairline from under the brain down the side of the body,
/// so the prose reads as that row's rather than as a paragraph that happens to
/// sit below it. The phone had none: the fold's rail stops wherever a paragraph
/// begins, and an opened thought is a paragraph. The line is asked for by the
/// opened row itself now, and the rail under the node is what draws it.
#[test]
fn an_opened_thought_hangs_off_its_icon() {
    let mut config = EngineConfig::new(Root::of::<OpenThoughtShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Looking at the parser before changing it.")
        .unwrap();
    let row = app
        .screen()
        .layout("id:step-rail-below")
        .unwrap()
        .expect("the opened thought's connector")
        .bounds;
    assert!(
        row.size.height.0 > 0.0,
        "the connector runs under the thought's icon: {row:?}"
    );
    // It sits on the rail's own column, inside the transcript's gutter, so the
    // body indents beside it rather than the line floating in the middle of the
    // row.
    let rail_slot = 20.0;
    let transcript = app
        .screen()
        .layout("id:transcript")
        .unwrap()
        .expect("the transcript")
        .bounds;
    assert!(
        row.origin.x.0 > transcript.origin.x.0
            && row.origin.x.0 < transcript.origin.x.0 + theme::SPACING_LG + rail_slot,
        "the connector stays in the rail's column: row={row:?}, transcript={transcript:?}"
    );
}

/// A folded thought draws no connector: the line belongs to the opened body.
#[test]
fn a_folded_thought_has_no_connector() {
    let mut config = EngineConfig::new(Root::of::<TurnShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    config.clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Worked for 2s").unwrap();
    assert!(
        !app.screen()
            .shows("Looking at the parser before changing it."),
        "the fixture's thought is folded, so its body is not drawn"
    );
}

#[component]
fn BotShell() -> impl IntoElement {
    use vibex_mobile_ui::screens::{
        bot_activity::{
            BotAuthorizedProjectRowView, BotItemRowView, BotManagedSessionRowView,
            BotMemorySummaryView, BotRoutineRowView, BotWorkerRowView,
        },
        bot_chat::{BotChatBannerView, BotDirectTopicView, BotOfferCardView, BotSidebarRowView},
        needs_you_inbox::{NeedsYouCardView, SnoozePresetView},
        session::BotSessionHost,
    };

    let mut host = host_with(None, None);
    let mut bot = BotSessionHost::inert();
    let nova_topics = vec![BotDirectTopicView {
        bot_id: "bot-nova".to_owned(),
        session_id: "sess-nova-home".to_owned(),
        title: "Main chat".to_owned(),
        is_home: true,
        is_archived: false,
        is_active: true,
        is_running: true,
        unread_count: 0,
        pending_attention_count: 1,
        preview: None,
        updated_at_ms: 0,
    }];
    bot.sidebar_bots.set(vec![
        BotSidebarRowView {
            bot_id: "bot-nova".to_owned(),
            name: "Nova".to_owned(),
            avatar_svg: None,
            accent_hex: Some(0x6366F1),
            tag: None,
            expression_label: "Working".to_owned(),
            second_line: "Running 1 background task".to_owned(),
            second_line_tone: vibex_mobile_ui::screens::bot_chat::BotSecondLineTone::Accent,
            activity_ts_ms: 0,
            active_workers: 1,
            managed_session_count: 1,
            needs_you_count: 1,
            unread_count: 0,
            is_running: true,
            is_paused: false,
            is_quota_limited: false,
            active: true,
            bot_kind: Default::default(),
            topics_supported: true,
            topics: nova_topics.clone(),
        },
        BotSidebarRowView {
            bot_id: "bot-echo".to_owned(),
            name: "Echo".to_owned(),
            avatar_svg: None,
            accent_hex: Some(0x0EA5E9),
            tag: None,
            expression_label: "Idle".to_owned(),
            second_line: "Persistent engineering Bot".to_owned(),
            second_line_tone: vibex_mobile_ui::screens::bot_chat::BotSecondLineTone::Muted,
            activity_ts_ms: 0,
            active_workers: 0,
            managed_session_count: 0,
            needs_you_count: 0,
            unread_count: 3,
            is_running: false,
            is_paused: false,
            is_quota_limited: false,
            active: false,
            bot_kind: Default::default(),
            topics_supported: true,
            topics: Vec::new(),
        },
    ]);
    bot.needs_you_count.set(1);
    bot.chat.banner.set(Some(BotChatBannerView {
        bot_id: "bot-nova".to_owned(),
        bot_name: "Nova".to_owned(),
        bot_description: "Autonomous engineering partner".to_owned(),
        is_cloud_assistant: false,
        expression_label: "Working".to_owned(),
        is_paused: false,
        authority_host_label: "mac-mini".to_owned(),
        is_headless_server: true,
        avatar_svg: None,
        active_worker_count: 1,
        managed_session_count: 1,
        managed_controlled_count: 1,
        needs_you_count: 1,
        needs_you_preview_title: Some("Approve release push".to_owned()),
        first_look_summary: Some("First Look checklist · 2/3".to_owned()),
        quota_resume_caption: None,
        offers: vec![BotOfferCardView {
            offer_id: "authorize_project:proj_1".to_owned(),
            title: "Authorize access to vibex".to_owned(),
            description: "Allow this Bot to delegate worktree workers inside vibex.".to_owned(),
            action_label: "Authorize project".to_owned(),
            accepted: false,
        }],
        active_session_id: Some("sess-nova-home".to_owned()),
        active_topic_title: "Main chat".to_owned(),
        active_topic_is_home: true,
        active_topic_is_archived: false,
        topic_count: 1,
        topics_supported: true,
        topics: nova_topics,
    }));

    let sidebar_bots = bot.sidebar_bots;
    bot.on_reorder_bot = Rc::new(move |bot_id: &str, delta: isize| {
        sidebar_bots.update(|rows| {
            if let Some(from) = rows.iter().position(|r| r.bot_id == bot_id) {
                let max_idx = rows.len().saturating_sub(1) as isize;
                let to = (from as isize + delta).clamp(0, max_idx) as usize;
                if to != from {
                    let moved = rows.remove(from);
                    rows.insert(to, moved);
                }
            }
        });
    });

    let activity_open = bot.activity.open;
    let activity_bot_id = bot.activity.bot_id;
    let activity_name = bot.activity.bot_name;
    let activity_expression = bot.activity.expression_label;
    let activity_description = bot.activity.description;
    let activity_host = bot.activity.authority_host_label;
    let activity_runtime = bot.activity.runtime_summary;
    let activity_autonomy = bot.activity.autonomy_label;
    let activity_reply_style = bot.activity.reply_style_label;
    let activity_execution = bot.activity.execution_policy_label;
    let activity_routines = bot.activity.routines;
    let activity_authorized_projects = bot.activity.authorized_projects;
    let activity_managed_sessions = bot.activity.managed_sessions;
    let activity_memory = bot.activity.memory;
    let activity_workers = bot.activity.workers;
    let activity_items = bot.activity.items;
    let open_activity: Rc<dyn Fn(&str)> = Rc::new(move |bot_id| {
        activity_bot_id.set(SharedString::from(bot_id.to_owned()));
        activity_name.set(SharedString::from("Nova"));
        activity_expression.set(SharedString::from("Working"));
        activity_description.set(SharedString::from("Release coordinator"));
        activity_host.set(SharedString::from("mac-mini"));
        activity_runtime.set(SharedString::from("claude · sonnet"));
        activity_autonomy.set(SharedString::from("Standard engineering"));
        activity_reply_style.set(SharedString::from("Concise"));
        activity_execution.set(SharedString::from("Delegate code work to workers"));
        activity_routines.set(vec![BotRoutineRowView {
            id: "routine-1".to_owned(),
            title: "Morning release check".to_owned(),
            schedule: "Daily 09:00".to_owned(),
            enabled: true,
        }]);
        activity_authorized_projects.set(vec![BotAuthorizedProjectRowView {
            project_id: "proj_1".to_owned(),
            name: "vibex".to_owned(),
            root_path: "/repo/vibex".to_owned(),
            authorized: true,
        }]);
        activity_managed_sessions.set(vec![BotManagedSessionRowView {
            session_id: "one".to_owned(),
            title: "Release branch triage".to_owned(),
            project_name: "vibex".to_owned(),
            custody_label: "Bot controlled".to_owned(),
            is_paused_by_human: false,
        }]);
        activity_memory.set(BotMemorySummaryView {
            home_dir: "/home/dev/.vibex/bots/nova/home".to_owned(),
            global_lines: 12,
            global_max_lines: 200,
            global_kib: 2,
            global_max_kib: 64,
            has_soul_drift: false,
            excerpt: "Remember mobile conventions".to_owned(),
            soul_excerpt: "Stay concise and verify tests.".to_owned(),
            topics: Vec::new(),
            recent_journal: Vec::new(),
            look_around_enabled: true,
            look_around_interval_minutes: 30,
        });
        activity_workers.set(vec![BotWorkerRowView {
            delegation_id: "del-1".to_owned(),
            title: "Fix mobile Bot banner".to_owned(),
            status: "running".to_owned(),
            child_session_id: Some("one".to_owned()),
            human_controlled: false,
        }]);
        activity_items.set(vec![BotItemRowView {
            id: "item-1".to_owned(),
            number: 7,
            title: "Ship mobile Bot integration".to_owned(),
            status: "Working".to_owned(),
        }]);
        activity_open.set(true);
    });
    bot.chat.on_open_activity = open_activity;

    let inbox_open = bot.needs_you_inbox.open;
    let inbox_items = bot.needs_you_inbox.items;
    let open_inbox: Rc<dyn Fn()> = Rc::new(move || {
        inbox_items.set(vec![NeedsYouCardView {
            id: "ny-1".to_owned(),
            bot_id: "bot-nova".to_owned(),
            bot_name: "Nova".to_owned(),
            avatar_svg: None,
            title: "Approve release push".to_owned(),
            detail: "Worker wants to push tag v0.1.15".to_owned(),
            options: Vec::new(),
            target_session_id: "one".to_owned(),
            can_approve: true,
            can_snooze: true,
            can_dismiss: true,
            snooze_presets: vec![SnoozePresetView {
                key: "today_18".to_owned(),
                label: "Today 18:00".to_owned(),
                until_ms: 1_900_000_000_000,
            }],
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
        }]);
        inbox_open.set(true);
    });
    bot.on_open_needs_you = open_inbox.clone();
    bot.chat.on_open_needs_you = open_inbox;

    let banner_sig = bot.chat.banner;
    bot.chat.on_accept_offer = Rc::new(move |_, offer_id| {
        banner_sig.update(|banner| {
            if let Some(b) = banner.as_mut() {
                for offer in &mut b.offers {
                    if offer.offer_id == offer_id {
                        offer.accepted = true;
                        offer.action_label = "Authorized".to_owned();
                    }
                }
            }
        });
    });

    on_back_press(session::handle_back);
    host.bot = bot;
    session::session(host)
}

#[test]
fn bot_sidebar_chat_banner_activity_and_needs_you_wire_end_to_end() {
    let mut config = EngineConfig::new(Root::of::<BotShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();

    // 1. Dedicated floating Bot chat header renders, while project-authorization
    // offers stay hidden in direct chat (project access lives in Bot Detail -> Computer).
    app.wait_for("id:mobile-bot-chat-header-avatar").unwrap();
    app.wait_for("Nova").unwrap();
    assert!(
        !app.screen().matches("Authorize access to vibex").unwrap(),
        "direct Bot chat must not render the top authorize-project offer banner"
    );
    assert!(
        !app.screen()
            .matches("role:button[Authorize project]")
            .unwrap(),
        "direct Bot chat must not render the authorize-project action button"
    );
    app.wait_for("Message Nova…").unwrap();

    // Bot menu omits Workbench, and swiping left from Bot chat cannot open Workbench.
    app.press("role:button[Bot menu]").unwrap();
    app.wait_for("Bot details").unwrap();
    assert!(
        !app.screen().matches("Workbench").unwrap(),
        "Bot menu must not offer Workbench"
    );
    app.back().unwrap();
    app.wait_for_gone("Bot details", std::time::Duration::from_secs(3))
        .unwrap();
    app.drag(
        "id:transcript",
        nsh_core::geometry::Point::new(px(-140.0), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    assert!(
        !app.screen().matches("role:button[Changes]").unwrap(),
        "swiping left on a Bot chat must not open Workbench"
    );
    assert!(
        !app.screen()
            .matches("role:button[Back to session]")
            .unwrap(),
        "swiping left on a Bot chat must not leave the Sessions drawer mounted over chat"
    );

    // 2. Tapping the centered Bot avatar/name opens the full-screen Desktop-aligned Bot Detail page.
    app.press("id:mobile-bot-chat-header-avatar").unwrap();
    app.wait_for("id:bot-detail-page").unwrap();
    app.wait_for("claude · sonnet").unwrap();
    app.wait_for("Morning release check").unwrap();
    app.wait_for("Every 30 min").unwrap();
    app.wait_for("Standard engineering").unwrap();
    app.wait_for("#7 Ship mobile Bot integration").unwrap();

    // Switch through Library and Computer tabs aligned with Desktop's Bot Inspector.
    app.press("id:bot-detail-tab-library").unwrap();
    app.wait_for("Remember mobile conventions").unwrap();
    app.wait_for("Stay concise and verify tests.").unwrap();
    app.press("id:bot-detail-tab-computer").unwrap();
    app.wait_for("Host environment").unwrap();
    app.wait_for("Release branch triage").unwrap();
    app.wait_for("Fix mobile Bot banner").unwrap();

    // System back dismisses the full-screen Bot Detail page.
    app.back().unwrap();
    app.wait_for_gone("id:bot-detail-page", std::time::Duration::from_secs(3))
        .unwrap();

    // 3. Tapping Needs you opens the global Needs you inbox with smart snooze preset.
    app.press("role:button[Needs you] >> nth=0").unwrap();
    app.wait_for("Approve release push").unwrap();
    app.wait_for("Today 18:00").unwrap();
    app.back().unwrap();
    app.wait_for_gone("Approve release push", std::time::Duration::from_secs(3))
        .unwrap();

    // 4. Opening the sessions drawer reveals the horizontal Bots strip with unread badge above Projects.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Bots").unwrap();
    app.wait_for("Needs you · 1").unwrap();
    app.wait_for("id:mobile-sidebar-bot-bot-nova").unwrap();
    app.wait_for("id:mobile-sidebar-bot-bot-echo").unwrap();
    app.wait_for("id:mobile-sidebar-bot-unread-bot-echo")
        .unwrap();

    // Collapsing the Bots strip hides the tile strip and shows shrunken Bot avatars on the right.
    app.press("id:mobile-sidebar-bots-toggle").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-bot-bot-nova",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("id:mobile-sidebar-bot-mini-bot-nova").unwrap();
    app.wait_for("id:mobile-sidebar-bot-mini-bot-echo").unwrap();

    // Expanding restores the full horizontal Bot tiles strip.
    app.press("id:mobile-sidebar-bots-toggle").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-bot-mini-bot-nova",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("id:mobile-sidebar-bot-bot-nova").unwrap();

    // 5. Long-pressing a Bot tile lifts its context menu with reorder actions.
    app.long_press("id:mobile-sidebar-bot-bot-nova").unwrap();
    app.wait_for("Move right").unwrap();
    app.press("Move right").unwrap();
    app.wait_for_gone("Move right", std::time::Duration::from_secs(3))
        .unwrap();

    // After moving Nova right, Echo is first and Nova can now move left.
    app.long_press("id:mobile-sidebar-bot-bot-nova").unwrap();
    app.wait_for("Move left").unwrap();
    app.press("Bot details").unwrap();
    app.wait_for("id:bot-detail-page").unwrap();
}

#[component]
fn BotTopicsShell() -> impl IntoElement {
    use vibex_mobile_ui::screens::{
        bot_chat::{BotChatBannerView, BotDirectTopicView, BotSidebarRowView},
        session::BotSessionHost,
    };

    let mut host = host_with(None, None);
    let mut bot = BotSessionHost::inert();

    let initial_topics = vec![
        BotDirectTopicView {
            bot_id: "bot-nova".to_owned(),
            session_id: "sess-home".to_owned(),
            title: "Main chat".to_owned(),
            is_home: true,
            is_archived: false,
            is_active: false,
            is_running: false,
            unread_count: 0,
            pending_attention_count: 0,
            preview: None,
            updated_at_ms: 0,
        },
        BotDirectTopicView {
            bot_id: "bot-nova".to_owned(),
            session_id: "sess-side".to_owned(),
            title: "Release triage".to_owned(),
            is_home: false,
            is_archived: false,
            is_active: true,
            is_running: true,
            unread_count: 0,
            pending_attention_count: 0,
            preview: Some("Checking CI status".to_owned()),
            updated_at_ms: 0,
        },
        BotDirectTopicView {
            bot_id: "bot-nova".to_owned(),
            session_id: "sess-archived".to_owned(),
            title: "Old incident".to_owned(),
            is_home: false,
            is_archived: true,
            is_active: false,
            is_running: false,
            unread_count: 0,
            pending_attention_count: 0,
            preview: None,
            updated_at_ms: 0,
        },
    ];

    let sync_topics = {
        let sidebar_bots = bot.sidebar_bots;
        let banner_sig = bot.chat.banner;
        Rc::new(move |topics: Vec<BotDirectTopicView>, active_sid: String| {
            let active_topic = topics
                .iter()
                .find(|t| t.session_id == active_sid)
                .or_else(|| topics.first())
                .cloned();
            let active_title = active_topic
                .as_ref()
                .map(|t| t.title.clone())
                .unwrap_or_else(|| "Main chat".to_owned());
            let active_is_home = active_topic.as_ref().is_none_or(|t| t.is_home);
            let active_is_archived = active_topic.as_ref().is_some_and(|t| t.is_archived);
            let topic_count = topics.iter().filter(|t| !t.is_archived).count().max(1);
            sidebar_bots.set(vec![BotSidebarRowView {
                bot_id: "bot-nova".to_owned(),
                name: "Nova".to_owned(),
                avatar_svg: None,
                accent_hex: None,
                tag: None,
                expression_label: "Working".to_owned(),
                second_line: "Checking CI status".to_owned(),
                second_line_tone: vibex_mobile_ui::screens::bot_chat::BotSecondLineTone::Muted,
                activity_ts_ms: 0,
                active_workers: 0,
                managed_session_count: 0,
                needs_you_count: 0,
                unread_count: 0,
                is_running: true,
                is_paused: false,
                is_quota_limited: false,
                active: true,
                bot_kind: Default::default(),
                topics_supported: true,
                topics: topics.clone(),
            }]);
            banner_sig.set(Some(BotChatBannerView {
                bot_id: "bot-nova".to_owned(),
                bot_name: "Nova".to_owned(),
                bot_description: String::new(),
                is_cloud_assistant: false,
                expression_label: "Working".to_owned(),
                is_paused: false,
                authority_host_label: "mac-mini".to_owned(),
                is_headless_server: false,
                avatar_svg: None,
                active_worker_count: 0,
                managed_session_count: 0,
                managed_controlled_count: 0,
                needs_you_count: 0,
                needs_you_preview_title: None,
                first_look_summary: None,
                quota_resume_caption: None,
                offers: Vec::new(),
                active_session_id: Some(active_sid),
                active_topic_title: active_title,
                active_topic_is_home: active_is_home,
                active_topic_is_archived: active_is_archived,
                topic_count,
                topics_supported: true,
                topics,
            }));
        })
    };

    sync_topics(initial_topics, "sess-side".to_owned());

    let topics_counter = std::rc::Rc::new(std::cell::Cell::new(1usize));
    let banner_sig = bot.chat.banner;
    bot.chat.on_select_topic = {
        let sync = sync_topics.clone();
        Rc::new(move |_, sid| {
            let Some(current) = banner_sig.get_untracked() else {
                return;
            };
            let next: Vec<BotDirectTopicView> = current
                .topics
                .into_iter()
                .map(|mut t| {
                    t.is_active = t.session_id == sid;
                    t
                })
                .collect();
            sync(next, sid.to_owned());
        })
    };
    bot.chat.on_create_topic = {
        let sync = sync_topics.clone();
        let counter = topics_counter.clone();
        Rc::new(move |bot_id, title| {
            let Some(current) = banner_sig.get_untracked() else {
                return;
            };
            let idx = counter.get();
            counter.set(idx + 1);
            let new_sid = format!("sess-new-{idx}");
            let mut next: Vec<BotDirectTopicView> = current
                .topics
                .into_iter()
                .map(|mut t| {
                    t.is_active = false;
                    t
                })
                .collect();
            next.push(BotDirectTopicView {
                bot_id: bot_id.to_owned(),
                session_id: new_sid.clone(),
                title: title.unwrap_or_else(|| format!("Side topic {idx}")),
                is_home: false,
                is_archived: false,
                is_active: true,
                is_running: false,
                unread_count: 0,
                pending_attention_count: 0,
                preview: None,
                updated_at_ms: 0,
            });
            sync(next, new_sid);
        })
    };
    bot.chat.on_rename_topic = {
        let sync = sync_topics.clone();
        Rc::new(move |_, sid, new_title| {
            let Some(current) = banner_sig.get_untracked() else {
                return;
            };
            let active_sid = current
                .active_session_id
                .clone()
                .unwrap_or_else(|| "sess-home".to_owned());
            let next: Vec<BotDirectTopicView> = current
                .topics
                .into_iter()
                .map(|mut t| {
                    if t.session_id == sid {
                        t.title = new_title.to_owned();
                    }
                    t
                })
                .collect();
            sync(next, active_sid);
        })
    };
    bot.chat.on_archive_topic = {
        let sync = sync_topics.clone();
        Rc::new(move |_, sid, archived| {
            let Some(current) = banner_sig.get_untracked() else {
                return;
            };
            let active_sid = if archived && current.active_session_id.as_deref() == Some(sid) {
                "sess-home".to_owned()
            } else {
                current
                    .active_session_id
                    .clone()
                    .unwrap_or_else(|| "sess-home".to_owned())
            };
            let next: Vec<BotDirectTopicView> = current
                .topics
                .into_iter()
                .map(|mut t| {
                    if t.session_id == sid {
                        t.is_archived = archived;
                    }
                    t.is_active = t.session_id == active_sid;
                    t
                })
                .collect();
            sync(next, active_sid);
        })
    };
    bot.chat.on_delete_topic = {
        let sync = sync_topics.clone();
        Rc::new(move |_, sid| {
            let Some(current) = banner_sig.get_untracked() else {
                return;
            };
            let active_sid = if current.active_session_id.as_deref() == Some(sid) {
                "sess-home".to_owned()
            } else {
                current
                    .active_session_id
                    .clone()
                    .unwrap_or_else(|| "sess-home".to_owned())
            };
            let next: Vec<BotDirectTopicView> = current
                .topics
                .into_iter()
                .filter(|t| t.session_id != sid)
                .map(|mut t| {
                    t.is_active = t.session_id == active_sid;
                    t
                })
                .collect();
            sync(next, active_sid);
        })
    };

    on_back_press(session::handle_back);
    host.bot = bot;
    session::session(host)
}

#[test]
fn bot_direct_topics_sidebar_topic_bar_and_sheet_flow() {
    let mut config = EngineConfig::new(Root::of::<BotTopicsShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1200.0));
    let mut app = Headless::start(config).unwrap();

    // 1. In-chat topic bar is omitted to preserve reading area; Topics sheet opens
    //    from the top-left header Topics button.
    app.wait_for("id:mobile-bot-chat-topics-button").unwrap();
    assert!(!app.screen().shows("id:mobile-bot-chat-topic-bar"));
    app.press("id:mobile-bot-chat-topics-button").unwrap();
    app.wait_for("id:mobile-bot-topics-sheet").unwrap();
    app.wait_for("id:mobile-bot-topic-sheet-row-sess-home")
        .unwrap();
    app.wait_for("id:mobile-bot-topic-sheet-row-sess-side")
        .unwrap();

    // 2. Rename the side topic from inside the Topics sheet.
    app.press("id:mobile-bot-topic-rename-sess-side").unwrap();
    app.wait_for("Rename topic").unwrap();
    app.type_text("text:Release triage", " v2").unwrap();
    app.press("role:button[Save]").unwrap();
    app.wait_for_gone("Rename topic", std::time::Duration::from_secs(3))
        .unwrap();

    // 3. Archive the active side topic from the Topics sheet -> falls back to Main chat,
    //    then expand Archived and confirm permanent deletion via the native alert dialog.
    app.answer_dialogs_myself();
    app.press("id:mobile-bot-chat-topics-button").unwrap();
    app.wait_for("id:mobile-bot-topics-sheet").unwrap();
    app.wait_for("Release triage v2").unwrap();
    app.press("id:mobile-bot-topic-archive-sess-side").unwrap();
    app.wait_for("Main chat").unwrap();
    app.press("id:mobile-bot-topics-archived-toggle").unwrap();
    app.wait_for("id:mobile-bot-topic-delete-sess-side")
        .unwrap();
    app.press("id:mobile-bot-topic-delete-sess-side").unwrap();
    let delete_dialog = app
        .pending_dialog()
        .expect("deleting an archived topic asks first")
        .clone();
    assert_eq!(delete_dialog.title.as_deref(), Some("Delete this topic?"));
    assert!(
        delete_dialog
            .buttons
            .iter()
            .any(|button| button.style == nsh_core::DialogButtonStyle::Destructive),
        "delete alert must expose a destructive action"
    );
    app.answer_dialog(nsh_testing::DialogAnswer::Press("Delete".into()))
        .unwrap();
    app.wait_for_gone(
        "id:mobile-bot-topic-sheet-row-sess-side",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.back().unwrap();
    app.wait_for_gone(
        "id:mobile-bot-topics-sheet",
        std::time::Duration::from_secs(3),
    )
    .unwrap();

    // 4. Creating side topics from the Topics sheet keeps the top transcript area free
    //    of any redundant in-chat topic bar.
    for _ in 0..2 {
        app.press("id:mobile-bot-chat-topics-button").unwrap();
        app.wait_for("id:mobile-bot-topics-sheet").unwrap();
        app.press("id:mobile-bot-topics-sheet-new").unwrap();
        app.wait_for_gone(
            "id:mobile-bot-topics-sheet",
            std::time::Duration::from_secs(3),
        )
        .unwrap();
        assert!(!app.screen().shows("id:mobile-bot-chat-topic-bar"));
    }

    // 5. Split mode keeps only the compact horizontal Bot strip above Projects
    //    (no Bot topic sub-list squeezing Projects); collapsing Projects morphs
    //    into Full Bot Mode where all unarchived direct topics switch on tap.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:mobile-sidebar-bot-bot-nova").unwrap();
    assert!(
        !app.screen().shows("id:mobile-sidebar-bot-topics"),
        "split mode must not render per-Bot topic sub-lists under the horizontal Bot strip"
    );
    app.press("id:mobile-sidebar-projects-toggle").unwrap();
    app.wait_for("id:mobile-sidebar-bots-full").unwrap();
    // Every Bot starts collapsed by default in Full Bot Mode; tapping its fold
    // chevron expands its direct topics.
    assert!(
        !app.screen().shows("id:mobile-sidebar-bot-topic-sess-home"),
        "Bots in Full Bot Mode must start collapsed by default"
    );
    app.press("id:mobile-sidebar-bot-topics-toggle-bot-nova")
        .unwrap();
    app.wait_for("id:mobile-sidebar-bot-topic-sess-home")
        .unwrap();
    app.wait_for("id:mobile-sidebar-bot-topic-sess-new-1")
        .unwrap();
    app.wait_for("id:mobile-sidebar-bot-topic-sess-new-2")
        .unwrap();
    app.press("id:mobile-sidebar-bot-topic-sess-home").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-bot-topic-sess-home",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
}

#[component]
fn EmptyBotShell() -> impl IntoElement {
    use vibex_mobile_ui::screens::{bot_chat::BotChatBannerView, session::BotSessionHost};

    let mut host = host_with(None, None);
    host.timeline.set(Vec::new());
    let mut bot = BotSessionHost::inert();
    bot.chat.banner.set(Some(BotChatBannerView {
        bot_id: "bot-nova".to_owned(),
        bot_name: "Nova".to_owned(),
        bot_description: "Persistent engineering Bot".to_owned(),
        is_cloud_assistant: false,
        expression_label: "Idle".to_owned(),
        is_paused: false,
        authority_host_label: "mac-mini".to_owned(),
        is_headless_server: false,
        avatar_svg: None,
        active_worker_count: 0,
        managed_session_count: 0,
        managed_controlled_count: 0,
        needs_you_count: 0,
        needs_you_preview_title: None,
        first_look_summary: None,
        quota_resume_caption: None,
        offers: Vec::new(),
        active_session_id: Some("sess-nova-home".to_owned()),
        active_topic_title: "Main chat".to_owned(),
        active_topic_is_home: true,
        active_topic_is_archived: false,
        topic_count: 1,
        topics_supported: false,
        topics: Vec::new(),
    }));
    let activity_open = bot.activity.open;
    let activity_bot_id = bot.activity.bot_id;
    let activity_name = bot.activity.bot_name;
    bot.chat.on_open_activity = Rc::new(move |bot_id| {
        activity_bot_id.set(SharedString::from(bot_id.to_owned()));
        activity_name.set(SharedString::from("Nova"));
        activity_open.set(true);
    });
    on_back_press(session::handle_back);
    host.bot = bot;
    session::session(host)
}

#[test]
fn bot_empty_state_avatar_opens_detail_and_docks_to_header_on_first_message() {
    let mut config = EngineConfig::new(Root::of::<EmptyBotShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(900.0));
    let mut app = Headless::start(config).unwrap();

    // 1. On an empty Bot session, the centered hero avatar + greeting render with
    //    NO duplicate top floating Bot name pill.
    app.wait_for("id:mobile-bot-chat-header-avatar").unwrap();
    app.wait_for("id:mobile-bot-chat-empty-hero").unwrap();
    app.wait_for("Say hi to start a conversation.").unwrap();
    assert!(
        !app.screen()
            .matches("id:mobile-bot-chat-header-pill")
            .unwrap(),
        "empty Bot chat must hide the top floating Bot avatar pill"
    );

    // 2. Tapping the centered Bot avatar opens the Bot Detail page.
    app.press("id:mobile-bot-chat-header-avatar").unwrap();
    app.wait_for("id:bot-detail-page").unwrap();
    app.back().unwrap();
    app.wait_for_gone("id:bot-detail-page", std::time::Duration::from_secs(3))
        .unwrap();

    // 3. Sending the first message smoothly docks the avatar into the top floating
    //    header pill and removes the empty-state greeting.
    app.type_text("text:Message Nova…", "Hello Nova").unwrap();
    app.press("role:button[Send]").unwrap();
    app.wait_for("Hello Nova").unwrap();
    app.wait_for("id:mobile-bot-chat-header-pill").unwrap();
    app.wait_for_gone(
        "id:mobile-bot-chat-empty-hero",
        std::time::Duration::from_secs(3),
    )
    .unwrap();

    // 4. Tapping the docked top header avatar still opens the Bot Detail page.
    app.press("id:mobile-bot-chat-header-avatar").unwrap();
    app.wait_for("id:bot-detail-page").unwrap();
}

#[component]
fn PredictedInputShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.predicted_input.set(Some(
        vibex_mobile_ui::screens::session::PredictedInputView {
            item_id: SharedString::from("item_pred_1"),
            text: SharedString::from("Run cargo test -p vibex-mobile-ui"),
        },
    ));
    on_back_press(session::handle_back);
    session::session(host)
}

#[test]
fn predicted_input_bar_accepts_into_draft_and_dismisses() {
    let mut app = Headless::start(EngineConfig::new(Root::of::<PredictedInputShell>())).unwrap();
    app.wait_for("Run cargo test -p vibex-mobile-ui").unwrap();

    // Tapping the suggestion fills the draft and hides the bar.
    app.press("id:composer-predicted-input-accept").unwrap();
    app.wait_for_gone(
        "id:composer-predicted-input",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
}

#[component]
fn PredictedInputDismissShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.predicted_input.set(Some(
        vibex_mobile_ui::screens::session::PredictedInputView {
            item_id: SharedString::from("item_pred_2"),
            text: SharedString::from("Open the git diff view"),
        },
    ));
    on_back_press(session::handle_back);
    session::session(host)
}

#[test]
fn predicted_input_bar_dismiss_hides_suggestion() {
    let mut app =
        Headless::start(EngineConfig::new(Root::of::<PredictedInputDismissShell>())).unwrap();
    app.wait_for("Open the git diff view").unwrap();

    app.press("id:composer-predicted-input-dismiss").unwrap();
    app.wait_for_gone(
        "id:composer-predicted-input",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
}

#[component]
fn NewSessionFilingShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.new_workspaces.set(vec![
        WorkspaceChoice {
            id: "w1".to_owned(),
            project_id: "p1".to_owned(),
            name: "Vibex".to_owned(),
            detail: "/code/vibex".to_owned(),
        },
        WorkspaceChoice {
            id: "w2".to_owned(),
            project_id: "p2".to_owned(),
            name: "EmptyProj".to_owned(),
            detail: "/code/empty".to_owned(),
        },
    ]);
    host.new_workspace.set(Some("w1".to_owned()));
    host.new_filing_choices.set(vec![
        NewSessionFilingChoice {
            target: NewSessionFilingTarget::Folder("folder-work".to_owned()),
            label: "Work".to_owned(),
            depth: 0,
            project_id: "p1".to_owned(),
            workspace_id: None,
        },
        NewSessionFilingChoice {
            target: NewSessionFilingTarget::Folder("folder-nested".to_owned()),
            label: "Mobile".to_owned(),
            depth: 1,
            project_id: "p1".to_owned(),
            workspace_id: Some("w1".to_owned()),
        },
        NewSessionFilingChoice {
            target: NewSessionFilingTarget::Group("group-pair".to_owned()),
            label: "Pair review".to_owned(),
            depth: 0,
            project_id: "p1".to_owned(),
            workspace_id: Some("w1".to_owned()),
        },
    ]);
    host.new_session_open.set(true);
    on_back_press(session::handle_back);
    session::session(host)
}

#[test]
fn new_session_home_offers_root_folder_and_group_filing_dropdown() {
    let mut app = Headless::start(EngineConfig::new(Root::of::<NewSessionFilingShell>())).unwrap();
    app.wait_for("id:new-session-filing-trigger").unwrap();
    assert!(app.screen().shows("Project root"));

    // Open filing sheet and pick a folder.
    app.press("id:new-session-filing-trigger").unwrap();
    app.wait_for("Folder or group").unwrap();
    assert!(app.screen().shows("Work"));
    assert!(app.screen().shows("Mobile"));
    assert!(app.screen().shows("Pair review"));
    app.press("Work").unwrap();
    app.wait_for_gone("Folder or group", std::time::Duration::from_secs(3))
        .unwrap();
    assert!(app.screen().shows("Work"));

    // Switch to a session group.
    app.press("id:new-session-filing-trigger").unwrap();
    app.wait_for("Folder or group").unwrap();
    app.press("Pair review").unwrap();
    app.wait_for_gone("Folder or group", std::time::Duration::from_secs(3))
        .unwrap();
    assert!(app.screen().shows("Pair review"));

    // Reset back to project root.
    app.press("id:new-session-filing-trigger").unwrap();
    app.wait_for("Folder or group").unwrap();
    app.press("Project root").unwrap();
    app.wait_for_gone("Folder or group", std::time::Duration::from_secs(3))
        .unwrap();
    assert!(app.screen().shows("Project root"));

    // Switching to a workspace without folders or groups hides the filing trigger.
    app.press("role:button[Choose workspace]").unwrap();
    app.wait_for("EmptyProj").unwrap();
    app.press("EmptyProj").unwrap();
    app.wait_for_gone(
        "id:new-session-filing-trigger",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
}

const LONG_PREDICTED_PROMPT: &str = "Inspect the mobile predicted input bar on narrow viewports, verify long suggestions expand cleanly, and fill the draft on confirm";

#[component]
fn LongPredictedInputShell() -> impl IntoElement {
    let host = host_with(None, None);
    host.predicted_input.set(Some(
        vibex_mobile_ui::screens::session::PredictedInputView {
            item_id: SharedString::from("item_pred_long"),
            text: SharedString::from(LONG_PREDICTED_PROMPT),
        },
    ));
    on_back_press(session::handle_back);
    session::session(host)
}

#[test]
fn long_predicted_input_expands_and_accepts_via_checkmark_button() {
    let mut app =
        Headless::start(EngineConfig::new(Root::of::<LongPredictedInputShell>())).unwrap();
    app.wait_for("id:composer-predicted-input-toggle").unwrap();
    // Collapsed long suggestion opens for review instead of immediately accepting.
    assert!(
        !app.screen()
            .matches("id:composer-predicted-input-accept")
            .unwrap()
    );

    // Tap to expand and verify the checkmark accept button appears.
    app.press("id:composer-predicted-input-toggle").unwrap();
    app.wait_for("id:composer-predicted-input-accept").unwrap();
    assert!(app.screen().shows(LONG_PREDICTED_PROMPT));

    // Tapping the expanded suggestion body collapses it without moving to the corner toggle.
    app.press("id:composer-predicted-input-expanded-body")
        .unwrap();
    app.wait_for_gone(
        "id:composer-predicted-input-accept",
        std::time::Duration::from_secs(3),
    )
    .unwrap();

    // Expand again and verify the expanded bottom bar also collapses it.
    app.press("id:composer-predicted-input-toggle").unwrap();
    app.wait_for("id:composer-predicted-input-accept").unwrap();
    app.press("id:composer-predicted-input-toggle").unwrap();
    app.wait_for_gone(
        "id:composer-predicted-input-accept",
        std::time::Duration::from_secs(3),
    )
    .unwrap();

    // Expand and tap the checkmark button to fill the composer input box.
    app.press("id:composer-predicted-input-toggle").unwrap();
    app.wait_for("id:composer-predicted-input-accept").unwrap();
    app.press("id:composer-predicted-input-accept").unwrap();
    app.wait_for_gone(
        "id:composer-predicted-input",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    assert_eq!(
        app.screen()
            .input_text(&format!("text:{LONG_PREDICTED_PROMPT}"))
            .unwrap(),
        Some(LONG_PREDICTED_PROMPT)
    );
}

#[component]
fn QueuedEditScheduleShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let queued = signal(vec![QueuedMessageView {
        id: 1,
        text: "Hold this".to_owned(),
        attachment_count: 0,
        scheduled_at_ms: None,
        pending: false,
    }]);
    let sent = signal(Vec::<String>::new());
    host.queued = queued;
    host.on_send = Rc::new(move |text| {
        sent.update(|items| items.push(text.to_owned()));
    });
    host.on_edit_queued = Rc::new(move |id, text| {
        queued.update(|items| {
            if let Some(item) = items.iter_mut().find(|item| item.id == id) {
                item.text = text;
            }
        });
    });
    host.on_schedule_queued = Rc::new(move |id, delay_seconds| {
        queued.update(|items| {
            if let Some(item) = items.iter_mut().find(|item| item.id == id) {
                item.scheduled_at_ms = delay_seconds.map(|seconds| {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|elapsed| elapsed.as_millis() as i64)
                        .unwrap_or_default();
                    now + (seconds as i64) * 1_000
                });
            }
        });
    });
    on_back_press(session::handle_back);
    session::session(host)
}

#[test]
fn queued_message_supports_editing_and_scheduling() {
    let mut app =
        Headless::start(EngineConfig::new(Root::of::<QueuedEditScheduleShell>())).unwrap();
    app.wait_for("Hold this").unwrap();

    // When the composer is empty, editing lifts the queued message into the composer
    // and sending writes the updated text back into the queue in place.
    app.press("id:queued-edit-1").unwrap();
    app.wait_for("Editing queued message").unwrap();
    assert!(!app.screen().shows("Edit queued message"));
    assert_eq!(
        app.screen().input_text("text:Hold this").unwrap(),
        Some("Hold this")
    );
    app.type_text("text:Hold this", " updated").unwrap();
    app.press("Save queued message").unwrap();
    app.wait_for_gone("Editing queued message", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("Hold this updated").unwrap();

    // When the composer already holds a draft, editing opens the dedicated sheet
    // so the unsent draft is preserved untouched.
    app.type_text(COMPOSER, "Keep my draft").unwrap();
    app.press("id:queued-edit-1").unwrap();
    app.wait_for("Edit queued message").unwrap();
    app.type_text("id:queued-edit-input", " twice").unwrap();
    app.press("id:queued-edit-save").unwrap();
    app.wait_for_gone("Edit queued message", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("Hold this updated twice").unwrap();
    assert_eq!(
        app.screen().input_text("text:Keep my draft").unwrap(),
        Some("Keep my draft")
    );

    // Schedule queued message using a quick preset.
    app.press("id:queued-schedule-1").unwrap();
    app.wait_for("Schedule queued message").unwrap();
    app.press("In 15 minutes").unwrap();
    app.wait_for_gone("Schedule queued message", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("id:queued-schedule-badge-1").unwrap();

    // Reschedule using custom minutes via tapping the countdown badge.
    app.press("id:queued-schedule-badge-1").unwrap();
    app.wait_for("Schedule queued message").unwrap();
    app.type_text("id:queued-schedule-custom-input", "10")
        .unwrap();
    app.press("id:queued-schedule-custom-submit").unwrap();
    app.wait_for_gone("Schedule queued message", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("id:queued-schedule-badge-1").unwrap();

    // Cancel schedule while keeping the queued message in the queue.
    app.press("id:queued-schedule-1").unwrap();
    app.wait_for("id:queued-schedule-clear").unwrap();
    app.press("id:queued-schedule-clear").unwrap();
    app.wait_for_gone(
        "id:queued-schedule-badge-1",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    assert!(app.screen().shows("Hold this updated twice"));
}

#[component]
fn PaletteLoadingShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let commands = host.commands;
    let commands_status = host.commands_status;
    let mentions = host.mentions;
    let mentions_status = host.mentions_status;
    let command_attempts = Rc::new(std::cell::Cell::new(0u32));
    host.on_command_query = {
        let attempts = Rc::clone(&command_attempts);
        Rc::new(move |_query: &str| {
            let attempt = attempts.get() + 1;
            attempts.set(attempt);
            if attempt == 1 {
                commands.set(Vec::new());
                commands_status.set(PaletteStatus::Error("Network timed out".into()));
            } else {
                commands.set(vec![CommandEntry {
                    id: "slash:review".to_owned(),
                    label: "/review".to_owned(),
                    description: "Review changes".to_owned(),
                    insertion: "/review ".to_owned(),
                }]);
                commands_status.set(PaletteStatus::Ready);
            }
        })
    };
    host.on_mention_query = Rc::new(move |_query: &str| {
        mentions.set(vec![CommandEntry {
            id: "reference:file:src/main.rs".to_owned(),
            label: "@main.rs".to_owned(),
            description: "src/main.rs".to_owned(),
            insertion: "@src/main.rs ".to_owned(),
        }]);
        mentions_status.set(PaletteStatus::Ready);
    });
    on_back_press(session::handle_back);
    session::session(host)
}

#[test]
fn composer_palette_shows_loading_error_retry_and_cjk_triggers() {
    let mut app = Headless::start(EngineConfig::new(Root::of::<PaletteLoadingShell>())).unwrap();
    app.wait_for("Good morning").unwrap();

    // 1. First `/` query fails -> error row + Retry button appear; tapping
    //    Retry re-queries and recovers cleanly.
    app.type_text(COMPOSER, "/").unwrap();
    app.wait_for("Couldn't load commands").unwrap();
    app.wait_for("Network timed out").unwrap();
    app.press("role:button[Retry]").unwrap();
    app.wait_for("Review changes").unwrap();
    app.press("Review changes").unwrap();
    app.wait_for("text:/review ").unwrap();

    // 2. Typing Chinese without a space before `@` still triggers the `@`
    //    palette and inserts the selected file reference cleanly.
    app.type_text("text:/review ", "帮我看看@").unwrap();
    app.wait_for("src/main.rs").unwrap();
    app.press("src/main.rs").unwrap();
    app.wait_for("/review 帮我看看@src/main.rs ").unwrap();

    // 3. Typing `/` after existing text also opens the command palette and
    //    replaces only the `/…` token while keeping the earlier text.
    app.type_text(r"text:/帮我看看@src\/main\.rs /", "再检查/")
        .unwrap();
    app.wait_for("Review changes").unwrap();
    app.press("Review changes").unwrap();
    app.wait_for("/review 帮我看看@src/main.rs 再检查/review ")
        .unwrap();

    // 4. New Session composer also renders the palette cleanly after existing text.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for(NEW_SESSION).unwrap();
    app.press(NEW_SESSION).unwrap();
    app.wait_for("Start something new").unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.type_text(COMPOSER, "先看这个/").unwrap();
    app.wait_for("Review changes").unwrap();
    app.press("Review changes").unwrap();
    app.wait_for("text:先看这个/review ").unwrap();
}

#[component]
fn PaletteSpinnerShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let commands_status = host.commands_status;
    let mentions_status = host.mentions_status;
    host.on_command_query = Rc::new(move |_query: &str| {
        commands_status.set(PaletteStatus::Loading);
    });
    host.on_mention_query = Rc::new(move |_query: &str| {
        mentions_status.set(PaletteStatus::Loading);
    });
    on_back_press(session::handle_back);
    session::session(host)
}

#[test]
fn composer_palette_renders_loading_state_in_normal_and_new_session() {
    let mut app = Headless::start(EngineConfig::new(Root::of::<PaletteSpinnerShell>())).unwrap();
    app.wait_for("Good morning").unwrap();

    // Normal session loading states for `/` and `@`.
    app.type_text(COMPOSER, "/").unwrap();
    app.wait_for("Loading commands…").unwrap();
    app.type_text("text:/", " @").unwrap();
    app.wait_for("Searching files & refs…").unwrap();

    // New session loading states for `/` and `@`.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for(NEW_SESSION).unwrap();
    app.press(NEW_SESSION).unwrap();
    app.wait_for("Start something new").unwrap();
    app.wait_for_gone(
        "role:button[Back to session]",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.type_text(COMPOSER, "帮我看看/").unwrap();
    app.wait_for("Loading commands…").unwrap();
}

fn start_for_selection() -> Headless {
    let mut config = EngineConfig::new(Root::of::<Shell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    // `nsh_testing::Headless` drives pointer-drag area selection (`selection_down` /
    // `selection_drag`) when `environment.desktop()` is true; `Os::Web` + `Idiom::Desktop`
    // enables it without requiring a desktop `<Window>` root.
    config.environment.os = nsh_core::platform::Os::Web;
    config.environment.idiom = nsh_core::platform::Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Good morning").unwrap();
    app
}

#[test]
fn selecting_message_text_pauses_pager_horizontal_swipe_until_cleared() {
    let mut app = start_for_selection();
    app.wait_for("Morning. The build is green.").unwrap();

    // Both plain user messages and Markdown agent messages sit inside genuine
    // selectable views so cross-character selection and `on_text_selection_change`
    // work uniformly on iOS and Android.
    assert!(
        app.screen()
            .in_selectable_view("id:transcript >> text:Good morning")
            .unwrap()
    );
    assert!(
        app.screen()
            .in_selectable_view("Morning. The build is green.")
            .unwrap()
    );

    let travel = |distance| nsh_core::geometry::Point::new(px(distance), px(0.0));

    // Drag horizontally across characters inside the agent message to select a
    // partial substring: pager panning must pause while the selection is active
    // so horizontal handle drags adjust characters instead of swiping pages.
    app.drag(
        "Morning. The build is green.",
        travel(40.0),
        DragOptions::default(),
    )
    .unwrap();
    app.drag(
        "role:button[Sessions]",
        travel(130.0),
        DragOptions::default(),
    )
    .unwrap();
    assert!(
        !app.screen()
            .matches("role:button[Back to session]")
            .unwrap(),
        "pager must not swipe open Sessions while text is selected on Home"
    );

    // Re-select and verify swiping left toward Workbench is also paused.
    app.drag(
        "Morning. The build is green.",
        travel(40.0),
        DragOptions::default(),
    )
    .unwrap();
    app.drag(
        "role:button[Files, Git, and terminal]",
        travel(-130.0),
        DragOptions::default(),
    )
    .unwrap();
    assert!(
        !app.screen().matches("role:button[Changes]").unwrap(),
        "pager must not swipe open Workbench while text is selected on Home"
    );

    // Selecting inside a plain user message also pauses pager horizontal swipes,
    // and clearing the selection immediately restores horizontal page swipes.
    app.drag(
        "id:transcript >> text:Good morning",
        travel(30.0),
        DragOptions::default(),
    )
    .unwrap();
    app.drag(
        "role:button[Sessions]",
        travel(130.0),
        DragOptions::default(),
    )
    .unwrap();
    assert!(
        !app.screen()
            .matches("role:button[Back to session]")
            .unwrap(),
        "pager must pause horizontal swipe while a plain user message is selected"
    );

    // Since nsh 0.11 (#7486), pressing a button preserves active text selection
    // so toolbar actions can act on it; tapping blank space in the transcript
    // clears the selection and immediately restores horizontal pager panning.
    app.drag("id:transcript", travel(0.0), DragOptions::default())
        .unwrap();
    app.drag(
        "role:button[Sessions]",
        travel(130.0),
        DragOptions::default(),
    )
    .unwrap();
    app.wait_for("role:button[Back to session]").unwrap();
}

#[test]
fn selecting_commit_message_and_collapsing_releases_pager_pan() {
    let mut app = start_for_selection();
    app.wait_for("role:button[Files, Git, and terminal]")
        .unwrap();
    app.press("role:button[Files, Git, and terminal]").unwrap();
    app.wait_for("role:button[Changes]").unwrap();
    app.press("role:button[Changes]").unwrap();
    app.wait_for("role:button[Commits]").unwrap();
    app.press("role:button[Commits]").unwrap();
    app.wait_for("Initial commit").unwrap();
    app.press("Initial commit").unwrap();

    app.wait_for("id:commit-message-toggle").unwrap();
    app.press("id:commit-message-toggle").unwrap();
    app.wait_for("id:commit-message-body").unwrap();
    assert!(
        app.screen()
            .in_selectable_view("id:commit-message-body")
            .unwrap()
    );

    let travel = |distance| nsh_core::geometry::Point::new(px(distance), px(0.0));

    // Selecting characters in the commit message body pauses pager panning on
    // the Workbench page.
    app.drag(
        "id:commit-message-body",
        travel(40.0),
        DragOptions::default(),
    )
    .unwrap();
    app.drag(
        "role:button[Changes]",
        travel(130.0),
        DragOptions::default(),
    )
    .unwrap();
    assert!(
        app.screen().matches("id:commit-message-body").unwrap(),
        "Workbench must stay open while commit message text is selected"
    );

    // Re-select, then collapse the commit message so the selectable view unmounts
    // while selected: reactive cleanup must release the pager pan lock so swiping
    // back works on the very first drag.
    app.drag(
        "id:commit-message-body",
        travel(40.0),
        DragOptions::default(),
    )
    .unwrap();
    app.press("id:commit-message-toggle").unwrap();
    app.wait_for_gone("id:commit-message-body", std::time::Duration::from_secs(3))
        .unwrap();
    app.drag(
        "role:button[Changes]",
        travel(130.0),
        DragOptions::default(),
    )
    .unwrap();
    app.wait_for_gone("role:button[Changes]", std::time::Duration::from_secs(3))
        .unwrap();
}

#[test]
fn terminal_text_lives_inside_a_selectable_view() {
    let mut config = EngineConfig::new(Root::of::<TerminalShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(640.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("hello from the pty").unwrap();
    assert!(
        app.screen()
            .in_selectable_view("hello from the pty")
            .unwrap(),
        "terminal output must sit inside a selectable View container"
    );
}

#[component]
fn SmartCardShell() -> impl IntoElement {
    use std::collections::BTreeMap;
    use vibex_mobile_ui::ui::smart_card::{
        SmartCardAction, SmartCardModel, SmartCardNode, SmartCardOpenFile, SmartCardStatus,
        SmartCardTableColumn, SmartCardTone, smart_card_sheet, timeline_smart_card,
    };

    let active_sheet = signal(None::<SmartCardModel>);
    let resolving = signal(false);
    let card = SmartCardModel {
        surface_id: "surf_report_1".to_owned(),
        revision: 1,
        title: "DB/CI Fixes Pushed + Workspace Test Report".to_owned(),
        status: SmartCardStatus::Active,
        blocking: false,
        is_html: false,
        is_mcp_app: false,
        pinned: false,
        origin_label: "Agent UI".to_owned(),
        summary: "2 commits pushed, 39 / 42 crates green".to_owned(),
        fallback_markdown: String::new(),
        root: Some(SmartCardNode::Stack {
            horizontal: false,
            children: vec![
                SmartCardNode::Grid {
                    columns: 4,
                    children: vec![
                        SmartCardNode::Metric {
                            label: "Pushed commits".to_owned(),
                            value: "2 commits".to_owned(),
                            delta: None,
                            tone: SmartCardTone::Neutral,
                        },
                        SmartCardNode::Metric {
                            label: "Clippy & License".to_owned(),
                            value: "All passed".to_owned(),
                            delta: None,
                            tone: SmartCardTone::Success,
                        },
                        SmartCardNode::Metric {
                            label: "Passing crates".to_owned(),
                            value: "39 / 42".to_owned(),
                            delta: None,
                            tone: SmartCardTone::Success,
                        },
                        SmartCardNode::Metric {
                            label: "Remaining failures".to_owned(),
                            value: "15 cases (3 crates)".to_owned(),
                            delta: None,
                            tone: SmartCardTone::Danger,
                        },
                    ],
                },
                SmartCardNode::Section {
                    title: "Pushed to origin/main".to_owned(),
                    subtitle: None,
                    children: vec![SmartCardNode::Table {
                        columns: vec![
                            SmartCardTableColumn {
                                key: "commit".to_owned(),
                                label: "Commit".to_owned(),
                            },
                            SmartCardTableColumn {
                                key: "summary".to_owned(),
                                label: "Fix summary".to_owned(),
                            },
                        ],
                        rows: vec![vec![
                            "026df6d1".to_owned(),
                            "Add missing wake_mode and collaboration_kind columns to DELEGATION_TASK_COLUMNS and fix operator migration test UNIQUE constraint across crates".to_owned(),
                        ]],
                    }],
                },
                SmartCardNode::Callout {
                    title: Some("Next step".to_owned()),
                    text: "All clippy, license, and db blockers are resolved.".to_owned(),
                    tone: SmartCardTone::Warning,
                },
            ],
        }),
        submitted_values: BTreeMap::new(),
        has_wide_table: false,
        input_field_count: 0,
        preferred_height_px: None,
        inline_html: None,
    };

    let on_action: SmartCardAction = Rc::new(|_| {});
    let on_open_file: SmartCardOpenFile = Rc::new(|_| {});
    let on_open_sheet: Rc<dyn Fn(SmartCardModel)> =
        Rc::new(move |model| active_sheet.set(Some(model)));

    view()
        .w_full()
        .h_full()
        .bg(theme::page_adaptive)
        .child(
            scroll()
                .w_full()
                .h_full()
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .pb(px(24.0))
                        .child(timeline_smart_card(
                            card,
                            resolving,
                            on_action.clone(),
                            on_open_file.clone(),
                            on_open_sheet,
                        )),
                ),
        )
        .child(smart_card_sheet(
            active_sheet,
            resolving,
            on_action,
            on_open_file,
        ))
}

#[test]
fn smart_card_adapts_metric_grid_prevents_table_overflow_and_opens_popup_viewer() {
    let mut config = EngineConfig::new(
        Root::of::<SmartCardShell>().tokens(
            nsh_base::Theme::from_json(include_str!("../../theme.json"))
                .expect("theme.json is generated by gen-theme")
                .into_tokens(),
        ),
    );
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("All passed").unwrap();

    // 1. Success tone values must render with visible opaque color in both light and dark modes.
    for (what, color_scheme) in [
        ("light", nsh_core::platform::ColorScheme::Light),
        ("dark", nsh_core::platform::ColorScheme::Dark),
    ] {
        app.set_environment(what, |env| env.color_scheme = color_scheme)
            .unwrap();
        let success_node = app
            .screen()
            .layout_nodes()
            .into_iter()
            .find(|node| {
                node.text
                    .as_ref()
                    .is_some_and(|text| text.text.text == "All passed")
            })
            .expect("Success metric text must exist in layout tree");
        let packed_rgba = success_node
            .text
            .as_ref()
            .and_then(|payload| payload.text.spans.first())
            .map(|span| span.style.color.0)
            .expect("text span color");
        let alpha = packed_rgba & 0xff;
        assert!(
            alpha >= 0xf0,
            "Success tone text must be opaque in {what} mode, got rgba={packed_rgba:#010x}"
        );
    }

    // 2. Four metrics adapt into a 2x2 grid on narrow phone widths.
    let find_text_bounds = |app: &Headless, needle: &str| {
        app.screen()
            .layout_nodes()
            .into_iter()
            .find(|node| {
                node.text
                    .as_ref()
                    .is_some_and(|text| text.text.text.contains(needle))
            })
            .map(|node| node.bounds)
            .unwrap_or_else(|| panic!("expected text containing `{needle}`"))
    };

    let m0 = find_text_bounds(&app, "2 commits");
    let m1 = find_text_bounds(&app, "All passed");
    let m2 = find_text_bounds(&app, "39 / 42");
    let m3 = find_text_bounds(&app, "15 cases (3 crates)");
    assert!(
        (m0.origin.y.0 - m1.origin.y.0).abs() < 6.0 && m0.origin.x.0 < m1.origin.x.0,
        "first two metrics should share row 1 side-by-side: m0={m0:?}, m1={m1:?}"
    );
    assert!(
        m2.origin.y.0 > m0.origin.y.0 + 20.0 && m2.origin.x.0 < m3.origin.x.0,
        "next two metrics should share row 2 side-by-side: m2={m2:?}, m3={m3:?}"
    );

    // 3. Long table description wraps cleanly within the 390px viewport with zero right overflow.
    let long_cell = find_text_bounds(&app, "DELEGATION_TASK_COLUMNS");
    assert!(
        long_cell.origin.x.0 >= 0.0 && long_cell.origin.x.0 + long_cell.size.width.0 <= 390.0,
        "table cell must never overflow the 390px phone width, got {long_cell:?}"
    );

    // 4. Popup viewer opens via the Popup button, stays open on Pin toggle, and closes cleanly.
    app.press("role:button[Popup]").unwrap();
    app.wait_for("id:smart-card-sheet >> role:button[Close]")
        .unwrap();

    // Toggling Pin inside the popup updates state to Pinned without closing the modal.
    app.press("id:smart-card-sheet >> role:button[Pin]")
        .unwrap();
    app.wait_for("id:smart-card-sheet >> role:button[Pinned]")
        .unwrap();
    assert!(
        app.screen()
            .matches("id:smart-card-sheet >> role:button[Close]")
            .unwrap(),
        "popup viewer must remain open after toggling Pin"
    );

    app.press("id:smart-card-sheet >> role:button[Close]")
        .unwrap();
    app.wait_for_gone("id:smart-card-sheet", std::time::Duration::from_secs(3))
        .unwrap();

    // Tapping the card title also opens the popup viewer.
    app.press("DB/CI Fixes Pushed + Workspace Test Report")
        .unwrap();
    app.wait_for("id:smart-card-sheet >> role:button[Close]")
        .unwrap();
}

#[test]
fn sidebar_header_opens_config_center_and_usage_statistics() {
    let mut config = EngineConfig::new(
        Root::of::<Shell>().tokens(
            nsh_base::Theme::from_json(include_str!("../../theme.json"))
                .expect("theme.json is generated by gen-theme")
                .into_tokens(),
        ),
    );
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("role:button[Sessions]").unwrap();

    // Open the left sessions screen.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:sessions-header-management").unwrap();
    app.wait_for("id:sessions-header-usage").unwrap();
    app.wait_for("id:sidebar-more-options").unwrap();

    // Verify top header buttons stay within 390px and Config Center sits left of Usage,
    // while Sidebar options (`...`) sits lower on the Projects header row.
    let mgmt_bounds = app
        .screen()
        .layout("id:sessions-header-management")
        .unwrap()
        .unwrap()
        .bounds;
    let usage_bounds = app
        .screen()
        .layout("id:sessions-header-usage")
        .unwrap()
        .unwrap()
        .bounds;
    let more_bounds = app
        .screen()
        .layout("id:sidebar-more-options")
        .unwrap()
        .unwrap()
        .bounds;
    assert!(
        mgmt_bounds.origin.x.0 >= 0.0
            && mgmt_bounds.origin.x.0 + mgmt_bounds.size.width.0 <= usage_bounds.origin.x.0
            && usage_bounds.origin.x.0 + usage_bounds.size.width.0 <= 390.0,
        "header entry buttons should sit side-by-side within 390px: mgmt={mgmt_bounds:?}, usage={usage_bounds:?}"
    );
    assert!(
        more_bounds.origin.y.0 > mgmt_bounds.origin.y.0 + 40.0,
        "sidebar options button should sit on the Projects row below the top header: more={more_bounds:?}, mgmt={mgmt_bounds:?}"
    );

    // Tapping Config Center opens the mobile Config Center page, switches tabs cleanly,
    // and pressing Back returns directly to the left screen.
    app.press("id:sessions-header-management").unwrap();
    app.wait_for("id:management-page").unwrap();
    app.press("id:management-tab-providers").unwrap();
    app.wait_for("text:Model Providers").unwrap();
    app.press("id:management-tab-prompts").unwrap();
    app.wait_for("id:management-new-prompt-button").unwrap();
    app.press("id:management-back-button").unwrap();
    app.wait_for_gone("id:management-page", std::time::Duration::from_secs(3))
        .unwrap();

    // Returning from Config Center lands back on the left sessions screen directly.
    app.wait_for("id:sessions-header-usage").unwrap();
    app.press("id:sessions-header-usage").unwrap();
    app.wait_for("id:usage-page").unwrap();
    app.press("id:usage-filter-button").unwrap();
    app.wait_for("text:Filter usage").unwrap();
    app.press("role:button[Done]").unwrap();
    app.wait_for_gone("text:Filter usage", std::time::Duration::from_secs(3))
        .unwrap();
    app.press("id:usage-back-button").unwrap();
    app.wait_for_gone("id:usage-page", std::time::Duration::from_secs(3))
        .unwrap();

    // Returning from Usage Statistics also lands back on the left sessions screen.
    app.wait_for("id:sessions-header-management").unwrap();
}

#[component]
fn UsageHeatmapFixtureShell() -> impl IntoElement {
    let host = vibex_mobile_ui::screens::usage::UsageHost::empty();
    host.open.set(true);
    let mut days = Vec::with_capacity(365);
    for i in 0..365usize {
        let active = i >= 330;
        let tokens = if active {
            ((i - 329) as u64) * 5_000
        } else {
            0
        };
        let turns = if active { (i - 329) as u64 } else { 0 };
        days.push(vibex_mobile_ui::screens::usage::UsageHeatmapDayView {
            date_label: format!("2026-11-{:02}", (i % 28) + 1),
            month_label: (i % 30 == 0).then(|| "Nov".to_string()),
            tokens,
            turns,
            tokens_text: if tokens > 0 {
                format!("{}K", tokens / 1_000)
            } else {
                "0".to_string()
            },
        });
    }
    host.snapshot
        .set(vibex_mobile_ui::screens::usage::UsageSnapshotView {
            has_data: true,
            range_subtitle: "Last 7 days".to_string(),
            kpis: vibex_mobile_ui::screens::usage::UsageSummaryKpisView {
                total_tokens: "1.2M".to_string(),
                turns: "42".to_string(),
                cache_hit_rate: "68%".to_string(),
                output_tokens: "180K".to_string(),
                ..Default::default()
            },
            heatmap: vibex_mobile_ui::screens::usage::UsageHeatmapView {
                start_weekday: 0,
                days,
                max_tokens: 175_000,
                max_turns: 35,
                active_days: 35,
            },
            ..Default::default()
        });
    vibex_mobile_ui::screens::usage::usage_page(host)
}

#[test]
fn usage_heatmap_renders_non_zero_canvas_in_recent_and_full_year_modes() {
    let mut config = EngineConfig::new(
        Root::of::<UsageHeatmapFixtureShell>().tokens(
            nsh_base::Theme::from_json(include_str!("../../theme.json"))
                .expect("theme.json is generated by gen-theme")
                .into_tokens(),
        ),
    );
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
    let mut app = Headless::start(config).unwrap();
    app.wait_for("id:usage-chart-tab-heatmap").unwrap();

    // Switch to Heatmap tab: default Recent (5M) mode renders full-width canvas directly.
    app.press("id:usage-chart-tab-heatmap").unwrap();
    app.wait_for("id:usage-heatmap-canvas").unwrap();
    assert!(app.screen().shows("35 active days"));
    let recent_bounds = app
        .screen()
        .layout("id:usage-heatmap-canvas")
        .unwrap()
        .unwrap()
        .bounds;
    assert!(
        recent_bounds.size.width.0 > 240.0 && recent_bounds.size.height.0 >= 120.0,
        "recent heatmap canvas must have non-zero width and height: {recent_bounds:?}"
    );

    // Switch to 1Y mode: horizontally scrollable canvas also mounts with full width & height.
    app.press("role:button[1Y]").unwrap();
    app.wait_for("id:usage-heatmap-canvas").unwrap();
    let full_bounds = app
        .screen()
        .layout("id:usage-heatmap-canvas")
        .unwrap()
        .unwrap()
        .bounds;
    assert!(
        full_bounds.size.width.0 > 600.0 && full_bounds.size.height.0 >= 120.0,
        "full-year heatmap canvas must preserve full width & height inside horizontal scroll: {full_bounds:?}"
    );
}

fn tall_markdown_transcript(session: &str, count: usize, revision: &str) -> Vec<TimelineEntry> {
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let is_last = index + 1 == count;
        let id = format!("{session}:{revision}:row:{index}");
        if index % 3 == 0 && !is_last {
            entries.push(entry(
                &id,
                EntryKind::User,
                "",
                &format!("User prompt {index} in {session} ({revision})"),
            ));
        } else {
            let body = if is_last {
                format!(
                    "### Final Answer for {session} ({revision})\n\n\
                     First detailed paragraph explaining the architecture, scroll measurement, and bottom alignment invariants so the row spans many wrapped lines on a phone screen.\n\n\
                     - Item one with enough text to wrap onto multiple lines inside a 390pt viewport.\n\
                     - Item two confirming the full Markdown block is significantly taller than the 72pt estimate.\n\
                     - Item three verifying the final line reaches the bottom edge cleanly.\n\n\
                     TAIL_MARKER_{session}_{revision}"
                )
            } else {
                format!(
                    "Detailed agent response {index} in {session} ({revision}).\n\n\
                     This paragraph intentionally wraps across several lines on a 390pt mobile viewport so that intrinsic row measurements substantially exceed the 72pt estimated item size.\n\n\
                     Second paragraph for row {index} adding realistic vertical height to reproduce variable-height transcript measurements."
                )
            };
            let mut answer = entry(&id, EntryKind::Agent, "Claude", &body);
            answer.conclusion = is_last;
            entries.push(answer);
        }
    }
    entries
}

#[component]
fn SessionSwitchBottomShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let session_list = vec![
        SessionSummary {
            id: "s1".to_owned(),
            title: "Session One".to_owned(),
            agent: "Claude".to_owned(),
            meta: "1m".to_owned(),
            state: SessionState::Idle,
            terminal: false,
            project_id: "p1".to_owned(),
            project_name: "vibex".to_owned(),
            workspace_id: "w1".to_owned(),
            workspace_label: "main".to_owned(),
        },
        SessionSummary {
            id: "s2".to_owned(),
            title: "Session Two".to_owned(),
            agent: "Codex".to_owned(),
            meta: "2m".to_owned(),
            state: SessionState::Idle,
            terminal: false,
            project_id: "p1".to_owned(),
            project_name: "vibex".to_owned(),
            workspace_id: "w1".to_owned(),
            workspace_label: "main".to_owned(),
        },
        SessionSummary {
            id: "s3".to_owned(),
            title: "Session Three".to_owned(),
            agent: "Gemini".to_owned(),
            meta: "3m".to_owned(),
            state: SessionState::Idle,
            terminal: false,
            project_id: "p1".to_owned(),
            project_name: "vibex".to_owned(),
            workspace_id: "w1".to_owned(),
            workspace_label: "main".to_owned(),
        },
        SessionSummary {
            id: "s4".to_owned(),
            title: "Session Four".to_owned(),
            agent: "Claude".to_owned(),
            meta: "4m".to_owned(),
            state: SessionState::Idle,
            terminal: false,
            project_id: "p1".to_owned(),
            project_name: "vibex".to_owned(),
            workspace_id: "w1".to_owned(),
            workspace_label: "main".to_owned(),
        },
    ];
    host.sessions.set(session_list);
    let active = host.active;
    let timeline = host.timeline;
    let conversation = host.conversation;
    let has_older = host.has_older;
    let plan = host.plan;
    let predicted_input = host.predicted_input;
    active.set(Some("s1".to_owned()));
    has_older.set(true);
    timeline.set(tall_markdown_transcript("s1", 24, "v1"));
    host.on_select = Rc::new(move |id: &str| {
        // Mirrors `open_session_marking`: clears chrome, then either restores
        // cached history synchronously (`s1..s3`) or enters `Loading` (`s4`).
        active.set(Some(id.to_owned()));
        plan.set(None);
        predicted_input.set(None);
        timeline.set(Vec::new());
        if id == "s4" {
            has_older.set(false);
            conversation.set(ConversationState::Loading);
            return;
        }
        let rows = match id {
            "s1" => tall_markdown_transcript("s1", 24, "v1"),
            "s2" => tall_markdown_transcript("s2", 18, "v1"),
            _ => tall_markdown_transcript("s3", 22, "v1"),
        };
        has_older.set(true);
        conversation.set(ConversationState::Ready);
        timeline.set(rows);
    });
    let reloaded = signal(0u32);
    view()
        .relative()
        .size_full()
        .child(session::session(host))
        .child(
            view()
                .test_id("trigger-full-reload")
                .absolute()
                .bottom(px(8.0))
                .left(px(8.0))
                .z_index(10)
                .on_press(move || {
                    let rev = reloaded.get_untracked() + 1;
                    reloaded.set(rev);
                    let id = active.get_untracked().unwrap_or_else(|| "s3".to_owned());
                    // Disjoint full-window replacement (fewer rows than cached)
                    // as returned by `reload()` after a stale cache restore.
                    timeline.set(tall_markdown_transcript(&id, 15, &format!("reload{rev}")));
                })
                .child(text(move || format!("reloaded={}", reloaded.get()))),
        )
        .child(
            view()
                .test_id("trigger-partial-reload")
                .absolute()
                .bottom(px(28.0))
                .left(px(8.0))
                .z_index(10)
                .on_press(move || {
                    let id = active.get_untracked().unwrap_or_else(|| "s3".to_owned());
                    // Keeps the first two existing rows (partial overlap) while
                    // replacing the remaining tail with unmeasured tall rows.
                    let prefix: Vec<TimelineEntry> =
                        timeline.with_untracked(|rows| rows.iter().take(2).cloned().collect());
                    let mut next = prefix;
                    next.extend(tall_markdown_transcript(&id, 10, "partial"));
                    timeline.set(next);
                })
                .child(text("partial-reload")),
        )
        .child(
            view()
                .test_id("trigger-async-chrome")
                .absolute()
                .bottom(px(48.0))
                .left(px(8.0))
                .z_index(10)
                .on_press(move || {
                    // Simulates plan + predicted prompt arriving asynchronously
                    // right after opening a session, shrinking the list viewport.
                    plan.set(Some(PlanView {
                        title: "Verify mobile scroll".to_owned(),
                        completed: 1,
                        current: 1,
                        steps: vec![PlanStepView {
                            title: "Verify scroll bottom anchor".to_owned(),
                            state: PlanStepState::Running,
                        }],
                    }));
                    predicted_input.set(Some(
                        vibex_mobile_ui::screens::session::PredictedInputView {
                            item_id: SharedString::from("pred-1"),
                            text: SharedString::from(
                                "Run clippy and verify the mobile transcript lands at the bottom",
                            ),
                        },
                    ));
                })
                .child(text("async-chrome")),
        )
        .child(
            view()
                .test_id("finish-s4-load")
                .absolute()
                .bottom(px(68.0))
                .left(px(8.0))
                .z_index(10)
                .on_press(move || {
                    has_older.set(true);
                    conversation.set(ConversationState::Ready);
                    timeline.set(tall_markdown_transcript("s4", 20, "v1"));
                })
                .child(text("finish-s4")),
        )
        .child(
            view()
                .test_id("append-live-row")
                .absolute()
                .bottom(px(8.0))
                .right(px(8.0))
                .z_index(10)
                .on_press(move || {
                    let id = active.get_untracked().unwrap_or_else(|| "s3".to_owned());
                    timeline.update(|rows| {
                        let mut live = entry(
                            &format!("{id}:live:{}", rows.len()),
                            EntryKind::Agent,
                            "Claude",
                            "LIVE_APPENDED_ROW with extra text after user scrolled up.",
                        );
                        live.conclusion = true;
                        rows.push(live);
                    });
                })
                .child(text("append-live")),
        )
}

#[test]
fn entering_sessions_with_tall_rows_always_lands_at_exact_bottom() {
    let assert_at_bottom = |app: &mut Headless, label: &str, marker: &str| {
        app.wait_for(marker).unwrap();
        let probe = app.scroll("id:transcript", px(400.0));
        assert!(
            probe.is_err(),
            "{label}: expected transcript to land at the exact bottom, but scrolling down succeeded (was not at bottom)"
        );
        assert!(
            !app.screen().shows("Jump to latest"),
            "{label}: Jump to latest button should not show when at bottom"
        );
    };

    let mut config = EngineConfig::new(Root::of::<SessionSwitchBottomShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
    let mut app = Headless::start(config).unwrap();

    // 1. Cold open with tall multi-paragraph Markdown rows.
    assert_at_bottom(&mut app, "cold open s1", "TAIL_MARKER_s1_v1");

    // 2. Switch from measured longer s1 -> cached shorter s2 via the Sessions drawer.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Session Two").unwrap();
    app.press("Session Two").unwrap();
    assert_at_bottom(&mut app, "cached switch s1 -> s2", "TAIL_MARKER_s2_v1");

    // 3. Scroll up in s2, then switch to cached longer s3.
    app.scroll("id:transcript", px(-600.0)).unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Session Three").unwrap();
    app.press("Session Three").unwrap();
    assert_at_bottom(
        &mut app,
        "cached switch from scrolled-up s2 -> s3",
        "TAIL_MARKER_s3_v1",
    );

    // 4. Post-cache disjoint full reload arrives while user has not scrolled s3.
    app.press("id:trigger-full-reload").unwrap();
    app.wait_for("reloaded=1").unwrap();
    assert_at_bottom(
        &mut app,
        "post-cache disjoint full reload on s3",
        "TAIL_MARKER_s3_reload1",
    );

    // 5. Post-cache partial-overlap reload arrives while user has not scrolled s3.
    app.press("id:trigger-partial-reload").unwrap();
    assert_at_bottom(
        &mut app,
        "post-cache partial-overlap reload on s3",
        "TAIL_MARKER_s3_partial",
    );

    // 6. Async bottom chrome (plan + predicted prompt) shrinks the list viewport
    //    right after open: list must remain flush at the bottom.
    app.press("id:trigger-async-chrome").unwrap();
    assert_at_bottom(
        &mut app,
        "async composer chrome arrival on s3",
        "TAIL_MARKER_s3_partial",
    );

    // 7. Uncached session switch (`Loading` -> populated) lands at the exact bottom.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("Session Four").unwrap();
    app.press("Session Four").unwrap();
    app.wait_for("Loading conversation…").unwrap();
    app.press("id:finish-s4-load").unwrap();
    assert_at_bottom(&mut app, "uncached load s4", "TAIL_MARKER_s4_v1");

    // 8. Once the user scrolls up manually, subsequent live rows must NOT snap
    //    the viewport back down to the bottom.
    app.scroll("id:transcript", px(-700.0)).unwrap();
    app.press("id:append-live-row").unwrap();
    assert!(
        app.scroll("id:transcript", px(100.0)).is_ok(),
        "manual scroll-up must remain away from the bottom after a live update"
    );
}

#[component]
fn PendingQueuedMessageShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let queued = signal(vec![QueuedMessageView {
        id: 99,
        text: "Queued optimistically".to_owned(),
        attachment_count: 0,
        scheduled_at_ms: None,
        pending: true,
    }]);
    host.queued = queued;
    view()
        .size_full()
        .flex_col()
        .child(
            nsh_base::button()
                .test_id("settle-queued")
                .on_press(move || {
                    queued.update(|items| {
                        for item in items.iter_mut() {
                            item.pending = false;
                        }
                    });
                })
                .child(text("Settle")),
        )
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn pending_queued_message_renders_syncing_badge_and_disables_row_actions() {
    let mut app =
        Headless::start(EngineConfig::new(Root::of::<PendingQueuedMessageShell>())).unwrap();
    app.wait_for("Queued optimistically").unwrap();
    app.wait_for("Syncing…").unwrap();
    app.wait_for("id:queued-syncing-badge-99").unwrap();

    // Pressing Edit on a pending optimistic item must be ignored while syncing.
    let _ = app.press("id:queued-edit-99");
    assert!(!app.screen().shows("Editing queued message"));

    // Once the desktop authority acknowledges, Syncing disappears and Edit works.
    app.press("id:settle-queued").unwrap();
    app.wait_for_gone(
        "id:queued-syncing-badge-99",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.press("id:queued-edit-99").unwrap();
    app.wait_for("Editing queued message").unwrap();
}

#[component]
fn LoadingSkeletonShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    host.timeline = signal(Vec::new());
    host.conversation = signal(ConversationState::Loading);
    session::session(host)
}

#[test]
fn loading_conversation_renders_native_skeleton_with_status_text() {
    let mut app = Headless::start(EngineConfig::new(Root::of::<LoadingSkeletonShell>())).unwrap();
    app.wait_for("id:conversation-loading-skeleton").unwrap();
    app.wait_for("Loading conversation…").unwrap();
}

#[test]
fn collapsing_projects_docks_projects_to_bottom_and_expands_desktop_style_bot_sidebar() {
    let mut config = EngineConfig::new(Root::of::<BotShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(900.0));
    let mut app = Headless::start(config).unwrap();

    // 1. Desktop-synced in-chat Bot notices render live work + needs-you previews.
    app.wait_for("id:mobile-bot-chat-needs-you-notice").unwrap();
    app.wait_for("Needs you · Approve release push").unwrap();
    app.wait_for("id:mobile-bot-chat-live-work-notice").unwrap();
    app.wait_for("Running 1 task(s) · 1 managed session(s)")
        .unwrap();

    // 2. Open the left screen (Sessions drawer): starts in split mode with both Bots and Projects.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:mobile-sidebar-bot-bot-nova").unwrap();
    app.wait_for("id:mobile-sidebar-projects-toggle").unwrap();

    // Collapse Bots first, then collapse Projects -> Bots auto-expands into Full Bot Mode,
    // and Projects docks cleanly to the bottom of the left screen.
    app.press("id:mobile-sidebar-bots-toggle").unwrap();
    app.wait_for("id:mobile-sidebar-bot-mini-bot-nova").unwrap();
    app.press("id:mobile-sidebar-projects-toggle").unwrap();

    app.wait_for("id:mobile-sidebar-bots-full").unwrap();
    app.wait_for("id:mobile-sidebar-projects-dock").unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-nova").unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-echo").unwrap();
    app.wait_for("Running 1 background task").unwrap();
    app.wait_for("Persistent engineering Bot").unwrap();

    // 3. Every Bot starts collapsed by default in Full Bot Mode; every Bot row
    //    exposes the fold chevron, while `+` new-topic appears only on the selected Bot.
    app.wait_for("id:mobile-sidebar-bot-topics-toggle-bot-nova")
        .unwrap();
    app.wait_for("id:mobile-sidebar-bot-new-topic-bot-nova")
        .unwrap();
    app.wait_for("id:mobile-sidebar-bot-topics-toggle-bot-echo")
        .unwrap();
    assert!(
        !app.screen()
            .shows("id:mobile-sidebar-bot-new-topic-bot-echo")
    );
    assert!(
        !app.screen()
            .shows("id:mobile-sidebar-bot-topic-sess-nova-home"),
        "Full Bot Mode must start every Bot collapsed by default"
    );

    // Expanding an unselected Bot still keeps its `+` button hidden until selected.
    app.press("id:mobile-sidebar-bot-topics-toggle-bot-echo")
        .unwrap();
    assert!(
        !app.screen()
            .shows("id:mobile-sidebar-bot-new-topic-bot-echo")
    );
    app.press("id:mobile-sidebar-bot-topics-toggle-bot-echo")
        .unwrap();

    // Expanding Nova persists across leaving and re-entering Full Bot Mode.
    app.press("id:mobile-sidebar-bot-topics-toggle-bot-nova")
        .unwrap();
    app.wait_for("id:mobile-sidebar-bot-topic-sess-nova-home")
        .unwrap();
    app.press("id:mobile-sidebar-projects-toggle").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-projects-dock",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.press("id:mobile-sidebar-projects-toggle").unwrap();
    app.wait_for("id:mobile-sidebar-bots-full").unwrap();
    app.wait_for("id:mobile-sidebar-bot-topic-sess-nova-home")
        .unwrap();

    // Toggling Nova back collapses its topic sub-list cleanly.
    app.press("id:mobile-sidebar-bot-topics-toggle-bot-nova")
        .unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-bot-topic-sess-nova-home",
        std::time::Duration::from_secs(3),
    )
    .unwrap();

    // 4. Filter button opens the native Filter & sort sheet instead of blindly
    //    toggling into an empty state; picking Running keeps Nova and hides Echo,
    //    then resetting restores both Bots.
    app.press("id:mobile-sidebar-bots-filter").unwrap();
    app.wait_for("id:mobile-sidebar-bots-filter-sheet").unwrap();
    app.press("id:mobile-bot-filter-status-running").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-bots-filter-sheet",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-nova").unwrap();
    assert!(
        !app.screen().shows("id:mobile-sidebar-full-bot-bot-echo"),
        "Running filter must hide idle Bot Echo"
    );
    app.press("id:mobile-sidebar-bots-filter").unwrap();
    app.wait_for("id:mobile-sidebar-bots-filter-sheet").unwrap();
    app.press("id:mobile-bot-filter-reset").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-bots-filter-sheet",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-echo").unwrap();

    // 5. Expanding from the bottom-docked Projects bar restores the normal split mode.
    app.press("id:mobile-sidebar-projects-toggle").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-projects-dock",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("id:mobile-sidebar-bot-bot-nova").unwrap();
    app.wait_for("Projects").unwrap();
}

#[component]
fn UserImageThumbnailShell() -> impl IntoElement {
    use vibex_mobile_ui::screens::bot_chat::BotChatBannerView;
    const SAMPLE_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==";
    let mut host = host_with(None, None);
    let preview = host.attachment_preview;
    host.on_open_attachment = Rc::new(move |item: &AttachmentItem| {
        preview.set(Some(item.clone()));
    });
    host.on_close_attachment = Rc::new(move || preview.set(None));
    host.bot.chat.banner.set(Some(BotChatBannerView {
        bot_id: "bot-capsule".to_owned(),
        bot_name: "Capsule".to_owned(),
        bot_description: "Design companion".to_owned(),
        is_cloud_assistant: false,
        expression_label: "Online".to_owned(),
        is_paused: false,
        authority_host_label: "local".to_owned(),
        is_headless_server: false,
        avatar_svg: None,
        active_worker_count: 0,
        managed_session_count: 0,
        managed_controlled_count: 0,
        needs_you_count: 0,
        needs_you_preview_title: None,
        first_look_summary: None,
        quota_resume_caption: None,
        offers: Vec::new(),
        active_session_id: Some("one".to_owned()),
        active_topic_title: "Main chat".to_owned(),
        active_topic_is_home: true,
        active_topic_is_archived: false,
        topic_count: 1,
        topics_supported: true,
        topics: Vec::new(),
    }));
    let mut user = entry(
        "bot-user:1",
        EntryKind::User,
        "",
        "Make an avatar based on this picture",
    );
    user.last_sequence = 1;
    user.reaction = Some("😎".into());
    user.attachments = vec![
        AttachmentItem {
            id: "bot-user:1:0".to_owned(),
            label: "pasted-image.png".to_owned(),
            mime_type: "image/png".to_owned(),
            uri: SAMPLE_PNG.to_owned(),
            thumbnail_uri: None,
        },
        AttachmentItem {
            id: "bot-user:1:1".to_owned(),
            label: "hydrating-image.png".to_owned(),
            mime_type: "image/png".to_owned(),
            uri: "vibex-inline-attachment://1".to_owned(),
            thumbnail_uri: None,
        },
    ];
    host.timeline = signal(vec![user]);
    session::session(host)
}

#[test]
fn user_message_renders_image_thumbnails_above_bubble_and_opens_preview() {
    let mut config = EngineConfig::new(Root::of::<UserImageThumbnailShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
    let mut app = Headless::start(config).unwrap();

    app.wait_for("id:user-message-image-thumbnails").unwrap();
    app.wait_for("id:user-message-image-tile:bot-user:1:0")
        .unwrap();
    app.wait_for("id:user-message-image-tile:bot-user:1:1")
        .unwrap();
    app.wait_for("Make an avatar based on this picture")
        .unwrap();

    // Thumbnail strip sits cleanly ABOVE the user message bubble text, matching Desktop.
    let strip_rect = app
        .screen()
        .layout("id:user-message-image-thumbnails")
        .unwrap()
        .expect("thumbnail strip layout");
    let bubble_rect = app
        .screen()
        .layout("Make an avatar based on this picture")
        .unwrap()
        .expect("user bubble text layout");
    assert!(
        strip_rect.bounds.origin.y + strip_rect.bounds.size.height <= bubble_rect.bounds.origin.y,
        "thumbnail strip ({strip_rect:?}) must appear above the user message bubble ({bubble_rect:?})"
    );

    // Image attachments shown in the top thumbnail strip omit redundant filename pills below.
    assert!(
        !app.screen().shows("pasted-image.png"),
        "ready image thumbnail must hide redundant green filename chip below bubble"
    );
    assert!(
        !app.screen().shows("hydrating-image.png"),
        "hydrating image thumbnail must hide redundant green filename chip below bubble"
    );

    // Tapping the thumbnail opens the Attachment preview sheet showing the filename & image.
    app.press("id:user-message-image-tile:bot-user:1:0")
        .unwrap();
    app.wait_for("Attachment").unwrap();
    app.wait_for("pasted-image.png").unwrap();
}

#[component]
fn SidebarBadgesAndCreationShell() -> impl IntoElement {
    use vibex_mobile_ui::screens::{
        bot_chat::{BotDirectTopicView, BotSecondLineTone, BotSidebarRowView},
        new_session::{
            NewBotAutonomy, NewBotColorChoice, NewBotHost, NewBotPresetView, NewBotReplyStyle,
        },
        session::{BotSessionHost, SidebarBotBadge, SidebarRowKind, SidebarSideChatBadgeState},
    };

    let mut host = host_with(None, None);
    let bot = BotSessionHost::inert();
    bot.feature_enabled.set(true);
    bot.sidebar_bots.set(vec![BotSidebarRowView {
        bot_id: "bot-nova".to_owned(),
        name: "Nova".to_owned(),
        avatar_svg: None,
        accent_hex: None,
        tag: None,
        expression_label: "Online".to_owned(),
        second_line: "Release coordinator".to_owned(),
        second_line_tone: BotSecondLineTone::Muted,
        activity_ts_ms: 0,
        active_workers: 0,
        managed_session_count: 1,
        needs_you_count: 0,
        unread_count: 0,
        is_running: false,
        is_paused: false,
        is_quota_limited: false,
        active: false,
        bot_kind: Default::default(),
        topics_supported: true,
        topics: vec![
            BotDirectTopicView {
                bot_id: "bot-nova".to_owned(),
                session_id: "sess-nova-home".to_owned(),
                title: "Main chat".to_owned(),
                is_home: true,
                is_archived: false,
                is_active: false,
                is_running: false,
                unread_count: 0,
                pending_attention_count: 0,
                preview: None,
                updated_at_ms: 0,
            },
            BotDirectTopicView {
                bot_id: "bot-nova".to_owned(),
                session_id: "sess-nova-release".to_owned(),
                title: "Canary rollout plan".to_owned(),
                is_home: false,
                is_archived: false,
                is_active: false,
                is_running: false,
                unread_count: 0,
                pending_attention_count: 0,
                preview: None,
                updated_at_ms: 0,
            },
        ],
    }]);
    host.bot = bot;

    // Provide a project session carrying all 5 desktop-parity badges.
    let base_rows = host.sidebar.rows.clone();
    host.sidebar.rows = Rc::new(move |query: &str| {
        let mut rows = base_rows(query);
        for row in &mut rows {
            if row.kind == SidebarRowKind::Session && row.id == "s1" {
                row.bot_badge = Some(SidebarBotBadge {
                    bot_id: "bot-nova".to_owned(),
                    bot_name: "Nova".to_owned(),
                    avatar_svg: None,
                    paused_by_human: false,
                });
                row.side_chat_badge = Some(SidebarSideChatBadgeState::Running);
                row.browser_control = true;
                row.computer_control = true;
                row.phone_control = true;
            }
        }
        rows
    });
    host.new_runtime.summary.set(Some(
        vibex_mobile_ui::screens::session::RuntimeSummaryView {
            agent_id: "claude".to_owned(),
            agent: "Claude".to_owned(),
            model_id: "claude-sonnet-4".to_owned(),
            model: "Sonnet 4".to_owned(),
            reasoning: String::new(),
            mode: String::new(),
            reasoning_set: false,
            mode_set: false,
            options_set: false,
            available: true,
        },
    ));

    let created_bots = signal(0usize);
    let new_bot_name = signal(String::new());
    let new_session_open = host.new_session_open;
    host.new_bot = Some(NewBotHost {
        enabled: signal(true),
        presets: vec![NewBotPresetView {
            id: "preset-orb".to_owned(),
            name: "Orb".to_owned(),
            traits: "Warm and steady".to_owned(),
            default_color_id: "coral".to_owned(),
            preview_svg: String::new(),
        }],
        colors: vec![NewBotColorChoice {
            id: "coral".to_owned(),
            label: "Coral".to_owned(),
            hex: 0xF97316,
        }],
        selected_preset_id: signal("preset-orb".to_owned()),
        selected_color_id: signal("coral".to_owned()),
        render_preview_svg: Rc::new(|_, _| String::new()),
        name: new_bot_name,
        description: signal(String::new()),
        reply_style: signal(NewBotReplyStyle::WarmDetailed),
        autonomy: signal(NewBotAutonomy::StandardEngineering),
        allowed_project_ids: signal(Vec::new()),
        busy: signal(false),
        error: signal(None),
        on_create: Rc::new(move || {
            created_bots.update(|n| *n += 1);
            new_session_open.set(false);
        }),
    });

    view()
        .size_full()
        .flex_col()
        .child(
            text(move || format!("created_bots={}", created_bots.get()))
                .test_id("created-bots-counter"),
        )
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn sidebar_row_badges_unified_search_and_dual_mode_creation_work() {
    let mut config = EngineConfig::new(Root::of::<SidebarBadgesAndCreationShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1000.0));
    let mut app = Headless::start(config).unwrap();

    // 1. Open left drawer: verify all 5 desktop-parity project session row badges render.
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:sidebar-session-bot-badge-s1").unwrap();
    app.wait_for("id:sidebar-session-side-chat-s1").unwrap();
    app.wait_for("id:sidebar-session-control-browser-s1")
        .unwrap();
    app.wait_for("id:sidebar-session-control-computer-s1")
        .unwrap();
    app.wait_for("id:sidebar-session-control-phone-s1").unwrap();

    // 2. Unified search in Split Mode matches Bot direct topics inline.
    app.type_text("text:Search sessions", "Canary").unwrap();
    app.wait_for("id:mobile-sidebar-search-bot-topic-sess-nova-release")
        .unwrap();
    app.press("role:button[Clear search]").unwrap();

    // 3. Top `+` with Projects expanded defaults to New Session mode, and switcher
    //    allows jumping into New Bot mode freely.
    app.press("id:mobile-sidebar-new-creation").unwrap();
    app.wait_for("id:new-creation-mode-switcher").unwrap();
    assert!(
        !app.screen().shows("id:new-bot-form"),
        "Projects expanded must default `+` to New session mode"
    );
    app.press("id:new-creation-mode-bot").unwrap();
    app.wait_for("id:new-bot-form").unwrap();
    app.press("id:new-creation-mode-session").unwrap();
    app.wait_for_gone("id:new-bot-form", std::time::Duration::from_secs(3))
        .unwrap();

    // 4. Collapse Projects -> Full Bot Mode: unified search finds Project sessions too,
    //    and top `+` now defaults straight into New Bot mode.
    app.press("role:button[Sessions]").unwrap();
    app.press("id:mobile-sidebar-projects-toggle").unwrap();
    app.wait_for("id:mobile-sidebar-bots-full").unwrap();
    app.type_text("text:Search sessions", "Fix the tests")
        .unwrap();
    app.wait_for("id:mobile-sidebar-full-search-projects")
        .unwrap();
    app.wait_for("id:mobile-sidebar-full-search-project-session-s2")
        .unwrap();
    app.press("role:button[Clear search]").unwrap();

    app.press("id:mobile-sidebar-new-creation").unwrap();
    app.wait_for("id:new-bot-form").unwrap();
    app.type_text("id:new-bot-name-input", "Spark").unwrap();
    app.press("id:new-bot-submit").unwrap();
    app.wait_for("created_bots=1").unwrap();
}

#[component]
fn BotRoomShell() -> impl IntoElement {
    use vibex_mobile_ui::screens::{
        bot_chat::{BotSecondLineTone, BotSidebarRowView},
        bot_room::{
            BotRoomActiveView, BotRoomMemberView, BotRoomMessageView, BotRoomReplyModeView,
            BotRoomSenderKindView, BotRoomSidebarRowView, BotRoomStreamingReplyView,
        },
        new_session::NewBotRoomHost,
        session::BotSessionHost,
    };

    let mut host = host_with(None, None);
    let mut bot = BotSessionHost::inert();
    bot.feature_enabled.set(true);

    let nova_member = BotRoomMemberView {
        bot_id: "bot-nova".to_owned(),
        name: "Nova".to_owned(),
        avatar_svg: None,
        expression_label: "Idle".to_owned(),
        is_lead: true,
        is_running: false,
        is_paused: false,
        is_remote: false,
        instance_label: None,
    };
    let echo_member = BotRoomMemberView {
        bot_id: "bot-echo".to_owned(),
        name: "Echo".to_owned(),
        avatar_svg: None,
        expression_label: "Working".to_owned(),
        is_lead: false,
        is_running: true,
        is_paused: false,
        is_remote: false,
        instance_label: None,
    };
    let spark_member = BotRoomMemberView {
        bot_id: "bot-spark".to_owned(),
        name: "Spark".to_owned(),
        avatar_svg: None,
        expression_label: "Idle".to_owned(),
        is_lead: false,
        is_running: false,
        is_paused: false,
        is_remote: false,
        instance_label: None,
    };

    bot.sidebar_bots.set(vec![
        BotSidebarRowView {
            bot_id: "bot-nova".to_owned(),
            name: "Nova".to_owned(),
            avatar_svg: None,
            accent_hex: None,
            tag: None,
            expression_label: "Idle".to_owned(),
            second_line: "Release coordinator".to_owned(),
            second_line_tone: BotSecondLineTone::Muted,
            activity_ts_ms: 0,
            active_workers: 0,
            managed_session_count: 0,
            needs_you_count: 0,
            unread_count: 0,
            is_running: false,
            is_paused: false,
            is_quota_limited: false,
            active: false,
            bot_kind: Default::default(),
            topics_supported: true,
            topics: Vec::new(),
        },
        BotSidebarRowView {
            bot_id: "bot-echo".to_owned(),
            name: "Echo".to_owned(),
            avatar_svg: None,
            accent_hex: None,
            tag: None,
            expression_label: "Working".to_owned(),
            second_line: "Backend specialist".to_owned(),
            second_line_tone: BotSecondLineTone::Accent,
            activity_ts_ms: 0,
            active_workers: 1,
            managed_session_count: 0,
            needs_you_count: 0,
            unread_count: 0,
            is_running: true,
            is_paused: false,
            is_quota_limited: false,
            active: false,
            bot_kind: Default::default(),
            topics_supported: true,
            topics: Vec::new(),
        },
    ]);

    let initial_room_row = BotRoomSidebarRowView {
        room_id: "room-1".to_owned(),
        title: "Release Crew".to_owned(),
        members: vec![nova_member.clone(), echo_member.clone()],
        lead_bot_id: "bot-nova".to_owned(),
        reply_mode: BotRoomReplyModeView::DefaultBot,
        preview: "Echo: Build looks green".to_owned(),
        streaming_label: None,
        updated_at_ms: 1_000,
        unread_count: 2,
        is_running: false,
        needs_you_count: 0,
        active: false,
    };
    let sidebar_rooms = bot.sidebar_rooms;
    sidebar_rooms.set(vec![initial_room_row]);

    let active_room = bot.room.active_room;
    let room_messages = bot.room.messages;
    let room_streaming = bot.room.streaming;
    let last_sent = signal(String::new());
    let created_rooms = signal(0usize);

    let nova_for_open = nova_member.clone();
    let echo_for_open = echo_member.clone();
    let spark_for_open = spark_member.clone();
    bot.on_select_room = Rc::new(move |rid: &str| {
        if rid == "room-1" {
            sidebar_rooms.update(|list| {
                for r in list.iter_mut() {
                    r.active = r.room_id == rid;
                    if r.active {
                        r.unread_count = 0;
                    }
                }
            });
            active_room.set(Some(BotRoomActiveView {
                room_id: "room-1".to_owned(),
                title: "Release Crew".to_owned(),
                lead_bot_id: "bot-nova".to_owned(),
                last_addressed_bot_id: None,
                reply_mode: BotRoomReplyModeView::DefaultBot,
                members: vec![nova_for_open.clone(), echo_for_open.clone()],
                available_to_add: vec![spark_for_open.clone()],
                unreachable_labels: Vec::new(),
            }));
            room_messages.set(vec![
                BotRoomMessageView {
                    id: "m1".to_owned(),
                    sender_kind: BotRoomSenderKindView::User,
                    sender_bot_id: None,
                    sender_label: "You".to_owned(),
                    sender_avatar_svg: None,
                    text: "@Nova status check".to_owned(),
                    routed_bot_names: vec!["Nova".to_owned()],
                    created_at_ms: 0,
                    pending: false,
                },
                BotRoomMessageView {
                    id: "m2".to_owned(),
                    sender_kind: BotRoomSenderKindView::Bot,
                    sender_bot_id: Some("bot-nova".to_owned()),
                    sender_label: "Nova".to_owned(),
                    sender_avatar_svg: None,
                    text: "All **checks** passed cleanly.".to_owned(),
                    routed_bot_names: Vec::new(),
                    created_at_ms: 0,
                    pending: false,
                },
            ]);
            room_streaming.set(vec![BotRoomStreamingReplyView {
                room_id: "room-1".to_owned(),
                bot_id: "bot-echo".to_owned(),
                sender_label: "Echo".to_owned(),
                avatar_svg: None,
                text: "Drafting release summary…".to_owned(),
            }]);
        }
    });

    bot.room.on_send = Rc::new(move |_rid: &str, text: &str| {
        last_sent.set(text.to_owned());
        room_messages.update(|msgs| {
            msgs.push(BotRoomMessageView {
                id: "m3".to_owned(),
                sender_kind: BotRoomSenderKindView::User,
                sender_bot_id: None,
                sender_label: "You".to_owned(),
                sender_avatar_svg: None,
                text: text.to_owned(),
                routed_bot_names: Vec::new(),
                created_at_ms: 0,
                pending: false,
            });
        });
    });
    bot.room.on_stop = Rc::new(move |_rid: &str| {
        room_streaming.set(Vec::new());
    });
    bot.room.on_rename = Rc::new(move |_rid: &str, next_title: &str| {
        active_room.update(|r| {
            if let Some(room) = r.as_mut() {
                room.title = next_title.to_owned();
            }
        });
        sidebar_rooms.update(|list| {
            for r in list.iter_mut() {
                r.title = next_title.to_owned();
            }
        });
    });
    bot.room.on_set_reply_mode = Rc::new(move |_rid: &str, mode: BotRoomReplyModeView| {
        active_room.update(|r| {
            if let Some(room) = r.as_mut() {
                room.reply_mode = mode;
            }
        });
    });
    bot.room.on_set_lead = Rc::new(move |_rid: &str, bid: &str| {
        active_room.update(|r| {
            if let Some(room) = r.as_mut() {
                room.lead_bot_id = bid.to_owned();
                for m in &mut room.members {
                    m.is_lead = m.bot_id == bid;
                }
            }
        });
    });
    bot.room.on_add_member = Rc::new(move |_rid: &str, bid: &str| {
        active_room.update(|r| {
            if let Some(room) = r.as_mut()
                && let Some(pos) = room.available_to_add.iter().position(|m| m.bot_id == bid)
            {
                let added = room.available_to_add.remove(pos);
                room.members.push(added);
            }
        });
    });
    bot.room.on_remove_member = Rc::new(move |_rid: &str, bid: &str| {
        active_room.update(|r| {
            if let Some(room) = r.as_mut()
                && room.members.len() > 1
                && let Some(pos) = room.members.iter().position(|m| m.bot_id == bid)
            {
                let removed = room.members.remove(pos);
                room.available_to_add.push(removed);
            }
        });
    });
    bot.room.on_delete = Rc::new(move |rid: &str| {
        sidebar_rooms.update(|list| list.retain(|r| r.room_id != rid));
        active_room.set(None);
    });
    bot.room.on_close = Rc::new(move || {
        active_room.set(None);
    });
    host.bot = bot;

    let new_session_open = host.new_session_open;
    let create_room_title = signal(String::new());
    let create_room_selected = signal(Vec::<String>::new());
    let create_room_lead = signal(None::<String>);
    host.new_bot_room = Some(NewBotRoomHost {
        enabled: signal(true),
        available_bots: signal(vec![nova_member, echo_member, spark_member]),
        title: create_room_title,
        selected_bot_ids: create_room_selected,
        lead_bot_id: create_room_lead,
        reply_mode: signal(BotRoomReplyModeView::DefaultBot),
        busy: signal(false),
        error: signal(None),
        render_avatar: None,
        on_create: Rc::new(move || {
            created_rooms.update(|n| *n += 1);
            new_session_open.set(false);
        }),
    });

    view()
        .size_full()
        .flex_col()
        .child(
            text(move || {
                format!(
                    "sent={}|created_rooms={}",
                    last_sent.get(),
                    created_rooms.get()
                )
            })
            .test_id("bot-room-test-telemetry"),
        )
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn bot_group_rooms_sidebar_chat_mentions_settings_and_creation_work() {
    let mut config = EngineConfig::new(Root::of::<BotRoomShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1000.0));
    let mut app = Headless::start(config).unwrap();

    // 1. Open left drawer: verify Group Room shows in Split Mode strip and Full Bot Mode list.
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:mobile-sidebar-room-room-1").unwrap();
    app.wait_for("id:mobile-sidebar-room-unread-room-1")
        .unwrap();

    // Collapse Projects -> Full Bot Mode shows Group chats section above Direct Bots.
    app.press("id:mobile-sidebar-projects-toggle").unwrap();
    app.wait_for("id:mobile-sidebar-rooms-full-section")
        .unwrap();
    app.wait_for("id:mobile-sidebar-full-room-room-1").unwrap();

    // Top category pill bar narrows cleanly to Group chats only, then returns to All.
    app.wait_for("id:mobile-sidebar-bot-category-bar").unwrap();
    app.wait_for("id:mobile-sidebar-bot-category-groups")
        .unwrap();
    app.press("id:mobile-sidebar-bot-category-groups").unwrap();
    app.wait_for("id:mobile-sidebar-full-room-room-1").unwrap();
    assert!(
        !app.screen().shows("id:mobile-sidebar-full-bot-bot-nova"),
        "Groups category pill must hide direct Bots"
    );
    app.press("id:mobile-sidebar-bot-category-all").unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-nova").unwrap();

    // 2. Open the Group Room chat: verify persisted messages + live streaming reply render.
    app.press("id:mobile-sidebar-full-room-room-1").unwrap();
    app.wait_for("id:mobile-bot-room-page").unwrap();
    app.wait_for("id:mobile-bot-room-msg-m1").unwrap();
    app.wait_for("id:mobile-bot-room-msg-m2").unwrap();
    app.wait_for("id:mobile-bot-room-streaming-bot-echo")
        .unwrap();

    // Stop active streaming so Send button appears, then use @Nova chip + send message.
    app.press("id:mobile-bot-room-stop").unwrap();
    app.wait_for_gone(
        "id:mobile-bot-room-streaming-bot-echo",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.press("id:mobile-bot-room-chip-bot-nova").unwrap();
    app.wait_for("Will wake: Nova").unwrap();
    app.type_text("id:mobile-bot-room-composer-input", "ship it")
        .unwrap();
    app.press("id:mobile-bot-room-send").unwrap();
    app.wait_for("sent=@Nova ship it|created_rooms=0").unwrap();

    // 3. Open Group Settings sheet: switch reply mode, set lead, add & remove member, delete room.
    app.press("id:mobile-bot-room-header-title").unwrap();
    app.wait_for("id:mobile-bot-room-settings-sheet").unwrap();
    app.press("id:mobile-bot-room-mode-all").unwrap();
    app.press("id:mobile-bot-room-set-lead-bot-echo").unwrap();
    app.press("id:mobile-bot-room-add-member-bot-spark")
        .unwrap();
    app.wait_for("id:mobile-bot-room-remove-member-bot-spark")
        .unwrap();
    app.press("id:mobile-bot-room-remove-member-bot-spark")
        .unwrap();

    // Delete room asks for destructive confirmation first.
    app.answer_dialogs_myself();
    app.press("id:mobile-bot-room-delete").unwrap();
    let dlg = app
        .pending_dialog()
        .expect("deleting group chat must confirm first")
        .clone();
    assert_eq!(dlg.title.as_deref(), Some("Delete this group chat?"));
    app.answer_dialog(nsh_testing::DialogAnswer::Press("Delete".into()))
        .unwrap();
    app.wait_for_gone("id:mobile-bot-room-page", std::time::Duration::from_secs(3))
        .unwrap();

    // 4. Create a new Bot Group Chat from the Full Bot sidebar's quick New Group button.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:mobile-sidebar-new-room").unwrap();
    app.press("id:mobile-sidebar-new-room").unwrap();
    app.wait_for("id:new-bot-room-form").unwrap();
    app.press("id:new-bot-room-member-bot-nova").unwrap();
    app.press("id:new-bot-room-member-bot-echo").unwrap();
    app.type_text("id:new-bot-room-title-input", "Launch Squad")
        .unwrap();
    app.press("id:new-bot-room-submit").unwrap();
    app.wait_for("sent=@Nova ship it|created_rooms=1").unwrap();
}

#[component]
fn BotFavoritesShell() -> impl IntoElement {
    use vibex_mobile_ui::screens::{
        bot_chat::{BotSecondLineTone, BotSidebarRowView},
        bot_room::{BotRoomMemberView, BotRoomReplyModeView, BotRoomSidebarRowView},
        session::BotSessionHost,
    };

    let mut host = host_with(None, None);
    let mut bot = BotSessionHost::inert();
    bot.feature_enabled.set(true);
    bot.projects_collapsed.set(true);

    let make_bot =
        |id: &str, name: &str, hex: Option<u32>, active: bool, unread: usize| BotSidebarRowView {
            bot_id: id.to_owned(),
            name: name.to_owned(),
            avatar_svg: None,
            accent_hex: hex,
            tag: None,
            expression_label: "Idle".to_owned(),
            second_line: "Ready".to_owned(),
            second_line_tone: BotSecondLineTone::Muted,
            activity_ts_ms: 1_000,
            active_workers: 0,
            managed_session_count: 0,
            needs_you_count: 0,
            unread_count: unread,
            is_running: false,
            is_paused: false,
            is_quota_limited: false,
            active,
            bot_kind: Default::default(),
            topics_supported: true,
            topics: Vec::new(),
        };

    bot.sidebar_bots.set(vec![
        make_bot("bot-capsule", "Capsule", Some(0xF59E0B), false, 0),
        make_bot("bot-cloud", "Cloud", Some(0x0EA5E9), true, 0),
        make_bot("bot-star", "Star", Some(0xF97316), false, 2),
        make_bot("bot-cat", "Cat", None, false, 0),
    ]);
    bot.sidebar_rooms.set(vec![BotRoomSidebarRowView {
        room_id: "room-team".to_owned(),
        title: "Team Squad".to_owned(),
        members: vec![BotRoomMemberView {
            bot_id: "bot-capsule".to_owned(),
            name: "Capsule".to_owned(),
            avatar_svg: None,
            expression_label: "Idle".to_owned(),
            is_lead: true,
            is_running: false,
            is_paused: false,
            is_remote: false,
            instance_label: None,
        }],
        lead_bot_id: "bot-capsule".to_owned(),
        reply_mode: BotRoomReplyModeView::DefaultBot,
        preview: "Capsule: Ready".to_owned(),
        streaming_label: None,
        updated_at_ms: 2_000,
        unread_count: 1,
        is_running: false,
        needs_you_count: 0,
        active: false,
    }]);

    // Pre-populate pinned favorites (mirrors Desktop's ui_state.bot_sidebar.pinned_keys).
    bot.pinned_keys.set(vec![
        "bot:bot-capsule".to_owned(),
        "bot:bot-cloud".to_owned(),
        "room:room-team".to_owned(),
    ]);

    let selected_log: Signal<String> = signal(String::new());
    bot.on_select_bot = Rc::new(move |id: &str| {
        selected_log.set(format!("bot:{id}"));
    });
    bot.on_select_room = Rc::new(move |id: &str| {
        selected_log.set(format!("room:{id}"));
    });
    let pinned_keys_sig = bot.pinned_keys;
    host.bot = bot;

    view()
        .size_full()
        .flex_col()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(move || format!("selected={}", selected_log.get()))
                        .text_size(px(10.0))
                        .test_id("bot-favorites-telemetry"),
                )
                .child(
                    nsh_base::button()
                        .test_id("bot-favorites-set-one")
                        .on_press(move || {
                            pinned_keys_sig.set(vec!["bot:bot-cloud".to_owned()]);
                        })
                        .child(text("set1").text_size(px(10.0))),
                )
                .child(
                    nsh_base::button()
                        .test_id("bot-favorites-set-five")
                        .on_press(move || {
                            pinned_keys_sig.set(vec![
                                "bot:bot-capsule".to_owned(),
                                "bot:bot-cloud".to_owned(),
                                "bot:bot-star".to_owned(),
                                "bot:bot-cat".to_owned(),
                                "room:room-team".to_owned(),
                            ]);
                        })
                        .child(text("set5").text_size(px(10.0))),
                ),
        )
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn bot_favorites_showcase_renders_at_top_of_full_bot_mode_and_supports_pin_unpin() {
    let mut config = EngineConfig::new(Root::of::<BotFavoritesShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1000.0));
    let mut app = Headless::start(config).unwrap();

    // Open left drawer into Full Bot Mode.
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:mobile-sidebar-bots-full").unwrap();
    app.wait_for("id:mobile-sidebar-bot-favorites").unwrap();

    // 1. All 3 pinned favorites (2 Bots + 1 Room) render in the top Favorites Showcase.
    app.wait_for("id:mobile-sidebar-favorite-bot-bot-capsule")
        .unwrap();
    app.wait_for("id:mobile-sidebar-favorite-bot-bot-cloud")
        .unwrap();
    app.wait_for("id:mobile-sidebar-favorite-room-room-team")
        .unwrap();

    // 2. Tapping a favorite Bot selects it and closes the drawer; tapping a favorite Room selects the Room.
    app.press("id:mobile-sidebar-favorite-bot-bot-cloud")
        .unwrap();
    app.wait_for("selected=bot:bot-cloud").unwrap();

    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:mobile-sidebar-favorite-room-room-team")
        .unwrap();
    app.press("id:mobile-sidebar-favorite-room-room-team")
        .unwrap();
    app.wait_for("selected=room:room-team").unwrap();

    // 3. Long-pressing a pinned favorite tile offers "Unpin from top" and removes it live.
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:mobile-sidebar-favorite-bot-bot-capsule")
        .unwrap();
    app.long_press("id:mobile-sidebar-favorite-bot-bot-capsule")
        .unwrap();
    app.wait_for("Unpin from top").unwrap();
    app.press("Unpin from top").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-favorite-bot-bot-capsule",
        std::time::Duration::from_secs(3),
    )
    .unwrap();

    // 4. Long-pressing an unpinned Bot row offers "Pin to top" and adds it to Favorites Showcase.
    app.wait_for("id:mobile-sidebar-full-bot-bot-star").unwrap();
    app.long_press("id:mobile-sidebar-full-bot-bot-star")
        .unwrap();
    app.wait_for("Pin to top").unwrap();
    app.press("Pin to top").unwrap();
    app.wait_for("id:mobile-sidebar-favorite-bot-bot-star")
        .unwrap();

    // 5. Verify 1-item hero layout and 4+-item compact strip layout both render cleanly.
    app.press("id:bot-favorites-set-one").unwrap();
    app.wait_for("id:mobile-sidebar-favorite-bot-bot-cloud")
        .unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-favorite-bot-bot-star",
        std::time::Duration::from_secs(3),
    )
    .unwrap();

    app.press("id:bot-favorites-set-five").unwrap();
    app.wait_for("id:mobile-sidebar-favorite-bot-bot-cat")
        .unwrap();
    app.wait_for("id:mobile-sidebar-favorite-room-room-team")
        .unwrap();
}

#[component]
fn BotCustomGroupsShell() -> impl IntoElement {
    use vibex_mobile_ui::screens::{
        bot_chat::{BotCustomGroupView, BotSecondLineTone, BotSidebarRowView},
        session::BotSessionHost,
    };

    let mut host = host_with(None, None);
    let bot = BotSessionHost::inert();
    bot.feature_enabled.set(true);
    bot.projects_collapsed.set(true);

    let make_bot = |id: &str, name: &str, unread: usize| BotSidebarRowView {
        bot_id: id.to_owned(),
        name: name.to_owned(),
        avatar_svg: None,
        accent_hex: None,
        tag: None,
        expression_label: "Idle".to_owned(),
        second_line: "Ready".to_owned(),
        second_line_tone: BotSecondLineTone::Muted,
        activity_ts_ms: 1_000,
        active_workers: 0,
        managed_session_count: 0,
        needs_you_count: 0,
        unread_count: unread,
        is_running: false,
        is_paused: false,
        is_quota_limited: false,
        active: false,
        bot_kind: Default::default(),
        topics_supported: true,
        topics: Vec::new(),
    };

    bot.sidebar_bots.set(vec![
        make_bot("bot-cat", "Cat", 2),
        make_bot("bot-capsule", "Capsule", 0),
    ]);
    bot.custom_groups.set(vec![BotCustomGroupView {
        id: "grp-test".to_owned(),
        name: "test".to_owned(),
        collapsed: false,
    }]);
    let mut assignments = std::collections::BTreeMap::new();
    assignments.insert("bot-cat".to_owned(), "grp-test".to_owned());
    bot.bot_group_assignments.set(assignments);
    host.bot = bot;

    view()
        .size_full()
        .flex_col()
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn bot_custom_groups_render_collapse_manage_and_assign_in_full_bot_mode() {
    let mut config = EngineConfig::new(Root::of::<BotCustomGroupsShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1000.0));
    let mut app = Headless::start(config).unwrap();

    // Open left drawer into Full Bot Mode.
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:mobile-sidebar-bots-full").unwrap();

    // 1. Custom group "test" renders with "Cat" inside and "Other Bots" renders "Capsule" below.
    app.wait_for("id:mobile-sidebar-bot-group-grp-test")
        .unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-cat").unwrap();
    app.wait_for("id:mobile-sidebar-other-bots-header").unwrap();
    app.wait_for("Other Bots").unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-capsule")
        .unwrap();

    // 2. Tapping group header collapses it (hiding "Cat" and showing count), tapping again expands.
    app.press("id:mobile-sidebar-bot-group-grp-test").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-full-bot-bot-cat",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("test · 1").unwrap();
    app.press("id:mobile-sidebar-bot-group-grp-test").unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-cat").unwrap();

    // 3. Create a new group via header `folder-plus` button.
    app.press("id:mobile-sidebar-new-bot-group").unwrap();
    app.wait_for("id:mobile-bot-group-create-sheet").unwrap();
    app.type_text("id:mobile-bot-group-create-input", "Work")
        .unwrap();
    app.press("id:mobile-bot-group-create-submit").unwrap();
    app.wait_for_gone(
        "id:mobile-bot-group-create-sheet",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("Work").unwrap();

    // 4. Long-press ungrouped Bot ("Capsule") -> Move to group -> pick "test".
    app.long_press("id:mobile-sidebar-full-bot-bot-capsule")
        .unwrap();
    app.wait_for("Move to group").unwrap();
    app.press("Move to group").unwrap();
    app.wait_for("id:mobile-bot-assign-group-sheet").unwrap();
    app.press("id:mobile-bot-assign-group-option-grp-test")
        .unwrap();
    app.wait_for_gone(
        "id:mobile-bot-assign-group-sheet",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    // Both Bots are now grouped, so "Other Bots" header disappears.
    app.wait_for_gone(
        "id:mobile-sidebar-other-bots-header",
        std::time::Duration::from_secs(3),
    )
    .unwrap();

    // 5. Open group menu -> Rename "test" (pre-filled with current name) -> saves updated name.
    app.press("id:mobile-sidebar-bot-group-menu-grp-test")
        .unwrap();
    app.wait_for("Rename group").unwrap();
    app.press("Rename group").unwrap();
    app.wait_for("id:mobile-bot-group-rename-sheet").unwrap();
    app.type_text("id:mobile-bot-group-rename-input", " Core")
        .unwrap();
    app.press("id:mobile-bot-group-rename-submit").unwrap();
    app.wait_for_gone(
        "id:mobile-bot-group-rename-sheet",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("test Core").unwrap();

    // 6. Open group menu -> Manage Bots sheet -> untick Capsule so it returns under Other Bots.
    app.press("id:mobile-sidebar-bot-group-menu-grp-test")
        .unwrap();
    app.wait_for("Manage Bots").unwrap();
    app.press("Manage Bots").unwrap();
    app.wait_for("id:mobile-bot-group-members-sheet").unwrap();
    app.press("id:mobile-bot-group-member-toggle-bot-capsule")
        .unwrap();
    app.press("role:button[Close]").unwrap();
    app.wait_for_gone(
        "id:mobile-bot-group-members-sheet",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("id:mobile-sidebar-other-bots-header").unwrap();

    // 7. Delete group "test Core" -> confirms first, dissolves group, Bots stay intact.
    app.answer_dialogs_myself();
    app.press("id:mobile-sidebar-bot-group-menu-grp-test")
        .unwrap();
    app.wait_for("Delete group").unwrap();
    app.press("Delete group").unwrap();
    let dlg = app
        .pending_dialog()
        .expect("deleting custom Bot group must confirm first")
        .clone();
    assert_eq!(
        dlg.message.as_deref(),
        Some("Only dissolves the group; Bots stay intact.")
    );
    app.answer_dialog(nsh_testing::DialogAnswer::Press("Delete".into()))
        .unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-bot-group-grp-test",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    // Bots stay intact under "Other Bots" (since "Work" group still exists).
    app.wait_for("id:mobile-sidebar-other-bots-header").unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-cat").unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-capsule")
        .unwrap();
}

#[component]
fn BotTagsAndColdStartShell() -> impl IntoElement {
    use vibex_mobile_ui::screens::{
        bot_chat::{BotSecondLineTone, BotSidebarRowView},
        session::BotSessionHost,
    };

    let mut host = host_with(None, None);
    let bot = BotSessionHost::inert();
    // Simulate cold start where user left in Full Bot Mode (`projects_collapsed = true`,
    // `feature_enabled = true`) while Bot statuses are still loading and Project sessions
    // are already present from cache.
    bot.feature_enabled.set(true);
    bot.projects_collapsed.set(true);
    bot.overview_loading.set(true);
    bot.pinned_keys.set(vec!["bot:bot-capsule".to_owned()]);

    let sidebar_bots = bot.sidebar_bots;
    let overview_loading = bot.overview_loading;
    host.bot = bot;

    view()
        .size_full()
        .flex_col()
        .child(
            nsh_base::button()
                .test_id("bot-cold-start-finish-load")
                .on_press(move || {
                    let make_bot = |id: &str, name: &str, tag: Option<&str>| BotSidebarRowView {
                        bot_id: id.to_owned(),
                        name: name.to_owned(),
                        avatar_svg: None,
                        accent_hex: Some(0x0EA5E9),
                        tag: tag.map(str::to_owned),
                        expression_label: "Idle".to_owned(),
                        second_line: "Ready".to_owned(),
                        second_line_tone: BotSecondLineTone::Muted,
                        activity_ts_ms: 1_000,
                        active_workers: 0,
                        managed_session_count: 0,
                        needs_you_count: 0,
                        unread_count: 0,
                        is_running: false,
                        is_paused: false,
                        is_quota_limited: false,
                        active: false,
                        bot_kind: Default::default(),
                        topics_supported: true,
                        topics: Vec::new(),
                    };
                    sidebar_bots.set(vec![
                        make_bot("bot-capsule", "Capsule", Some("Release")),
                        make_bot("bot-cloud", "Cloud", None),
                    ]);
                    overview_loading.set(false);
                })
                .child(text("finish-bot-load").text_size(px(10.0))),
        )
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn bot_tags_and_full_bot_mode_cold_start_avoid_project_flash() {
    let mut config = EngineConfig::new(Root::of::<BotTagsAndColdStartShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1000.0));
    let mut app = Headless::start(config).unwrap();

    // 1. Cold start: opening left screen IMMEDIATELY shows Full Bot Mode (with Projects docked
    // at bottom and loading state), never flashing the expanded Projects tree.
    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("id:mobile-sidebar-bots-full").unwrap();
    app.wait_for("id:mobile-sidebar-projects-dock").unwrap();
    app.wait_for("Loading Bots…").unwrap();
    assert!(
        !app.screen().shows("Fix the tests"),
        "Projects sessions must not flash on cold start when Full Bot Mode was active"
    );

    // 2. Once Bots finish loading, tags render inline on Bot rows AND on Favorites Showcase tiles.
    app.press("id:bot-cold-start-finish-load").unwrap();
    app.wait_for("id:mobile-sidebar-full-bot-bot-capsule")
        .unwrap();
    app.wait_for("id:mobile-sidebar-bot-tag-bot-capsule")
        .unwrap();
    app.wait_for("id:mobile-sidebar-favorite-bot-tag-bot-capsule")
        .unwrap();
    app.wait_for("Release").unwrap();

    // 3. Long-pressing an untagged Bot lets the user set a short tag, then clear it.
    app.long_press("id:mobile-sidebar-full-bot-bot-cloud")
        .unwrap();
    app.wait_for("Set tag").unwrap();
    app.press("Set tag").unwrap();
    app.wait_for("id:mobile-bot-tag-sheet").unwrap();
    app.type_text("id:mobile-bot-tag-input", "Ops").unwrap();
    app.press("id:mobile-bot-tag-submit").unwrap();
    app.wait_for_gone("id:mobile-bot-tag-sheet", std::time::Duration::from_secs(3))
        .unwrap();
    app.wait_for("id:mobile-sidebar-bot-tag-bot-cloud").unwrap();
    app.wait_for("Ops").unwrap();

    app.long_press("id:mobile-sidebar-full-bot-bot-cloud")
        .unwrap();
    app.wait_for("Edit tag").unwrap();
    app.press("Edit tag").unwrap();
    app.wait_for("id:mobile-bot-tag-clear").unwrap();
    app.press("id:mobile-bot-tag-clear").unwrap();
    app.wait_for_gone(
        "id:mobile-sidebar-bot-tag-bot-cloud",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
}

#[component]
fn ArchiveFolderAndGroupShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let archived = signal(String::new());
    host.sidebar_sections.set(vec![
        SidebarSectionView {
            kind: SidebarSectionKind::Folder,
            pinned: false,
            project_id: None,
            workspace_id: None,
            parent_id: None,
            depth: 0,
            collapsed: false,
            id: "folder-root".to_owned(),
            name: "RootFolder".to_owned(),
            session_ids: Vec::new(),
            auto_archive_after_days: None,
            auto_continue: false,
        },
        SidebarSectionView {
            kind: SidebarSectionKind::Folder,
            pinned: false,
            project_id: Some("p1".to_owned()),
            workspace_id: None,
            parent_id: None,
            depth: 0,
            collapsed: false,
            id: "folder-proj".to_owned(),
            name: "ProjectFolder".to_owned(),
            session_ids: vec!["s2".to_owned()],
            auto_archive_after_days: None,
            auto_continue: false,
        },
        SidebarSectionView {
            kind: SidebarSectionKind::Group,
            pinned: false,
            project_id: Some("p1".to_owned()),
            workspace_id: None,
            parent_id: None,
            depth: 0,
            collapsed: false,
            id: "group-1".to_owned(),
            name: "Pair".to_owned(),
            session_ids: vec!["s1".to_owned(), "s2".to_owned()],
            auto_archive_after_days: None,
            auto_continue: false,
        },
    ]);
    host.on_archive_folder = Rc::new(move |id: &str| {
        archived.set(format!("archived-folder={id}"));
    });
    host.on_archive_group = Rc::new(move |id: &str| {
        archived.set(format!("archived-group={id}"));
    });
    view()
        .flex_1()
        .flex_col()
        .child(text(move || archived.get()).text_size(px(10.0)))
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn folder_and_session_group_menus_support_archive() {
    let mut config = EngineConfig::new(Root::of::<ArchiveFolderAndGroupShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1600.0));
    let mut app = Headless::start(config).unwrap();

    app.wait_for("Good morning").unwrap();
    app.press("role:button[Sessions]").unwrap();
    app.wait_for("ProjectFolder").unwrap();

    // Project-scoped folder shows Archive folder and invokes on_archive_folder.
    app.long_press("role:button[ProjectFolder]").unwrap();
    app.wait_for("Archive folder").unwrap();
    app.press("Archive folder").unwrap();
    app.wait_for("archived-folder=folder-proj").unwrap();

    // Root-level folder (project_id = None) must not offer Archive folder.
    app.long_press("role:button[RootFolder]").unwrap();
    app.wait_for("Delete").unwrap();
    assert!(!app.screen().shows("Archive folder"));
    app.press("Rename").unwrap();
    app.wait_for("Rename folder").unwrap();
    app.press("role:button[Close]").unwrap();

    // Session group shows Archive group and its sessions and invokes on_archive_group.
    app.long_press("role:button[Pair]").unwrap();
    app.wait_for("Archive group and its sessions").unwrap();
    app.press("Archive group and its sessions").unwrap();
    app.wait_for("archived-group=group-1").unwrap();
}

#[component]
fn ViewedImageActivityShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let preview = host.attachment_preview;
    let opened_full_uri = signal(String::new());
    let retried_row = signal(String::new());
    host.on_open_attachment = Rc::new(move |item: &AttachmentItem| {
        opened_full_uri.set(item.uri.clone());
        preview.set(Some(item.clone()));
    });
    host.on_retry_activity_image = Rc::new(move |row_id: &str, seq: i64| {
        retried_row.set(format!("retried={row_id}:{seq}"));
    });

    let mut fold = entry("turn-header:t1", EntryKind::ProcessHeader, "", "");
    fold.turn_id = "t1".to_owned();
    fold.expanded = true;
    fold.expandable = true;

    let mut ready_row = entry("img-ready", EntryKind::Tool, "Viewed 1 image", "");
    ready_row.parent_id = Some(fold.id.clone());
    ready_row.turn_id = "t1".to_owned();
    ready_row.last_sequence = 10;
    ready_row.expanded = true;
    ready_row.expandable = true;
    ready_row.activity = Some(ActivityView {
        glyph: ActivityGlyph::Image,
        target: "screenshot.png".to_owned(),
        path: Some("shots/screenshot.png".to_owned()),
        failed: false,
        error: None,
        duration: None,
        added_lines: None,
        removed_lines: None,
        details_pending: false,
        details_loading: false,
        details: vec![ActivityDetail {
            label: "Path".to_owned(),
            text: "shots/screenshot.png".to_owned(),
            copy: "shots/screenshot.png".to_owned(),
        }],
        images: ActivityImageState::Ready(vec![ActivityImagePreview {
            id: "img-ready:img:0".to_owned(),
            label: "screenshot.png".to_owned(),
            mime_type: "image/png".to_owned(),
            thumbnail_uri: "file:///cache/thumb-512-abc.jpg".to_owned(),
            full_uri: "file:///cache/full-abc.png".to_owned(),
            width: 2048,
            height: 1536,
        }]),
    });

    let mut loading_row = entry("img-loading", EntryKind::Tool, "Viewing 1 image", "");
    loading_row.parent_id = Some(fold.id.clone());
    loading_row.turn_id = "t1".to_owned();
    loading_row.last_sequence = 11;
    loading_row.expanded = true;
    loading_row.expandable = true;
    loading_row.streaming = true;
    loading_row.activity = Some(ActivityView {
        glyph: ActivityGlyph::Image,
        target: "loading.png".to_owned(),
        path: Some("shots/loading.png".to_owned()),
        failed: false,
        error: None,
        duration: None,
        added_lines: None,
        removed_lines: None,
        details_pending: true,
        details_loading: true,
        details: Vec::new(),
        images: ActivityImageState::Loading,
    });

    let mut failed_row = entry("img-failed", EntryKind::Tool, "Viewed 1 image", "");
    failed_row.parent_id = Some(fold.id.clone());
    failed_row.turn_id = "t1".to_owned();
    failed_row.last_sequence = 12;
    failed_row.expanded = true;
    failed_row.expandable = true;
    failed_row.activity = Some(ActivityView {
        glyph: ActivityGlyph::Image,
        target: "missing.png".to_owned(),
        path: Some("shots/missing.png".to_owned()),
        failed: false,
        error: None,
        duration: None,
        added_lines: None,
        removed_lines: None,
        details_pending: false,
        details_loading: false,
        details: Vec::new(),
        images: ActivityImageState::Failed,
    });

    host.timeline = signal(vec![fold, ready_row, loading_row, failed_row]);
    view()
        .flex_1()
        .flex_col()
        .child(text(move || opened_full_uri.get()).text_size(px(10.0)))
        .child(text(move || retried_row.get()).text_size(px(10.0)))
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn viewed_image_activity_renders_ready_loading_failed_cards_and_opens_full_preview() {
    let mut config = EngineConfig::new(Root::of::<ViewedImageActivityShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(1200.0));
    let mut app = Headless::start(config).unwrap();

    // Ready card renders with aspect-ratio-preserving bounds (2048x1536 -> 240x180).
    app.wait_for("Viewed 1 image").unwrap();
    app.wait_for("id:activity-viewed-image:img-ready:img:0")
        .unwrap();
    let card_layout = app
        .screen()
        .layout("id:activity-viewed-image:img-ready:img:0")
        .unwrap()
        .expect("viewed image card layout");
    assert_eq!(card_layout.bounds.size.width.0.round(), 240.0);
    assert_eq!(card_layout.bounds.size.height.0.round(), 180.0);

    // Loading and failed cards render their states cleanly.
    app.wait_for("id:activity-viewed-image-loading").unwrap();
    app.wait_for("id:activity-viewed-image-failed").unwrap();

    // Tapping failed card invokes explicit retry callback.
    app.press("id:activity-viewed-image-failed").unwrap();
    app.wait_for("retried=img-failed:12").unwrap();

    // Tapping ready thumbnail opens the full-screen preview sheet with full-res URI.
    app.press("id:activity-viewed-image:img-ready:img:0")
        .unwrap();
    app.wait_for("text:file:///cache/full-abc.png").unwrap();
    app.wait_for("Attachment").unwrap();
}

#[component]
fn TimelineSyncingNoticeShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let syncing = signal(true);
    let needs_continue = signal(true);
    host.timeline_syncing = syncing;
    host.needs_continue = needs_continue;
    host.timeline = signal(vec![TimelineEntry {
        id: "cached-user-1".to_owned(),
        kind: EntryKind::User,
        body: "Cached message".to_owned(),
        turn_id: "turn-1".to_owned(),
        last_sequence: 1,
        ..TimelineEntry::default()
    }]);
    view()
        .flex_1()
        .flex_col()
        .child(
            nsh_base::button()
                .test_id("finish-sync")
                .on_press(move || {
                    syncing.set(false);
                    needs_continue.set(false);
                })
                .child(text("Finish sync")),
        )
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn timeline_syncing_shows_loading_notice_and_hides_paused_continue_banner() {
    let mut config = EngineConfig::new(Root::of::<TimelineSyncingNoticeShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
    let mut app = Headless::start(config).unwrap();

    app.wait_for("Cached message").unwrap();
    app.wait_for("id:composer-loading-notice").unwrap();
    app.wait_for("Loading conversation data…").unwrap();
    assert!(
        !app.screen().shows("The last turn was paused."),
        "paused continue banner must stay hidden while syncing cached history"
    );

    app.press("id:finish-sync").unwrap();
    assert!(
        !app.screen().shows("Loading conversation data…"),
        "loading notice must clear once sync completes"
    );
    assert!(
        !app.screen().shows("The last turn was paused."),
        "paused continue banner stays hidden after settled sync"
    );
}

#[component]
fn BackgroundWorkBarShell() -> impl IntoElement {
    let mut host = host_with(None, None);
    let background_tasks = signal(vec![
        session::BackgroundTaskView {
            id: "bg-1".to_owned(),
            label: "Subagent".to_owned(),
            summary: "Explore repository".to_owned(),
            status: session::BackgroundTaskStatus::Started,
            started_at_ms: 1_000,
        },
        session::BackgroundTaskView {
            id: "bg-2".to_owned(),
            label: "Reviewer".to_owned(),
            summary: "Audit diff".to_owned(),
            status: session::BackgroundTaskStatus::Running,
            started_at_ms: 2_000,
        },
    ]);
    // Keep the session Idle and hide plan/goal chrome to prove active
    // background subagents remain visible after `end_turn`.
    host.sessions.update(|sessions| {
        if let Some(first) = sessions.first_mut() {
            first.state = SessionState::Idle;
        }
    });
    host.show_plan_goal = signal(false);
    host.background_tasks = background_tasks;
    view()
        .flex_1()
        .flex_col()
        .child(
            nsh_base::button()
                .test_id("finish-background-work")
                .on_press(move || background_tasks.set(Vec::new()))
                .child(text("Finish background work")),
        )
        .child(view().flex_1().min_h(px(0.0)).child(session::session(host)))
}

#[test]
fn background_work_bar_renders_above_composer_when_idle_and_expands_tasks() {
    let mut config = EngineConfig::new(Root::of::<BackgroundWorkBarShell>());
    config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
    let mut app = Headless::start(config).unwrap();

    app.wait_for("id:mobile-session-background-work-bar")
        .unwrap();
    app.wait_for("Background work · 2").unwrap();
    app.wait_for("Reviewer: Audit diff").unwrap();

    app.press("id:mobile-session-background-work-toggle")
        .unwrap();
    app.wait_for("id:mobile-session-background-work-list")
        .unwrap();
    app.wait_for("Explore repository").unwrap();
    app.wait_for("Audit diff").unwrap();

    app.press("id:finish-background-work").unwrap();
    app.wait_for_gone(
        "id:mobile-session-background-work-bar",
        std::time::Duration::from_secs(3),
    )
    .unwrap();
}
