//! Sidebar tree projection and drag arithmetic for the compact client.
//!
//! The Desktop owns the sidebar organization. This module turns a synced
//! [`SidebarOrganizationView`] into the flat row list the phone renders, using
//! the same shared ordering helpers the Desktop draws from, and works out where
//! a finger drag would drop. Keeping it free of GPUI types keeps the tree and
//! the drop rules under test.

use std::collections::{BTreeMap, BTreeSet};

use nsh_core::storage::Storage;
use serde::{Deserialize, Serialize};
use vibex_core::{AgentSession, AgentSessionState, VibexSessionId, WorkspaceMode};
use vibex_desktop_model::{
    SidebarHierarchyMode, SidebarOrganizationItem, SidebarOrganizationState,
    SidebarOrganizationView, SidebarSessionSort, WorktreeLifecycleDisplayState,
    sidebar_project_items_for_workspace_with_sort, sidebar_root_items,
};

use vibex_backend::WorkspaceSummary;
use vibex_mobile_ui::{
    copy,
    screens::session::{SidebarSessionFilter, SidebarSessionFilters, SidebarSessionSortMode},
    theme,
};

/// Folders may nest, but a runaway parent chain must not build an unbounded
/// row list; the Desktop applies the same ceiling when it renders.
const MAX_FOLDER_DEPTH: usize = 32;

/// Storage key for per-host mobile-local sidebar collapse state.
///
/// Collapse/expand state on mobile is intentionally kept local instead of
/// syncing with the Desktop left sidebar: syncing costs pairing traffic on
/// every tap and makes expanding/collapsing rows laggy on slow links.
const SIDEBAR_COLLAPSE_KEY: &str = "vibex.mobile.sidebar_collapse.v1";

/// Storage key for per-host mobile-local sidebar session sort preference.
const SIDEBAR_SORT_KEY: &str = "vibex.mobile.sidebar_sort.v1";

/// Converts the mobile UI sort choice into the shared desktop-model enum.
pub const fn to_desktop_session_sort(sort: SidebarSessionSortMode) -> SidebarSessionSort {
    match sort {
        SidebarSessionSortMode::Created => SidebarSessionSort::Created,
        SidebarSessionSortMode::Updated => SidebarSessionSort::Updated,
        SidebarSessionSortMode::Title => SidebarSessionSort::Title,
        SidebarSessionSortMode::Manual => SidebarSessionSort::Manual,
    }
}

/// Converts the shared desktop-model sort enum into the mobile UI sort choice.
pub const fn from_desktop_session_sort(sort: SidebarSessionSort) -> SidebarSessionSortMode {
    match sort {
        SidebarSessionSort::Created => SidebarSessionSortMode::Created,
        SidebarSessionSort::Updated => SidebarSessionSortMode::Updated,
        SidebarSessionSort::Title => SidebarSessionSortMode::Title,
        SidebarSessionSort::Manual => SidebarSessionSortMode::Manual,
    }
}

/// Loads the saved local session sort preference for `host_id` from device storage.
pub fn load_sidebar_session_sort_for_host(host_id: &str) -> SidebarSessionSortMode {
    Storage::get_item(SIDEBAR_SORT_KEY)
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, SidebarSessionSort>>(&raw).ok())
        .and_then(|mut map| map.remove(host_id))
        .map(from_desktop_session_sort)
        .unwrap_or_default()
}

/// Saves `host_id`'s local session sort preference to device storage, preserving
/// other paired hosts.
pub fn save_sidebar_session_sort_for_host(host_id: &str, sort: SidebarSessionSortMode) {
    let mut map = Storage::get_item(SIDEBAR_SORT_KEY)
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, SidebarSessionSort>>(&raw).ok())
        .unwrap_or_default();
    map.insert(host_id.to_owned(), to_desktop_session_sort(sort));
    if let Ok(text) = serde_json::to_string(&map) {
        let _ = Storage::set_item(SIDEBAR_SORT_KEY, text);
    }
}

/// Per-host expand/collapse state owned locally by the mobile sidebar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSidebarCollapseState {
    #[serde(default)]
    pub projects: BTreeSet<String>,
    #[serde(default)]
    pub workspaces: BTreeSet<String>,
    #[serde(default)]
    pub folders: BTreeSet<String>,
    #[serde(default)]
    pub groups: BTreeSet<String>,
}

impl LocalSidebarCollapseState {
    /// Loads the saved local collapse state for `host_id` from device storage.
    pub fn load_for_host(host_id: &str) -> Self {
        Storage::get_item(SIDEBAR_COLLAPSE_KEY)
            .and_then(|raw| serde_json::from_str::<BTreeMap<String, Self>>(&raw).ok())
            .and_then(|mut map| map.remove(host_id))
            .unwrap_or_default()
    }

    /// Saves this host's local collapse state to device storage, preserving
    /// other paired hosts.
    pub fn save_for_host(&self, host_id: &str) {
        let mut map = Storage::get_item(SIDEBAR_COLLAPSE_KEY)
            .and_then(|raw| serde_json::from_str::<BTreeMap<String, Self>>(&raw).ok())
            .unwrap_or_default();
        map.insert(host_id.to_owned(), self.clone());
        if let Ok(text) = serde_json::to_string(&map) {
            let _ = Storage::set_item(SIDEBAR_COLLAPSE_KEY, text);
        }
    }

    /// Sets whether a collapsible row is collapsed locally. Returns `true`
    /// when the stored set actually changed.
    pub fn set_collapsed(&mut self, kind: SidebarRowKind, id: &str, collapsed: bool) -> bool {
        let set = match kind {
            SidebarRowKind::Project => &mut self.projects,
            SidebarRowKind::Workspace => &mut self.workspaces,
            SidebarRowKind::Folder => &mut self.folders,
            SidebarRowKind::Group => &mut self.groups,
            SidebarRowKind::EmptyWorkspace | SidebarRowKind::Session => return false,
        };
        if collapsed {
            set.insert(id.to_owned())
        } else {
            set.remove(id)
        }
    }

    /// Replaces `view`'s synced collapse sets with the mobile-local ones so
    /// Desktop left-sidebar expand/collapse never overrides the phone's tree.
    pub fn apply_to_view(&self, view: &mut SidebarOrganizationView) {
        view.collapsed_project_ids = self.projects.clone();
        view.collapsed_workspace_ids = self.workspaces.clone();
        view.organization.collapsed_folder_ids = self.folders.clone();
        view.organization.collapsed_group_ids = self.groups.clone();
    }

    /// Collapses all `project_ids` when any is currently expanded, or expands
    /// all of them when every project is already collapsed. Returns `true`
    /// when the stored state changed.
    pub fn toggle_all_projects(&mut self, project_ids: &[String]) -> bool {
        let collapse = project_ids.iter().any(|id| !self.projects.contains(id));
        let mut changed = false;
        for id in project_ids {
            if collapse {
                changed |= self.projects.insert(id.clone());
            } else {
                changed |= self.projects.remove(id);
            }
        }
        changed
    }

    /// Expands every collapsed ancestor in `ancestors`. Returns `true` when
    /// any ancestor was collapsed and changed.
    pub fn expand_ancestors(&mut self, ancestors: &[(SidebarRowKind, String)]) -> bool {
        let mut changed = false;
        for (kind, id) in ancestors {
            changed |= self.set_collapsed(*kind, id, false);
        }
        changed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarRowKind {
    Folder,
    Project,
    Workspace,
    /// A session group row. Like a folder it collapses, but its children are
    /// the members of a desktop pane layout rather than a directory tree.
    Group,
    /// Presentation-only child for an expanded workspace with nothing visible
    /// beneath it. It must never become a sidebar organization item.
    EmptyWorkspace,
    Session,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SidebarRow {
    pub item: SidebarOrganizationItem,
    pub kind: SidebarRowKind,
    pub depth: usize,
    /// Horizontal offset the Desktop would give this row, in pixels. The
    /// Desktop nests real containers whose padding differs per level, so a
    /// depth multiplier cannot reproduce it; carrying the resolved offset keeps
    /// the two trees aligned column for column.
    pub indent: f32,
    pub label: String,
    /// Scope the row lives in: `None` at the sidebar root, otherwise the
    /// project subtree. A move may not cross scopes.
    pub project_id: Option<String>,
    /// Worktree owner for detailed-hierarchy folders and sessions. Compact
    /// clients keep this alongside the project scope so folder creation can
    /// round-trip without losing its worktree owner.
    pub workspace_id: Option<String>,
    /// Secondary line for a workspace row (usually its branch or compact path).
    pub detail: Option<String>,
    /// Number of direct children represented by the row. Projects use this for
    /// the workspace count badge; workspace rows use it for their session count.
    pub child_count: usize,
    /// Where the managed Worktree this row stands for is, when the Desktop's
    /// git layer says. Only a workspace row carries one.
    pub lifecycle: Option<WorktreeLifecycleDisplayState>,
    pub collapsed: bool,
    pub pinned: bool,
    pub selected: bool,
    pub state: Option<AgentSessionState>,
    pub session_id: Option<VibexSessionId>,
    pub unread: bool,
    pub auto_continue: bool,
    /// Whether automatic continuation is suspended for this session. The
    /// desktop draws a pause mark for it; a phone row that did not carry the
    /// flag read a suspended session as a plainly idle one.
    pub auto_continue_paused: bool,
    /// A session owned by the one above it, shown because that parent is
    /// expanded. It is not an item of the organization: it cannot be moved,
    /// selected, or filed, so the paths that do those things skip it.
    pub delegated_child: bool,
}

impl SidebarRow {
    pub fn id(&self) -> &str {
        if matches!(
            self.kind,
            SidebarRowKind::Workspace | SidebarRowKind::EmptyWorkspace
        ) {
            self.workspace_id.as_deref().unwrap_or_default()
        } else {
            self.item.id()
        }
    }
}

/// A project the phone knows about, with the label the Desktop would show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarProject {
    pub id: String,
    pub label: String,
}

/// A workspace displayed beneath a project in the desktop's detailed sidebar.
/// Workspace rows are presentation-only on mobile: their sessions and folders
/// still use the existing project-scoped organization protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarWorkspace {
    pub id: String,
    pub project_id: String,
    pub label: String,
    pub detail: String,
    pub branch: Option<String>,
    pub mode: WorkspaceMode,
    pub collapsed: bool,
    /// Where the managed Worktree stands, when the Desktop's git layer says.
    /// A phone cannot see git, so this is the only sign that a Worktree is
    /// merging, ready, or stuck.
    pub lifecycle: Option<WorktreeLifecycleDisplayState>,
}

pub struct SidebarRowInput<'a> {
    pub view: &'a SidebarOrganizationView,
    pub projects: &'a [SidebarProject],
    pub workspaces: &'a [SidebarWorkspace],
    pub sessions: &'a [AgentSession],
    pub selected_session_id: Option<&'a VibexSessionId>,
    pub query: &'a str,
}

pub fn folder_batch_ids(
    organization: &SidebarOrganizationState,
    sessions: &[AgentSession],
    folder_id: &str,
) -> Vec<String> {
    let mut projects = BTreeSet::new();
    let mut members = BTreeSet::new();
    for placement in &organization.placements {
        if !placement.parent_folder_id.as_deref().is_some_and(|parent| {
            parent == folder_id || organization.folder_is_descendant_of(parent, folder_id)
        }) {
            continue;
        }
        match &placement.item {
            SidebarOrganizationItem::Folder(_) => {}
            SidebarOrganizationItem::Project(id) => {
                projects.insert(id.as_str());
            }
            SidebarOrganizationItem::Group(id) => {
                if let Some(group) = organization.groups.get(id) {
                    members.extend(group.member_session_ids.iter().map(String::as_str));
                }
            }
            SidebarOrganizationItem::Session(id) => {
                members.insert(id.as_str());
            }
        }
    }
    sessions
        .iter()
        .filter(|session| {
            session.deleted_at_ms.is_none()
                && (members.contains(session.id.as_str())
                    || projects.contains(session.project_id.as_str()))
        })
        .map(|session| session.id.as_str().to_owned())
        .collect()
}

pub fn projects(workspaces: &[WorkspaceSummary], sessions: &[AgentSession]) -> Vec<SidebarProject> {
    let mut seen = BTreeSet::new();
    let mut projects = Vec::new();
    let temporary = || copy::text("Temporary sessions", "临时会话", "暫時工作階段").to_owned();
    for space in workspaces {
        if vibex_core::is_bot_home_root_path(&space.workspace.root_path, None) {
            continue;
        }
        let id = space.project.id.as_str().to_owned();
        if seen.insert(id.clone()) {
            let label = if space.project.is_temporary() {
                temporary()
            } else {
                space.project.name.clone()
            };
            projects.push(SidebarProject { id, label });
        }
    }
    for session in sessions {
        if vibex_core::is_bot_home_root_path(&session.workspace_root, None) {
            continue;
        }
        let id = session.project_id.as_str().to_owned();
        if seen.insert(id.clone()) {
            let label = if vibex_core::workspace::is_temporary_session_root(std::path::Path::new(
                &session.workspace_root,
            )) {
                temporary()
            } else {
                workspace_name(&session.workspace_root).to_owned()
            };
            projects.push(SidebarProject { id, label });
        }
    }
    projects
}

fn workspace_name(path: &str) -> &str {
    let path = path.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

pub fn project_rows(
    view: &SidebarOrganizationView,
    spaces: &[WorkspaceSummary],
    sessions: &[AgentSession],
    active: Option<&VibexSessionId>,
    query: &str,
    filters: SidebarSessionFilters,
    sort: SidebarSessionSort,
) -> Vec<SidebarRow> {
    let visible_spaces: Vec<WorkspaceSummary> = spaces
        .iter()
        .filter(|space| !vibex_core::is_bot_home_root_path(&space.workspace.root_path, None))
        .cloned()
        .collect();
    let visible_sessions: Vec<AgentSession> = sessions
        .iter()
        .filter(|session| {
            !vibex_core::is_bot_home_root_path(&session.workspace_root, None)
                && !view.side_chat_session_ids.contains(session.id.as_str())
        })
        .cloned()
        .collect();
    let projects = projects(&visible_spaces, &visible_sessions);
    let workspaces = visible_spaces
        .iter()
        .map(|space| {
            let id = space.workspace.id.as_str().to_owned();
            SidebarWorkspace {
                project_id: space.project.id.as_str().to_owned(),
                label: workspace_name(&space.workspace.root_path).to_owned(),
                detail: space.workspace.root_path.clone(),
                branch: space.git_branch.clone(),
                mode: space.workspace.mode,
                collapsed: view.collapsed_workspace_ids.contains(&id),
                lifecycle: view.worktree_lifecycle.get(&id).copied(),
                id,
            }
        })
        .collect::<Vec<_>>();
    sidebar_rows_with(
        SidebarRowInput {
            view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &visible_sessions,
            selected_session_id: active,
            query,
        },
        filters,
        sort,
    )
}

/// The groups the desktop would draw in one scope, in its own placement order.
///
/// A group is scoped to a worktree: the project-level list only offers the
/// groups the compact hierarchy shows there, and each worktree card offers its
/// own. Passing them to the shared projection is what makes the phone group
/// rows land in the same order as the desktop's.
fn group_ids_for(
    organization: &vibex_desktop_model::SidebarOrganizationState,
    project_id: &str,
    workspace_id: Option<&str>,
) -> Vec<String> {
    organization
        .groups
        .iter()
        .filter(|(_, group)| {
            group.project_id == project_id
                && match workspace_id {
                    Some(workspace_id) => group.workspace_id == workspace_id,
                    None => true,
                }
        })
        .map(|(id, _)| id.clone())
        .collect()
}

/// Whether a session answers the drawer's query.
///
/// Mirrors the desktop's shared matcher (`session_matches_query`): the Agent id
/// and the session state are searchable too, so typing "claude" or "running"
/// finds what the row is actually showing.
pub fn session_matches_query(session: &AgentSession, query: &str) -> bool {
    query.is_empty()
        || [
            session.title.as_str(),
            session.agent_id.as_str(),
            session.workspace_root.as_str(),
        ]
        .iter()
        .any(|value| value.to_lowercase().contains(query))
        || format!("{:?}", session.state)
            .to_lowercase()
            .contains(query)
}

/// Whether a session was created or received a message on `today` in the local
/// time zone.
fn session_is_today_on_date(session: &AgentSession, today: chrono::NaiveDate) -> bool {
    let activity_at_ms = session.last_message_at_ms.max(session.created_at_ms);
    activity_at_ms > 0
        && chrono::DateTime::<chrono::Utc>::from_timestamp_millis(activity_at_ms)
            .is_some_and(|timestamp| timestamp.with_timezone(&chrono::Local).date_naive() == today)
}

/// Whether a session matches the active filter selection, using the exact same
/// rules as the Desktop left sidebar's `sidebar_session_matches_filter`.
pub fn session_matches_filters(
    session: &AgentSession,
    view: &SidebarOrganizationView,
    filters: SidebarSessionFilters,
) -> bool {
    session_matches_filters_on_date(session, view, filters, chrono::Local::now().date_naive())
}

/// Deterministic variant of [`session_matches_filters`] evaluated against an
/// explicit local calendar day.
pub fn session_matches_filters_on_date(
    session: &AgentSession,
    view: &SidebarOrganizationView,
    filters: SidebarSessionFilters,
    today: chrono::NaiveDate,
) -> bool {
    if !filters.narrowed() {
        return true;
    }
    if filters.contains(SidebarSessionFilter::Today) && !session_is_today_on_date(session, today) {
        return false;
    }
    let posture_filters = filters.without(SidebarSessionFilter::Today);
    if !posture_filters.narrowed() {
        return true;
    }
    let display_state = session.display_state();
    let running = session_working(display_state);
    (posture_filters.contains(SidebarSessionFilter::Running) && running)
        || (posture_filters.contains(SidebarSessionFilter::WaitingForYou)
            && display_state == AgentSessionState::NeedsInput)
        || (posture_filters.contains(SidebarSessionFilter::Unread)
            && !session_state_suppresses_unread(display_state)
            && view.unread_session_ids.contains(session.id.as_str()))
        || (posture_filters.contains(SidebarSessionFilter::Failed)
            && display_state == AgentSessionState::Error)
        || (posture_filters.contains(SidebarSessionFilter::Pinned)
            && view.pinned_session_ids.contains(session.id.as_str()))
}

fn ordered_ids(ids: &[String], preferred: &[String]) -> Vec<String> {
    let positions = preferred
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut ordered = ids.to_vec();
    ordered.sort_by_key(|id| {
        (
            !positions.contains_key(id.as_str()),
            positions.get(id.as_str()).copied().unwrap_or(usize::MAX),
            id.clone(),
        )
    });
    ordered
}

fn ordered_sessions_by<'a>(
    sessions: impl IntoIterator<Item = &'a AgentSession>,
    view: &SidebarOrganizationView,
    sort: SidebarSessionSort,
) -> Vec<&'a AgentSession> {
    // Mirrors `vibex_desktop_model::sort_sidebar_sessions_by`: pinned sessions
    // always stay in their own band above sorted unpinned rows, and `Manual`
    // keeps `session_order` for sessions inactive since
    // `session_order_anchored_at_ms` while surfacing newly active sessions.
    let positions = view
        .session_order
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let manual_position = |session: &AgentSession| -> Option<usize> {
        positions
            .get(session.id.as_str())
            .filter(|_| session.last_message_at_ms < view.session_order_anchored_at_ms)
            .copied()
    };
    let mut sessions = sessions.into_iter().collect::<Vec<_>>();
    sessions.sort_by(|left, right| {
        let pinned_order = (!view.pinned_session_ids.contains(left.id.as_str()))
            .cmp(&!view.pinned_session_ids.contains(right.id.as_str()));
        if pinned_order != std::cmp::Ordering::Equal {
            return pinned_order;
        }
        match sort {
            SidebarSessionSort::Created => right
                .created_at_ms
                .cmp(&left.created_at_ms)
                .then_with(|| left.id.as_str().cmp(right.id.as_str())),
            SidebarSessionSort::Updated => right
                .last_message_at_ms
                .cmp(&left.last_message_at_ms)
                .then_with(|| left.id.as_str().cmp(right.id.as_str())),
            SidebarSessionSort::Title => left
                .title
                .to_lowercase()
                .cmp(&right.title.to_lowercase())
                .then_with(|| left.id.as_str().cmp(right.id.as_str())),
            SidebarSessionSort::Manual => match (manual_position(left), manual_position(right)) {
                (Some(left_position), Some(right_position)) => left_position.cmp(&right_position),
                (Some(_), None) => std::cmp::Ordering::Greater,
                (None, Some(_)) => std::cmp::Ordering::Less,
                (None, None) => right
                    .last_message_at_ms
                    .cmp(&left.last_message_at_ms)
                    .then_with(|| left.id.as_str().cmp(right.id.as_str())),
            },
        }
    });
    sessions
}

fn workspace_status(
    sessions: &[&AgentSession],
    view: &SidebarOrganizationView,
    lifecycle: Option<WorktreeLifecycleDisplayState>,
) -> (Option<AgentSessionState>, bool) {
    // A terminal session's lifecycle state only says its row is open, so the
    // aggregate asks the shared projection — the same answer the member rows
    // paint — before it decides what the Worktree is doing.
    let running = sessions
        .iter()
        .any(|session| session_working(session.display_state()))
        || lifecycle_running(lifecycle);
    let error = sessions
        .iter()
        .any(|session| session.display_state() == AgentSessionState::Error)
        || lifecycle_error(lifecycle);
    let needs_input = sessions
        .iter()
        .any(|session| session.display_state() == AgentSessionState::NeedsInput);
    let unread = !needs_input
        && !error
        && !running
        && sessions.iter().any(|session| {
            !session_state_suppresses_unread(session.display_state())
                && view.unread_session_ids.contains(session.id.as_str())
        });
    // The call to action outranks the spinner: a worktree with both a running
    // session and one waiting on approval reports the approval, exactly as the
    // desktop's aggregate does.
    let state = if needs_input {
        Some(AgentSessionState::NeedsInput)
    } else if error {
        Some(AgentSessionState::Error)
    } else if running {
        Some(AgentSessionState::Running)
    } else if unread {
        // Idle is rendered with the completed/unread treatment by the mobile
        // row; keeping the state typed avoids inventing a second wire enum.
        Some(AgentSessionState::Idle)
    } else {
        None
    };
    (state, unread)
}

/// Detailed hierarchy is useful only when a project has Git-backed workspace
/// identity. Remote workspace summaries expose that identity as a branch; a
/// managed Vibex worktree remains Git-backed even while its branch snapshot is
/// still loading. This mirrors the desktop's per-project fallback instead of
/// applying the global mode to every project indiscriminately.
fn project_uses_detailed_hierarchy(
    hierarchy_mode: SidebarHierarchyMode,
    workspaces: &[&SidebarWorkspace],
) -> bool {
    hierarchy_mode == SidebarHierarchyMode::Detailed
        && workspaces.iter().any(|workspace| {
            workspace.mode == WorkspaceMode::VibexWorktree || workspace.branch.is_some()
        })
}

fn workspace_branch_name(branch: &str) -> &str {
    branch
        .rsplit_once('/')
        .map(|(_, name)| name)
        .filter(|name| !name.is_empty())
        .unwrap_or(branch)
}

struct ProjectionContext<'a> {
    input: &'a SidebarRowInput<'a>,
    organization: &'a SidebarOrganizationState,
    workspaces_by_project: &'a BTreeMap<String, Vec<&'a SidebarWorkspace>>,
    unfiltered_sessions_by_project: &'a BTreeMap<String, Vec<&'a AgentSession>>,
    unfiltered_sessions_by_workspace: &'a BTreeMap<String, Vec<&'a AgentSession>>,
    sessions_by_project: &'a BTreeMap<String, Vec<&'a AgentSession>>,
    sessions_by_workspace: &'a BTreeMap<String, Vec<&'a AgentSession>>,
    query: &'a str,
    filtering: bool,
    sort: SidebarSessionSort,
}

/// Flattens the Desktop's tree into rows using the manual order compatibility
/// default and no posture filter.
#[cfg(test)]
pub fn sidebar_rows(input: SidebarRowInput<'_>) -> Vec<SidebarRow> {
    sidebar_rows_with(
        input,
        SidebarSessionFilters::default(),
        SidebarSessionSort::Manual,
    )
}

/// Flattens the Desktop's tree into rows with the reader's session posture
/// filter and sort mode. A non-empty query expands matching branches; a
/// narrowed posture filter drops sessions that do not match and omits projects,
/// workspaces, folders, and groups with no surviving session, matching Desktop.
pub fn sidebar_rows_with(
    input: SidebarRowInput<'_>,
    filters: SidebarSessionFilters,
    sort: SidebarSessionSort,
) -> Vec<SidebarRow> {
    let query = input.query.trim().to_lowercase();
    let searching = !query.is_empty();
    let filtering = filters.narrowed();
    let today = chrono::Local::now().date_naive();
    let organization = &input.view.organization;

    let mut unfiltered_sessions_by_project = BTreeMap::<String, Vec<&AgentSession>>::new();
    let mut sessions_by_project = BTreeMap::<String, Vec<&AgentSession>>::new();
    for session in input.sessions.iter().filter(|session| {
        session.deleted_at_ms.is_none()
            && !input
                .view
                .side_chat_session_ids
                .contains(session.id.as_str())
    }) {
        unfiltered_sessions_by_project
            .entry(session.project_id.as_str().to_string())
            .or_default()
            .push(session);
        if session_matches_filters_on_date(session, input.view, filters, today) {
            sessions_by_project
                .entry(session.project_id.as_str().to_string())
                .or_default()
                .push(session);
        }
    }

    let mut workspaces_by_project = BTreeMap::<String, Vec<&SidebarWorkspace>>::new();
    for workspace in input.workspaces {
        workspaces_by_project
            .entry(workspace.project_id.clone())
            .or_default()
            .push(workspace);
    }
    let workspace_ids = input
        .workspaces
        .iter()
        .map(|workspace| workspace.id.as_str())
        .collect::<BTreeSet<_>>();
    let mut unfiltered_sessions_by_workspace = BTreeMap::<String, Vec<&AgentSession>>::new();
    let mut sessions_by_workspace = BTreeMap::<String, Vec<&AgentSession>>::new();
    for session in input.sessions.iter().filter(|session| {
        session.deleted_at_ms.is_none()
            && !input
                .view
                .side_chat_session_ids
                .contains(session.id.as_str())
    }) {
        // The workspace id is authoritative, but older sessions can carry an
        // id from a previous desktop snapshot. Match the same project/root
        // identity fallback used by the desktop projection.
        let workspace_id = if workspace_ids.contains(session.workspace_id.as_str()) {
            Some(session.workspace_id.as_str().to_string())
        } else {
            input
                .workspaces
                .iter()
                .find(|workspace| {
                    workspace.project_id == session.project_id.as_str()
                        && workspace.detail == session.workspace_root
                        && workspace.mode == session.workspace_mode
                })
                .map(|workspace| workspace.id.clone())
        };
        if let Some(workspace_id) = workspace_id {
            unfiltered_sessions_by_workspace
                .entry(workspace_id.clone())
                .or_default()
                .push(session);
            if session_matches_filters_on_date(session, input.view, filters, today) {
                sessions_by_workspace
                    .entry(workspace_id)
                    .or_default()
                    .push(session);
            }
        }
    }

    let visible_projects = input
        .projects
        .iter()
        .filter(|project| {
            if filtering
                && sessions_by_project
                    .get(&project.id)
                    .is_none_or(Vec::is_empty)
            {
                return false;
            }
            if !searching {
                return true;
            }
            if project.label.to_lowercase().contains(&query) {
                return true;
            }
            if workspaces_by_project
                .get(&project.id)
                .is_some_and(|workspaces| {
                    workspaces.iter().any(|workspace| {
                        (!filtering
                            || sessions_by_workspace
                                .get(&workspace.id)
                                .is_some_and(|sessions| !sessions.is_empty()))
                            && (workspace.label.to_lowercase().contains(&query)
                                || workspace.detail.to_lowercase().contains(&query)
                                || workspace
                                    .branch
                                    .as_deref()
                                    .is_some_and(|branch| branch.to_lowercase().contains(&query)))
                    })
                })
            {
                return true;
            }
            if organization
                .folders_for_project(&project.id)
                .iter()
                .any(|(_, folder)| folder.name.to_lowercase().contains(&query))
            {
                return true;
            }
            sessions_by_project
                .get(&project.id)
                .is_some_and(|sessions| {
                    sessions
                        .iter()
                        .any(|session| session_matches_query(session, &query))
                })
        })
        .cloned()
        .collect::<Vec<_>>();
    let project_labels = visible_projects
        .iter()
        .map(|project| (project.id.clone(), project.label.clone()))
        .collect::<BTreeMap<_, _>>();
    let project_ids = ordered_ids(
        &visible_projects
            .iter()
            .map(|project| project.id.clone())
            .collect::<Vec<_>>(),
        &input.view.project_order,
    );

    let ctx = ProjectionContext {
        input: &input,
        organization,
        workspaces_by_project: &workspaces_by_project,
        unfiltered_sessions_by_project: &unfiltered_sessions_by_project,
        unfiltered_sessions_by_workspace: &unfiltered_sessions_by_workspace,
        sessions_by_project: &sessions_by_project,
        sessions_by_workspace: &sessions_by_workspace,
        query: &query,
        filtering,
        sort,
    };

    let mut rows = Vec::new();
    push_root_children(&mut rows, &ctx, &project_ids, &project_labels, None, 0, 0.0);
    rows
}

fn push_root_children(
    rows: &mut Vec<SidebarRow>,
    ctx: &ProjectionContext<'_>,
    project_ids: &[String],
    project_labels: &BTreeMap<String, String>,
    parent_folder_id: Option<&str>,
    depth: usize,
    indent: f32,
) {
    if depth > MAX_FOLDER_DEPTH {
        return;
    }
    let root_items = sidebar_root_items(ctx.organization, project_ids, parent_folder_id);
    for item in root_items {
        match item {
            SidebarOrganizationItem::Project(project_id) => {
                let Some(label) = project_labels.get(&project_id) else {
                    continue;
                };
                let project_workspaces = ctx
                    .workspaces_by_project
                    .get(&project_id)
                    .map_or(&[][..], Vec::as_slice);
                let detailed_hierarchy = project_uses_detailed_hierarchy(
                    ctx.input.view.hierarchy_mode,
                    project_workspaces,
                );
                let collapsed = ctx.input.view.collapsed_project_ids.contains(&project_id);
                let selected = ctx.input.selected_session_id.is_some_and(|selected| {
                    ctx.sessions_by_project
                        .get(&project_id)
                        .is_some_and(|sessions| {
                            sessions.iter().any(|session| session.id == *selected)
                        })
                });
                rows.push(SidebarRow {
                    item: SidebarOrganizationItem::Project(project_id.clone()),
                    kind: SidebarRowKind::Project,
                    depth,
                    indent,
                    label: label.clone(),
                    project_id: None,
                    workspace_id: None,
                    detail: None,
                    // The badge reports the project's sessions, not its
                    // Worktrees: the desktop sums its per-workspace summaries,
                    // and Compact only changes where the sessions are rendered.
                    // The list is the unfiltered one, so a search or posture
                    // filter does not move the real total.
                    child_count: ctx
                        .unfiltered_sessions_by_project
                        .get(&project_id)
                        .map_or(0, Vec::len),
                    lifecycle: None,
                    collapsed,
                    pinned: false,
                    selected,
                    state: None,
                    session_id: None,
                    unread: false,
                    auto_continue: false,
                    auto_continue_paused: false,
                    delegated_child: false,
                });
                if collapsed && ctx.query.is_empty() {
                    continue;
                }
                // A project's own column is indented in the compact tree; the
                // detailed tree hands that column to the worktree card instead
                // and keeps its children flush with the project row.
                let child_indent = if !detailed_hierarchy {
                    indent + theme::SIDEBAR_PROJECT_SESSION_INDENT
                } else {
                    indent
                };
                push_project_children(rows, ctx, &project_id, None, depth + 1, child_indent, true);
            }
            SidebarOrganizationItem::Folder(folder_id) => {
                let Some(folder) = ctx.organization.folder(&folder_id) else {
                    continue;
                };
                let collapsed = ctx.organization.collapsed_folder_ids.contains(&folder_id);
                // The children are built before the row is, even while the
                // folder is folded shut: a search or filter reaches inside it,
                // and a heading whose children were never built could not
                // answer for them.
                let mut children = Vec::new();
                push_root_children(
                    &mut children,
                    ctx,
                    project_ids,
                    project_labels,
                    Some(&folder_id),
                    depth + 1,
                    indent + theme::SIDEBAR_FOLDER_CHILD_INDENT,
                );
                // A filter or search that answers nothing inside the folder
                // leaves no empty heading behind.
                if (ctx.filtering && children.is_empty())
                    || (!ctx.query.is_empty()
                        && !folder.name.to_lowercase().contains(ctx.query)
                        && children.is_empty())
                {
                    continue;
                }
                rows.push(SidebarRow {
                    item: SidebarOrganizationItem::Folder(folder_id.clone()),
                    kind: SidebarRowKind::Folder,
                    depth,
                    indent,
                    label: folder.name.clone(),
                    project_id: None,
                    workspace_id: folder.workspace_id.clone(),
                    detail: None,
                    child_count: 0,
                    lifecycle: None,
                    collapsed,
                    pinned: false,
                    selected: false,
                    state: None,
                    session_id: None,
                    unread: false,
                    auto_continue: false,
                    auto_continue_paused: false,
                    delegated_child: false,
                });
                if collapsed && ctx.query.is_empty() {
                    continue;
                }
                rows.extend(children);
            }
            SidebarOrganizationItem::Session(_) | SidebarOrganizationItem::Group(_) => {}
        }
    }
}

fn push_project_children(
    rows: &mut Vec<SidebarRow>,
    ctx: &ProjectionContext<'_>,
    project_id: &str,
    parent_folder_id: Option<&str>,
    depth: usize,
    indent: f32,
    render_workspaces: bool,
) {
    if depth > MAX_FOLDER_DEPTH {
        return;
    }
    let project_sessions = ctx
        .sessions_by_project
        .get(project_id)
        .cloned()
        .unwrap_or_default();
    let project_workspaces = ctx
        .workspaces_by_project
        .get(project_id)
        .map_or(&[][..], Vec::as_slice);
    let detailed_hierarchy =
        project_uses_detailed_hierarchy(ctx.input.view.hierarchy_mode, project_workspaces);
    let compact = !detailed_hierarchy;
    let project_sessions = if compact {
        project_sessions
    } else {
        project_sessions
            .into_iter()
            .filter(|session| {
                !ctx.unfiltered_sessions_by_workspace
                    .values()
                    .any(|sessions| sessions.iter().any(|candidate| candidate.id == session.id))
            })
            .collect::<Vec<_>>()
    };
    let project_sessions = ordered_sessions_by(project_sessions, ctx.input.view, ctx.sort);
    let session_ids = project_sessions
        .iter()
        .filter(|session| session_matches_query(session, ctx.query))
        .map(|session| session.id.as_str().to_string())
        .collect::<Vec<_>>();
    let group_ids = group_ids_for(ctx.organization, project_id, None);
    let project_items = sidebar_project_items_for_workspace_with_sort(
        ctx.organization,
        project_id,
        None,
        true,
        !detailed_hierarchy,
        &session_ids,
        &group_ids,
        &ctx.input.view.pinned_session_ids,
        parent_folder_id,
        ctx.sort,
    );
    for item in project_items {
        match item {
            SidebarOrganizationItem::Session(session_id) => {
                let Some(session) = project_sessions
                    .iter()
                    .find(|session| session.id.as_str() == session_id)
                else {
                    continue;
                };
                rows.push(session_row(ctx.input, project_id, session, depth, indent));
            }
            SidebarOrganizationItem::Folder(folder_id) => {
                let Some(folder) = ctx.organization.folder(&folder_id) else {
                    continue;
                };
                let collapsed = ctx.organization.collapsed_folder_ids.contains(&folder_id);
                // Built before the heading, so a search or filter can answer
                // for what is inside a folded folder.
                let mut children = Vec::new();
                push_project_children(
                    &mut children,
                    ctx,
                    project_id,
                    Some(&folder_id),
                    depth + 1,
                    indent + theme::SIDEBAR_FOLDER_CHILD_INDENT,
                    false,
                );
                if (ctx.filtering && children.is_empty())
                    || (!ctx.query.is_empty()
                        && !folder.name.to_lowercase().contains(ctx.query)
                        && children.is_empty())
                {
                    continue;
                }
                rows.push(SidebarRow {
                    item: SidebarOrganizationItem::Folder(folder_id.clone()),
                    kind: SidebarRowKind::Folder,
                    depth,
                    indent,
                    label: folder.name.clone(),
                    project_id: Some(project_id.to_string()),
                    workspace_id: folder.workspace_id.clone(),
                    detail: None,
                    child_count: 0,
                    lifecycle: None,
                    collapsed,
                    pinned: false,
                    selected: false,
                    state: None,
                    session_id: None,
                    unread: false,
                    auto_continue: false,
                    auto_continue_paused: false,
                    delegated_child: false,
                });
                if collapsed && ctx.query.is_empty() {
                    continue;
                }
                rows.extend(children);
            }
            SidebarOrganizationItem::Group(group_id) => {
                push_group_rows(
                    rows,
                    ctx,
                    project_id,
                    &group_id,
                    &project_sessions,
                    depth,
                    indent,
                );
            }
            SidebarOrganizationItem::Project(_) => {}
        }
    }

    if !render_workspaces || !detailed_hierarchy {
        return;
    }
    let workspace_ids = ctx
        .workspaces_by_project
        .get(project_id)
        .into_iter()
        .flatten()
        .filter(|workspace| {
            if ctx.filtering
                && ctx
                    .sessions_by_workspace
                    .get(&workspace.id)
                    .is_none_or(Vec::is_empty)
            {
                return false;
            }
            ctx.query.is_empty()
                || workspace.label.to_lowercase().contains(ctx.query)
                || workspace.detail.to_lowercase().contains(ctx.query)
                || workspace
                    .branch
                    .as_deref()
                    .is_some_and(|branch| branch.to_lowercase().contains(ctx.query))
                || ctx
                    .sessions_by_workspace
                    .get(&workspace.id)
                    .is_some_and(|sessions| {
                        sessions
                            .iter()
                            .any(|session| session_matches_query(session, ctx.query))
                    })
        })
        .map(|workspace| workspace.id.clone())
        .collect::<Vec<_>>();
    let workspace_ids = ordered_ids(
        &workspace_ids,
        ctx.input
            .view
            .workspace_order
            .get(project_id)
            .map_or(&[], Vec::as_slice),
    );
    for workspace_id in workspace_ids {
        let Some(workspace) = ctx
            .workspaces_by_project
            .get(project_id)
            .into_iter()
            .flatten()
            .find(|workspace| workspace.id == workspace_id)
        else {
            continue;
        };
        let workspace_sessions = ctx
            .sessions_by_workspace
            .get(&workspace.id)
            .cloned()
            .unwrap_or_default();
        let workspace_sessions = ordered_sessions_by(workspace_sessions, ctx.input.view, ctx.sort);
        let unfiltered_workspace_sessions = ctx
            .unfiltered_sessions_by_workspace
            .get(&workspace.id)
            .map_or(&[][..], Vec::as_slice);
        let session_ids = workspace_sessions
            .iter()
            .filter(|session| session_matches_query(session, ctx.query))
            .map(|session| session.id.as_str().to_string())
            .collect::<Vec<_>>();
        let (status_state, status_unread) = workspace_status(
            unfiltered_workspace_sessions,
            ctx.input.view,
            workspace.lifecycle,
        );
        rows.push(SidebarRow {
            // The shared organization protocol intentionally has no workspace
            // item. This placeholder is never sent as a mutation.
            item: SidebarOrganizationItem::Project(workspace.id.clone()),
            kind: SidebarRowKind::Workspace,
            depth,
            indent,
            label: ctx
                .input
                .view
                .worktree_titles
                .get(&workspace.id)
                .cloned()
                .or_else(|| {
                    workspace
                        .branch
                        .as_deref()
                        .map(workspace_branch_name)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| workspace.label.clone()),
            project_id: Some(project_id.to_string()),
            workspace_id: Some(workspace.id.clone()),
            detail: workspace
                .branch
                .clone()
                .or_else(|| Some(workspace.detail.clone())),
            child_count: unfiltered_workspace_sessions.len(),
            collapsed: workspace.collapsed,
            pinned: false,
            selected: ctx.input.selected_session_id.is_some_and(|selected| {
                workspace_sessions
                    .iter()
                    .any(|session| session.id == *selected)
            }),
            lifecycle: workspace.lifecycle,
            state: status_state,
            session_id: None,
            unread: status_unread,
            auto_continue: false,
            auto_continue_paused: false,
            delegated_child: false,
        });
        if workspace.collapsed && ctx.query.is_empty() {
            continue;
        }
        let child_start = rows.len();
        push_workspace_children(
            rows,
            ctx,
            project_id,
            &workspace.id,
            &workspace_sessions,
            &session_ids,
            None,
            depth + 1,
            indent + theme::SIDEBAR_WORKSPACE_SESSION_INDENT,
        );
        if rows.len() == child_start && ctx.query.is_empty() && !ctx.filtering {
            rows.push(empty_workspace_row(
                project_id,
                &workspace.id,
                depth + 1,
                indent + theme::SIDEBAR_WORKSPACE_SESSION_INDENT,
            ));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_workspace_children(
    rows: &mut Vec<SidebarRow>,
    ctx: &ProjectionContext<'_>,
    project_id: &str,
    workspace_id: &str,
    workspace_sessions: &[&AgentSession],
    session_ids: &[String],
    parent_folder_id: Option<&str>,
    depth: usize,
    indent: f32,
) {
    if depth > MAX_FOLDER_DEPTH {
        return;
    }
    let group_ids = group_ids_for(ctx.organization, project_id, Some(workspace_id));
    let workspace_items = sidebar_project_items_for_workspace_with_sort(
        ctx.organization,
        project_id,
        Some(workspace_id),
        false,
        false,
        session_ids,
        &group_ids,
        &ctx.input.view.pinned_session_ids,
        parent_folder_id,
        ctx.sort,
    );
    for item in workspace_items {
        match item {
            SidebarOrganizationItem::Session(session_id) => {
                let Some(session) = workspace_sessions
                    .iter()
                    .find(|session| session.id.as_str() == session_id)
                else {
                    continue;
                };
                rows.push(session_row(ctx.input, project_id, session, depth, indent));
            }
            SidebarOrganizationItem::Folder(folder_id) => {
                let Some(folder) = ctx.organization.folder(&folder_id) else {
                    continue;
                };
                let collapsed = ctx.organization.collapsed_folder_ids.contains(&folder_id);
                // Built before the heading, so a search or filter can answer
                // for what is inside a folded folder.
                let mut children = Vec::new();
                push_workspace_children(
                    &mut children,
                    ctx,
                    project_id,
                    workspace_id,
                    workspace_sessions,
                    session_ids,
                    Some(&folder_id),
                    depth + 1,
                    indent + theme::SIDEBAR_FOLDER_CHILD_INDENT,
                );
                if (ctx.filtering && children.is_empty())
                    || (!ctx.query.is_empty()
                        && !folder.name.to_lowercase().contains(ctx.query)
                        && children.is_empty())
                {
                    continue;
                }
                rows.push(SidebarRow {
                    item: SidebarOrganizationItem::Folder(folder_id.clone()),
                    kind: SidebarRowKind::Folder,
                    depth,
                    indent,
                    label: folder.name.clone(),
                    project_id: Some(project_id.to_string()),
                    workspace_id: Some(workspace_id.to_string()),
                    detail: None,
                    child_count: 0,
                    lifecycle: None,
                    collapsed,
                    pinned: false,
                    selected: false,
                    state: None,
                    session_id: None,
                    unread: false,
                    auto_continue: false,
                    auto_continue_paused: false,
                    delegated_child: false,
                });
                if collapsed && ctx.query.is_empty() {
                    continue;
                }
                rows.extend(children);
            }
            SidebarOrganizationItem::Group(group_id) => {
                push_group_rows(
                    rows,
                    ctx,
                    project_id,
                    &group_id,
                    workspace_sessions,
                    depth,
                    indent,
                );
            }
            SidebarOrganizationItem::Project(_) => {}
        }
    }
}

/// One group row, plus its member sessions while it is expanded.
///
/// The members are the same session rows the rest of the tree draws — the phone
/// never splits a group across panes, so there is nothing else to project.
fn push_group_rows(
    rows: &mut Vec<SidebarRow>,
    ctx: &ProjectionContext<'_>,
    project_id: &str,
    group_id: &str,
    scope_sessions: &[&AgentSession],
    depth: usize,
    indent: f32,
) {
    let Some(group) = ctx.organization.groups.get(group_id) else {
        return;
    };
    let members = group
        .member_session_ids
        .iter()
        .filter_map(|session_id| {
            scope_sessions
                .iter()
                .find(|session| session.id.as_str() == session_id)
                .copied()
        })
        .collect::<Vec<_>>();
    if ctx.filtering && members.is_empty() {
        return;
    }
    let visible = members
        .iter()
        .filter(|session| session_matches_query(session, ctx.query))
        .count();
    if !ctx.query.is_empty() && visible == 0 {
        return;
    }
    let collapsed = ctx.organization.collapsed_group_ids.contains(group_id);
    rows.push(SidebarRow {
        item: SidebarOrganizationItem::Group(group_id.to_string()),
        kind: SidebarRowKind::Group,
        depth,
        indent,
        label: group.name.clone(),
        project_id: Some(project_id.to_string()),
        workspace_id: Some(group.workspace_id.clone()),
        detail: None,
        child_count: members.len(),
        lifecycle: None,
        collapsed,
        pinned: group.pinned,
        selected: ctx
            .input
            .selected_session_id
            .is_some_and(|selected| members.iter().any(|session| session.id == *selected)),
        state: group_status(&members, ctx.input.view),
        session_id: None,
        unread: workspace_status(&members, ctx.input.view, None).1,
        auto_continue: ctx
            .input
            .view
            .auto_continue_group_enabled(group.auto_continue, project_id),
        auto_continue_paused: false,
        delegated_child: false,
    });
    if collapsed && ctx.query.is_empty() {
        return;
    }
    for session in members {
        rows.push(session_row(
            ctx.input,
            project_id,
            session,
            depth + 1,
            indent + theme::SIDEBAR_FOLDER_CHILD_INDENT,
        ));
    }
}

/// The state a group reports: waiting on the user outranks running, exactly as
/// the worktree card's aggregate does.
/// Whether a session is working right now.
///
/// The desktop's per-workspace summary counts a session that is starting up as
/// running along with one that is running, and both draw the same pulse in the
/// list, so a count of what is busy has to include both. The caller passes the
/// state it resolved (the shared [`vibex_core::AgentSession::display_state`]
/// for a terminal session), so the aggregate and the row cannot disagree.
fn session_working(state: AgentSessionState) -> bool {
    matches!(
        state,
        AgentSessionState::Running | AgentSessionState::Initializing
    )
}

fn session_state_suppresses_unread(state: AgentSessionState) -> bool {
    matches!(
        state,
        AgentSessionState::Running
            | AgentSessionState::Initializing
            | AgentSessionState::NeedsInput
            | AgentSessionState::Error
    )
}

/// The state a collapsed session group reports for its members.
///
/// A group stands in for its members exactly the way a worktree does, so both
/// resolve their aggregate through the same rules: the call to action outranks
/// the spinner, and an unread completion is a state a collapsed group has to
/// report because the rows that would have reported it are off screen.
fn group_status(
    members: &[&AgentSession],
    view: &SidebarOrganizationView,
) -> Option<AgentSessionState> {
    // A group is not a Worktree: it has no git layer of its own to report.
    workspace_status(members, view, None).0
}

/// Whether the git layer is working on this Worktree right now.
///
/// The set is the desktop's: a Worktree being reviewed, queued, merged,
/// aborted, archived, restored, or discarded is busy, and its row says so even
/// when none of its sessions are.
fn lifecycle_running(state: Option<WorktreeLifecycleDisplayState>) -> bool {
    matches!(
        state,
        Some(
            WorktreeLifecycleDisplayState::Reviewing
                | WorktreeLifecycleDisplayState::Queued
                | WorktreeLifecycleDisplayState::Merging
                | WorktreeLifecycleDisplayState::Aborting
                | WorktreeLifecycleDisplayState::Archiving
                | WorktreeLifecycleDisplayState::Restoring
                | WorktreeLifecycleDisplayState::Discarding
        )
    )
}

/// Whether the git layer has stopped on something the reader has to settle.
///
/// `Aborting` is in both sets on the desktop — it is work that is running and
/// work that will need the reader if it fails — and the two questions are asked
/// separately, so it is in both here too.
fn lifecycle_error(state: Option<WorktreeLifecycleDisplayState>) -> bool {
    matches!(
        state,
        Some(
            WorktreeLifecycleDisplayState::NeedsResolution
                | WorktreeLifecycleDisplayState::Aborting
                | WorktreeLifecycleDisplayState::Failed
                | WorktreeLifecycleDisplayState::NeedsAttention
        )
    )
}

fn session_row(
    input: &SidebarRowInput<'_>,
    project_id: &str,
    session: &AgentSession,
    depth: usize,
    indent: f32,
) -> SidebarRow {
    let session_id = session.id.as_str().to_string();
    let display_state = session.display_state();
    let selected = input
        .selected_session_id
        .is_some_and(|selected| selected.as_str() == session_id);
    SidebarRow {
        item: SidebarOrganizationItem::Session(session_id.clone()),
        kind: SidebarRowKind::Session,
        depth,
        indent,
        label: session.title.clone(),
        project_id: Some(project_id.to_string()),
        workspace_id: Some(session.workspace_id.as_str().to_string()),
        detail: None,
        child_count: 0,
        lifecycle: None,
        collapsed: false,
        pinned: input.view.pinned_session_ids.contains(&session_id),
        selected,
        // The tree row reports what its Agent is doing; for a terminal session
        // that is the PTY observation, not whether the session row is open.
        state: Some(display_state),
        session_id: Some(session.id.clone()),
        unread: !selected
            && !session_state_suppresses_unread(display_state)
            && input.view.unread_session_ids.contains(session_id.as_str()),
        auto_continue: input
            .view
            .auto_continue_session_enabled(session_id.as_str(), project_id),
        auto_continue_paused: input
            .view
            .auto_continue_paused_session_ids
            .contains(session_id.as_str()),
        delegated_child: false,
    }
}

fn empty_workspace_row(
    project_id: &str,
    workspace_id: &str,
    depth: usize,
    indent: f32,
) -> SidebarRow {
    SidebarRow {
        // Workspaces do not exist in the shared organization item enum. This
        // mirrors the workspace row's local-only placeholder without allowing
        // the empty state to be moved or mutated.
        item: SidebarOrganizationItem::Project(workspace_id.to_string()),
        kind: SidebarRowKind::EmptyWorkspace,
        depth,
        indent,
        label: String::new(),
        project_id: Some(project_id.to_string()),
        workspace_id: Some(workspace_id.to_string()),
        detail: None,
        child_count: 0,
        lifecycle: None,
        collapsed: false,
        pinned: false,
        selected: false,
        state: None,
        session_id: None,
        unread: false,
        auto_continue: false,
        auto_continue_paused: false,
        delegated_child: false,
    }
}

/// Session ids mapped to their project, as the mutation validator expects.
#[cfg(test)]
pub fn session_projects(sessions: &[AgentSession]) -> BTreeMap<String, String> {
    sessions
        .iter()
        .filter(|session| session.deleted_at_ms.is_none())
        .map(|session| {
            (
                session.id.as_str().to_string(),
                session.project_id.as_str().to_string(),
            )
        })
        .collect()
}

/// Where a drag would land if the finger were released now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarDropTarget {
    pub index: usize,
    pub position: SidebarDropPosition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarDropPosition {
    Before,
    After,
    Into,
}

/// The band in the middle of a folder row that means "drop inside" rather than
/// "reorder around". Narrow enough that reordering past a folder stays easy.
const FOLDER_INTO_BAND: f32 = 0.3;

/// Resolves the finger position to a row index. `offset_y` is the list's scroll
/// offset, which GPUI reports as negative once scrolled down.
pub fn row_at_position(pointer_y: f32, list_top: f32, offset_y: f32, row_height: f32) -> f32 {
    (pointer_y - list_top - offset_y) / row_height.max(1.0)
}

/// Turns a fractional row position into a drop target. Dropping onto the
/// dragged row itself is not a move, so those resolve to `None`.
pub fn drop_target(
    rows: &[SidebarRow],
    dragged_index: usize,
    row_position: f32,
) -> Option<SidebarDropTarget> {
    if rows.is_empty() {
        return None;
    }
    let last = rows.len() - 1;
    let clamped = row_position.clamp(0.0, rows.len() as f32 - 0.001);
    let index = (clamped.floor() as usize).min(last);
    let fraction = clamped - index as f32;
    if index == dragged_index {
        return None;
    }
    if rows
        .get(dragged_index)
        .is_some_and(|row| row.kind == SidebarRowKind::EmptyWorkspace)
        || rows[index].kind == SidebarRowKind::EmptyWorkspace
    {
        return None;
    }
    let position = if rows[index].kind == SidebarRowKind::Folder
        && (FOLDER_INTO_BAND..=1.0 - FOLDER_INTO_BAND).contains(&fraction)
    {
        SidebarDropPosition::Into
    } else if fraction >= 0.5 {
        SidebarDropPosition::After
    } else {
        SidebarDropPosition::Before
    };
    Some(SidebarDropTarget { index, position })
}

pub fn move_operation(
    rows: &[SidebarRow],
    index: usize,
    position: f32,
) -> Option<vibex_core::RemoteSidebarOrganizationMutation> {
    use vibex_core::{
        RemoteSidebarDropPosition, RemoteSidebarItemKind, RemoteSidebarItemRef,
        RemoteSidebarOrganizationMutation,
    };
    let target = drop_target(rows, index, position)?;
    let moved = rows.get(index)?;
    let anchor = rows.get(target.index)?;
    if moved.project_id != anchor.project_id || moved.delegated_child || anchor.delegated_child {
        return None;
    }
    let position = match target.position {
        SidebarDropPosition::Before => RemoteSidebarDropPosition::Before,
        SidebarDropPosition::After => RemoteSidebarDropPosition::After,
        SidebarDropPosition::Into => RemoteSidebarDropPosition::Into,
    };
    if moved.kind == SidebarRowKind::Workspace {
        return (anchor.kind == SidebarRowKind::Workspace).then(|| {
            RemoteSidebarOrganizationMutation::MoveWorkspaces {
                project_id: moved.project_id.clone().unwrap_or_default(),
                workspace_ids: vec![moved.id().to_owned()],
                anchor_workspace_id: Some(anchor.id().to_owned()),
                position,
            }
        });
    }
    if anchor.kind == SidebarRowKind::Workspace
        || matches!((&moved.workspace_id, &anchor.workspace_id), (Some(moved), Some(anchor)) if moved != anchor)
        || moved.kind == SidebarRowKind::Folder
            && ancestors_of(rows, target.index).contains(moved.id())
    {
        return None;
    }
    let item_ref = |row: &SidebarRow| {
        let kind = match row.kind {
            SidebarRowKind::Folder => RemoteSidebarItemKind::Folder,
            SidebarRowKind::Group => RemoteSidebarItemKind::Group,
            SidebarRowKind::Project => RemoteSidebarItemKind::Project,
            _ => RemoteSidebarItemKind::Session,
        };
        RemoteSidebarItemRef {
            kind,
            id: row.id().to_owned(),
        }
    };
    Some(RemoteSidebarOrganizationMutation::MoveItems {
        items: vec![item_ref(moved)],
        anchor: Some(item_ref(anchor)),
        position,
        project_id: moved.project_id.clone(),
    })
}

/// Ancestor folder ids of a row, so a folder cannot be dropped into itself.
pub fn ancestors_of(rows: &[SidebarRow], index: usize) -> BTreeSet<String> {
    let mut ancestors = BTreeSet::new();
    let Some(row) = rows.get(index) else {
        return ancestors;
    };
    let mut depth = row.depth;
    for candidate in rows[..index].iter().rev() {
        if candidate.depth < depth {
            depth = candidate.depth;
            if candidate.kind == SidebarRowKind::Folder {
                ancestors.insert(candidate.id().to_string());
            }
        }
    }
    ancestors
}

/// Where a row falls inside the card the Desktop wraps around a worktree and
/// the sessions filed under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarCardEdge {
    /// The worktree row itself, with children below it.
    Top,
    Middle,
    Bottom,
}

/// One row's slice of a worktree card.
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarCard {
    pub workspace_id: String,
    /// Indent of the worktree row that opened the card, so every slice draws
    /// its border down the same column.
    pub indent: f32,
    pub edge: SidebarCardEdge,
}

/// The worktree card each row belongs to. An expanded empty worktree projects a
/// placeholder child so it receives the same card treatment as one with
/// sessions.
pub fn workspace_cards(rows: &[SidebarRow]) -> Vec<Option<SidebarCard>> {
    let mut cards = vec![None; rows.len()];
    for (index, row) in rows.iter().enumerate() {
        if row.kind != SidebarRowKind::Workspace {
            continue;
        }
        let Some(workspace_id) = row.workspace_id.clone() else {
            continue;
        };
        let last_child = rows
            .iter()
            .enumerate()
            .skip(index + 1)
            .take_while(|(_, candidate)| candidate.depth > row.depth)
            .map(|(child_index, _)| child_index)
            .last();
        let Some(last_child) = last_child else {
            continue;
        };
        cards[index] = Some(SidebarCard {
            workspace_id: workspace_id.clone(),
            indent: row.indent,
            edge: SidebarCardEdge::Top,
        });
        for (child_index, card) in cards
            .iter_mut()
            .enumerate()
            .take(last_child + 1)
            .skip(index + 1)
        {
            *card = Some(SidebarCard {
                workspace_id: workspace_id.clone(),
                indent: row.indent,
                edge: if child_index == last_child {
                    SidebarCardEdge::Bottom
                } else {
                    SidebarCardEdge::Middle
                },
            });
        }
    }
    cards
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{AgentId, AgentSessionSafety, ProjectId, WorkspaceId, WorkspaceMode};
    use vibex_desktop_model::SidebarOrganizationView;

    #[test]
    fn a_session_can_move_into_a_project_folder_but_not_another_worktree() {
        let mut session = row(SidebarRowKind::Session, "session", 1);
        session.project_id = Some("project".to_owned());
        session.workspace_id = Some("first".to_owned());
        let mut folder = row(SidebarRowKind::Folder, "folder", 1);
        folder.project_id = session.project_id.clone();
        folder.workspace_id = None;
        let mut rows = vec![session, folder];
        assert!(matches!(
            move_operation(&rows, 0, 1.5),
            Some(vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                position: vibex_core::RemoteSidebarDropPosition::Into,
                ..
            })
        ));
        rows[1].workspace_id = Some("second".to_owned());
        assert!(move_operation(&rows, 0, 1.5).is_none());
    }

    fn session(id: &str, project_id: &str, title: &str) -> AgentSession {
        AgentSession {
            id: VibexSessionId::parse(format!("session_{id}")).expect("valid session id"),
            title: title.to_string(),
            project_id: ProjectId::parse(format!("project_{project_id}")).expect("valid project"),
            workspace_id: WorkspaceId::parse(format!("workspace_{project_id}"))
                .expect("valid workspace id"),
            workspace_root: format!("/tmp/{project_id}"),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("claude").expect("valid agent id"),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 0,
            updated_at_ms: 0,
            last_message_at_ms: 0,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        }
    }

    fn row(kind: SidebarRowKind, id: &str, depth: usize) -> SidebarRow {
        let item = match kind {
            SidebarRowKind::Folder => SidebarOrganizationItem::Folder(id.to_string()),
            SidebarRowKind::Project => SidebarOrganizationItem::Project(id.to_string()),
            SidebarRowKind::Workspace => SidebarOrganizationItem::Project(id.to_string()),
            SidebarRowKind::Group => SidebarOrganizationItem::Group(id.to_string()),
            SidebarRowKind::EmptyWorkspace => SidebarOrganizationItem::Project(id.to_string()),
            SidebarRowKind::Session => SidebarOrganizationItem::Session(id.to_string()),
        };
        SidebarRow {
            item,
            kind,
            depth,
            indent: depth as f32 * theme::SIDEBAR_FOLDER_CHILD_INDENT,
            label: id.to_string(),
            project_id: None,
            workspace_id: None,
            detail: None,
            child_count: 0,
            lifecycle: None,
            collapsed: false,
            pinned: false,
            selected: false,
            state: None,
            session_id: None,
            unread: false,
            auto_continue: false,
            auto_continue_paused: false,
            delegated_child: false,
        }
    }

    /// A Worktree's own git state counts as its own row's state.
    ///
    /// The phone cannot see git, so a Worktree that is merging or stuck would
    /// otherwise look exactly like a quiet one; the desktop folds the same two
    /// sets into the same aggregate.
    #[test]
    fn a_worktrees_git_state_counts_as_its_own() {
        let view = SidebarOrganizationView::default();
        let empty: Vec<&AgentSession> = Vec::new();

        assert_eq!(
            workspace_status(&empty, &view, Some(WorktreeLifecycleDisplayState::Merging)).0,
            Some(AgentSessionState::Running),
            "a merge in flight is work in progress"
        );
        assert_eq!(
            workspace_status(&empty, &view, Some(WorktreeLifecycleDisplayState::Failed)).0,
            Some(AgentSessionState::Error)
        );
        assert_eq!(
            workspace_status(
                &empty,
                &view,
                Some(WorktreeLifecycleDisplayState::NeedsResolution)
            )
            .0,
            Some(AgentSessionState::Error),
            "a conflict is the reader's to settle"
        );
        assert_eq!(
            workspace_status(&empty, &view, Some(WorktreeLifecycleDisplayState::Aborting)).0,
            Some(AgentSessionState::Error),
            "work that is aborting is running work that may need the reader"
        );
        assert_eq!(
            workspace_status(&empty, &view, Some(WorktreeLifecycleDisplayState::Ready)).0,
            None,
            "a Worktree that is merely ready reports nothing on its own"
        );
        assert_eq!(workspace_status(&empty, &view, None).0, None);
    }

    /// A collapsed group reports its members the way a worktree does.
    ///
    /// The rows that would have reported a member's state are off screen once
    /// the group is folded, so the group has to answer for them — including an
    /// unread completion, which the projection used to drop entirely.
    #[test]
    fn a_collapsed_group_reports_the_state_its_members_hide() {
        let idle = session("session-a", "project", "Idle");
        let mut working = session("session-b", "project", "Working");
        working.state = AgentSessionState::Running;
        let mut waiting = session("session-c", "project", "Waiting");
        waiting.state = AgentSessionState::NeedsInput;
        let view = SidebarOrganizationView::default();

        // The call to action outranks the spinner, and a quiet group reports
        // nothing at all rather than a state nobody has to act on.
        assert_eq!(
            group_status(&[&idle, &working, &waiting], &view),
            Some(AgentSessionState::NeedsInput)
        );
        assert_eq!(
            group_status(&[&idle, &working], &view),
            Some(AgentSessionState::Running)
        );
        assert_eq!(group_status(&[&idle], &view), None);

        let unread = SidebarOrganizationView {
            unread_session_ids: [idle.id.as_str().to_string()].into_iter().collect(),
            ..SidebarOrganizationView::default()
        };
        assert_eq!(
            group_status(&[&idle, &working], &unread),
            Some(AgentSessionState::Running),
            "a working member still outranks a completion waiting to be read"
        );
        assert_eq!(
            group_status(&[&idle], &unread),
            Some(AgentSessionState::Idle),
            "a completed group reports the unread completion it hides"
        );

        let stale_working_unread = SidebarOrganizationView {
            unread_session_ids: [working.id.as_str().to_string()].into_iter().collect(),
            ..SidebarOrganizationView::default()
        };
        assert_eq!(
            workspace_status(&[&working], &stale_working_unread, None),
            (Some(AgentSessionState::Running), false),
            "a running session with a stale unread id must not report unread"
        );
    }

    /// A project's badge reports its sessions — the same number the desktop's
    /// project row shows.
    ///
    /// The badge used to count the project's Worktrees, which read as a session
    /// total beside a session list: one Worktree holding three sessions showed
    /// a "1". The number does not follow a search, because the desktop's
    /// summaries do not either.
    #[test]
    fn a_project_reports_its_sessions() {
        let view = SidebarOrganizationView::default();
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let workspaces = vec![SidebarWorkspace {
            id: "workspace_project".to_string(),
            project_id: "project_project".to_string(),
            label: "checkout".to_string(),
            detail: String::new(),
            branch: None,
            mode: WorkspaceMode::CurrentCheckout,
            collapsed: false,
            lifecycle: None,
        }];
        let mut working = session("session-b", "project", "Working");
        working.state = AgentSessionState::Running;
        let mut starting = session("session-c", "project", "Starting");
        starting.state = AgentSessionState::Initializing;
        let sessions = vec![session("session-a", "project", "Hello"), working, starting];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        let project = rows
            .iter()
            .find(|row| row.kind == SidebarRowKind::Project)
            .expect("the project row is listed");
        assert_eq!(
            project.child_count, 3,
            "the badge counts sessions, not the one Worktree that holds them"
        );

        // A search narrows the rows, not the project's summary.
        let searched = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &sessions,
            selected_session_id: None,
            query: "hello",
        });
        let project = searched
            .iter()
            .find(|row| row.kind == SidebarRowKind::Project)
            .expect("the project row survives a matching search");
        assert_eq!(project.child_count, 3);
    }

    #[test]
    fn a_project_with_no_organization_still_renders_its_sessions() {
        let view = SidebarOrganizationView::default();
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let sessions = vec![session("session-a", "project", "Hello")];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &[],
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, SidebarRowKind::Project);
        assert_eq!(rows[1].kind, SidebarRowKind::Session);
        assert_eq!(rows[1].depth, 1);
    }

    #[test]
    fn organization_placement_order_wins_over_global_session_order() {
        let mut view = SidebarOrganizationView {
            session_order: vec![
                "session_c".to_string(),
                "session_a".to_string(),
                "session_b".to_string(),
            ],
            ..SidebarOrganizationView::default()
        };
        view.organization.placements = vec![
            vibex_desktop_model::SidebarOrganizationPlacement {
                item: SidebarOrganizationItem::Session("session_b".to_string()),
                parent_folder_id: None,
            },
            vibex_desktop_model::SidebarOrganizationPlacement {
                item: SidebarOrganizationItem::Session("session_a".to_string()),
                parent_folder_id: None,
            },
        ];
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let sessions = vec![
            session("a", "project", "A"),
            session("b", "project", "B"),
            session("c", "project", "C"),
        ];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &[],
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });

        // Unplaced sessions land above placed items, while placed sessions
        // follow explicit placement order over the global session order.
        assert_eq!(
            rows.iter()
                .filter(|row| row.kind == SidebarRowKind::Session)
                .map(|row| row.id().to_string())
                .collect::<Vec<_>>(),
            vec![
                "session_c".to_string(),
                "session_b".to_string(),
                "session_a".to_string(),
            ]
        );
    }

    #[test]
    fn unplaced_sessions_follow_desktop_new_session_order() {
        let view = SidebarOrganizationView {
            session_order: vec!["session_b".to_string(), "session_a".to_string()],
            session_order_anchored_at_ms: 1,
            ..SidebarOrganizationView::default()
        };
        // The manual band froze b and a at their positions; the unlisted
        // session sorts by recency ahead of the band.
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let sessions = vec![
            session("a", "project", "A"),
            session("b", "project", "B"),
            session("c", "project", "C"),
        ];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &[],
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });

        assert_eq!(
            rows.iter()
                .filter(|row| row.kind == SidebarRowKind::Session)
                .map(|row| row.id().to_string())
                .collect::<Vec<_>>(),
            vec![
                "session_c".to_string(),
                "session_b".to_string(),
                "session_a".to_string(),
            ]
        );
    }

    #[test]
    fn a_collapsed_project_hides_its_sessions_until_a_search_expands_it() {
        let mut view = SidebarOrganizationView::default();
        view.collapsed_project_ids
            .insert("project_project".to_string());
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let sessions = vec![session("session-a", "project", "Hello")];
        let collapsed = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &[],
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        assert_eq!(collapsed.len(), 1);
        let searched = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &[],
            sessions: &sessions,
            selected_session_id: None,
            query: "hello",
        });
        assert_eq!(searched.len(), 2);
    }

    #[test]
    fn detailed_rows_group_sessions_under_their_workspace() {
        let view = SidebarOrganizationView {
            hierarchy_mode: SidebarHierarchyMode::Detailed,
            ..SidebarOrganizationView::default()
        };
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let workspaces = vec![SidebarWorkspace {
            id: "workspace_project".to_string(),
            project_id: "project_project".to_string(),
            label: "project".to_string(),
            detail: "/tmp/project".to_string(),
            branch: Some("feature/mobile-sidebar".to_string()),
            mode: WorkspaceMode::CurrentCheckout,
            collapsed: false,
            lifecycle: None,
        }];
        let sessions = vec![session("session-a", "project", "Hello")];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].child_count, 1);
        assert_eq!(rows[1].kind, SidebarRowKind::Workspace);
        assert_eq!(rows[1].id(), "workspace_project");
        assert_eq!(rows[1].label, "mobile-sidebar");
        assert_eq!(rows[1].detail.as_deref(), Some("feature/mobile-sidebar"));
        assert_eq!(rows[1].child_count, 1);
        assert_eq!(rows[2].kind, SidebarRowKind::Session);
        assert_eq!(rows[2].depth, 2);
    }

    #[test]
    fn an_expanded_empty_worktree_has_a_placeholder_inside_its_card() {
        let view = SidebarOrganizationView {
            hierarchy_mode: SidebarHierarchyMode::Detailed,
            ..SidebarOrganizationView::default()
        };
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let workspaces = vec![SidebarWorkspace {
            id: "workspace_project".to_string(),
            project_id: "project_project".to_string(),
            label: "project".to_string(),
            detail: "/tmp/project".to_string(),
            branch: Some("main".to_string()),
            mode: WorkspaceMode::CurrentCheckout,
            collapsed: false,
            lifecycle: None,
        }];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &[],
            selected_session_id: None,
            query: "",
        });
        assert_eq!(
            rows.iter().map(|row| row.kind).collect::<Vec<_>>(),
            vec![
                SidebarRowKind::Project,
                SidebarRowKind::Workspace,
                SidebarRowKind::EmptyWorkspace,
            ]
        );
        assert_eq!(rows[2].depth, 2);
        assert_eq!(rows[2].indent, theme::SIDEBAR_WORKSPACE_SESSION_INDENT);
        let cards = workspace_cards(&rows);
        assert_eq!(
            cards[1].as_ref().map(|card| card.edge),
            Some(SidebarCardEdge::Top)
        );
        assert_eq!(
            cards[2].as_ref().map(|card| card.edge),
            Some(SidebarCardEdge::Bottom)
        );

        let filtered_rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &[],
            selected_session_id: None,
            query: "main",
        });
        assert_eq!(
            filtered_rows.iter().map(|row| row.kind).collect::<Vec<_>>(),
            vec![SidebarRowKind::Project, SidebarRowKind::Workspace]
        );
    }

    #[test]
    fn detailed_rows_keep_workspace_folders_out_of_the_project_root() {
        let mut view = SidebarOrganizationView {
            hierarchy_mode: SidebarHierarchyMode::Detailed,
            ..SidebarOrganizationView::default()
        };
        assert!(view.organization.create_folder_with_workspace(
            "folder-archive",
            "Auto archive",
            Some("project_project".to_string()),
            Some("workspace_project".to_string()),
            None,
        ));
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let workspaces = vec![SidebarWorkspace {
            id: "workspace_project".to_string(),
            project_id: "project_project".to_string(),
            label: "project".to_string(),
            detail: "/tmp/project".to_string(),
            branch: Some("main".to_string()),
            mode: WorkspaceMode::CurrentCheckout,
            collapsed: false,
            lifecycle: None,
        }];
        let sessions = vec![session("session-a", "project", "Hello")];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });

        assert_eq!(
            rows.iter()
                .map(|row| (row.kind, row.label.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (SidebarRowKind::Project, "vibex"),
                (SidebarRowKind::Workspace, "main"),
                (SidebarRowKind::Session, "Hello"),
                (SidebarRowKind::Folder, "Auto archive"),
            ]
        );
    }

    #[test]
    fn detailed_mode_falls_back_to_compact_for_a_non_git_project() {
        let view = SidebarOrganizationView {
            hierarchy_mode: SidebarHierarchyMode::Detailed,
            ..SidebarOrganizationView::default()
        };
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "plain-folder".to_string(),
        }];
        let workspaces = vec![SidebarWorkspace {
            id: "workspace_project".to_string(),
            project_id: "project_project".to_string(),
            label: "plain-folder".to_string(),
            detail: "/tmp/plain-folder".to_string(),
            branch: None,
            mode: WorkspaceMode::CurrentCheckout,
            collapsed: false,
            lifecycle: None,
        }];
        let sessions = vec![session("session-a", "project", "Hello")];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        assert_eq!(
            rows.iter().map(|row| row.kind).collect::<Vec<_>>(),
            vec![SidebarRowKind::Project, SidebarRowKind::Session]
        );
        assert_eq!(rows[1].indent, theme::SIDEBAR_PROJECT_SESSION_INDENT);
    }

    #[test]
    fn compact_rows_keep_workspace_sessions_at_project_level() {
        let view = SidebarOrganizationView::default();
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let workspaces = vec![SidebarWorkspace {
            id: "workspace_project".to_string(),
            project_id: "project_project".to_string(),
            label: "project".to_string(),
            detail: "/tmp/project".to_string(),
            branch: None,
            mode: WorkspaceMode::CurrentCheckout,
            collapsed: false,
            lifecycle: None,
        }];
        let sessions = vec![session("session-a", "project", "Hello")];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, SidebarRowKind::Project);
        assert_eq!(rows[1].kind, SidebarRowKind::Session);
        assert_eq!(rows[1].depth, 1);
    }

    #[test]
    fn a_project_folder_nests_the_sessions_placed_inside_it() {
        let mut view = SidebarOrganizationView::default();
        assert!(view.organization.create_folder(
            "folder",
            "Archive",
            Some("project_project".to_string()),
            None
        ));
        let sessions = vec![
            session("session-a", "project", "Kept"),
            session("session-b", "project", "Filed"),
        ];
        let projects = session_projects(&sessions);
        view.organization.reconcile(
            &["project_project".to_string()],
            &projects
                .iter()
                .map(|(session_id, project_id)| (session_id.clone(), project_id.clone()))
                .collect::<Vec<_>>(),
        );
        assert!(view.organization.move_many_into(
            &[SidebarOrganizationItem::Session(
                "session_session-b".to_string()
            )],
            "folder",
            &projects,
        ));
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &[SidebarProject {
                id: "project_project".to_string(),
                label: "vibex".to_string(),
            }],
            workspaces: &[],
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        let kinds = rows
            .iter()
            .map(|row| (row.kind, row.id().to_string(), row.depth))
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec![
                (SidebarRowKind::Project, "project_project".to_string(), 0),
                (SidebarRowKind::Session, "session_session-a".to_string(), 1),
                (SidebarRowKind::Folder, "folder".to_string(), 1),
                (SidebarRowKind::Session, "session_session-b".to_string(), 2),
            ]
        );
    }

    #[test]
    fn the_middle_of_a_folder_row_drops_inside_and_the_edges_reorder() {
        let rows = vec![
            row(SidebarRowKind::Session, "dragged", 1),
            row(SidebarRowKind::Folder, "folder", 1),
        ];
        assert_eq!(
            drop_target(&rows, 0, 1.5).map(|target| target.position),
            Some(SidebarDropPosition::Into)
        );
        assert_eq!(
            drop_target(&rows, 0, 1.05).map(|target| target.position),
            Some(SidebarDropPosition::Before)
        );
        assert_eq!(
            drop_target(&rows, 0, 1.95).map(|target| target.position),
            Some(SidebarDropPosition::After)
        );
    }

    #[test]
    fn a_drag_released_over_its_own_row_is_not_a_move() {
        let rows = vec![
            row(SidebarRowKind::Session, "dragged", 1),
            row(SidebarRowKind::Session, "other", 1),
        ];
        assert_eq!(drop_target(&rows, 0, 0.4), None);
        assert!(drop_target(&rows, 0, 1.4).is_some());
    }

    #[test]
    fn a_drop_past_the_last_row_lands_after_it_instead_of_nowhere() {
        let rows = vec![
            row(SidebarRowKind::Session, "dragged", 1),
            row(SidebarRowKind::Session, "other", 1),
        ];
        assert_eq!(
            drop_target(&rows, 0, 9.0),
            Some(SidebarDropTarget {
                index: 1,
                position: SidebarDropPosition::After
            })
        );
    }

    #[test]
    fn a_row_position_follows_the_scroll_offset() {
        assert_eq!(row_at_position(100.0, 20.0, 0.0, 40.0), 2.0);
        assert_eq!(row_at_position(100.0, 20.0, -40.0, 40.0), 3.0);
    }

    #[test]
    fn ancestors_stop_at_the_first_shallower_row_of_each_level() {
        let rows = vec![
            row(SidebarRowKind::Project, "project", 0),
            row(SidebarRowKind::Folder, "outer", 1),
            row(SidebarRowKind::Folder, "inner", 2),
            row(SidebarRowKind::Session, "session", 3),
        ];
        assert_eq!(
            ancestors_of(&rows, 3),
            BTreeSet::from(["inner".to_string(), "outer".to_string()])
        );
    }

    #[test]
    fn a_root_folder_nests_projects_and_survives_a_missing_folder_record() {
        let mut view = SidebarOrganizationView::default();
        assert!(view.organization.create_folder("root", "Work", None, None));
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        view.organization
            .reconcile(&["project_project".to_string()], &[]);
        assert!(view.organization.move_many_into(
            &[SidebarOrganizationItem::Project(
                "project_project".to_string()
            )],
            "root",
            &BTreeMap::new(),
        ));
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &[],
            sessions: &[],
            selected_session_id: None,
            query: "",
        });
        assert_eq!(
            rows.iter()
                .map(|row| (row.kind, row.depth))
                .collect::<Vec<_>>(),
            vec![(SidebarRowKind::Folder, 0), (SidebarRowKind::Project, 1)]
        );

        // A snapshot can name a folder it no longer carries if the desktop
        // pruned it mid-flight. Adopting it must return the project to the root
        // rather than orphan it out of the tree.
        let mut snapshot = view.to_remote();
        snapshot.folders.clear();
        let repaired = SidebarOrganizationView::from_remote(&snapshot);
        let rows = sidebar_rows(SidebarRowInput {
            view: &repaired,
            projects: &projects,
            workspaces: &[],
            sessions: &[],
            selected_session_id: None,
            query: "",
        });
        assert_eq!(
            rows.iter()
                .map(|row| (row.kind, row.depth))
                .collect::<Vec<_>>(),
            vec![(SidebarRowKind::Project, 0)]
        );
    }

    #[test]
    fn a_collapsed_folder_hides_its_children() {
        let mut view = SidebarOrganizationView::default();
        assert!(view.organization.create_folder(
            "folder",
            "Archive",
            Some("project_project".to_string()),
            None
        ));
        let sessions = vec![session("session-a", "project", "Filed")];
        let projects = session_projects(&sessions);
        view.organization.reconcile(
            &["project_project".to_string()],
            &projects
                .iter()
                .map(|(session_id, project_id)| (session_id.clone(), project_id.clone()))
                .collect::<Vec<_>>(),
        );
        assert!(view.organization.move_many_into(
            &[SidebarOrganizationItem::Session(
                "session_session-a".to_string()
            )],
            "folder",
            &projects,
        ));
        view.organization
            .collapsed_folder_ids
            .insert("folder".to_string());
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &[SidebarProject {
                id: "project_project".to_string(),
                label: "vibex".to_string(),
            }],
            workspaces: &[],
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        assert_eq!(
            rows.iter().map(|row| row.kind).collect::<Vec<_>>(),
            vec![SidebarRowKind::Project, SidebarRowKind::Folder]
        );
    }

    #[test]
    fn indents_follow_the_desktop_columns_rather_than_the_row_depth() {
        let mut view = SidebarOrganizationView {
            hierarchy_mode: SidebarHierarchyMode::Detailed,
            ..SidebarOrganizationView::default()
        };
        let projects = vec![SidebarProject {
            id: "project_project".to_string(),
            label: "vibex".to_string(),
        }];
        let workspaces = vec![SidebarWorkspace {
            id: "workspace_project".to_string(),
            project_id: "project_project".to_string(),
            label: "project".to_string(),
            detail: "/tmp/project".to_string(),
            branch: Some("main".to_string()),
            mode: WorkspaceMode::CurrentCheckout,
            collapsed: false,
            lifecycle: None,
        }];
        let sessions = vec![session("session-a", "project", "Hello")];
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        // A worktree keeps the project's own column; only its sessions step in.
        assert_eq!(rows[0].indent, 0.0);
        assert_eq!(rows[1].indent, 0.0);
        assert_eq!(rows[2].indent, theme::SIDEBAR_WORKSPACE_SESSION_INDENT);

        view.hierarchy_mode = SidebarHierarchyMode::Compact;
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &projects,
            workspaces: &workspaces,
            sessions: &sessions,
            selected_session_id: None,
            query: "",
        });
        assert_eq!(rows[1].indent, theme::SIDEBAR_PROJECT_SESSION_INDENT);
    }

    #[test]
    fn a_worktree_card_spans_its_sessions_and_an_empty_placeholder() {
        let mut rows = vec![
            row(SidebarRowKind::Project, "project", 0),
            row(SidebarRowKind::Workspace, "workspace", 1),
            row(SidebarRowKind::Session, "session-a", 2),
            row(SidebarRowKind::Session, "session-b", 2),
            row(SidebarRowKind::Workspace, "empty", 1),
            row(SidebarRowKind::EmptyWorkspace, "empty", 2),
        ];
        rows[1].workspace_id = Some("workspace".to_string());
        rows[4].workspace_id = Some("empty".to_string());
        rows[5].workspace_id = Some("empty".to_string());
        let cards = workspace_cards(&rows);
        assert_eq!(cards[0], None);
        assert_eq!(
            cards[1].as_ref().map(|card| card.edge),
            Some(SidebarCardEdge::Top)
        );
        assert_eq!(
            cards[2].as_ref().map(|card| card.edge),
            Some(SidebarCardEdge::Middle)
        );
        assert_eq!(
            cards[3].as_ref().map(|card| card.edge),
            Some(SidebarCardEdge::Bottom)
        );
        assert_eq!(
            cards[3].as_ref().map(|card| card.workspace_id.as_str()),
            Some("workspace")
        );
        assert_eq!(
            cards[4].as_ref().map(|card| card.edge),
            Some(SidebarCardEdge::Top)
        );
        assert_eq!(
            cards[5].as_ref().map(|card| card.edge),
            Some(SidebarCardEdge::Bottom)
        );
    }

    /// A folder whose name does not answer the query, and that holds nothing
    /// that does, is not a row: a heading in the results says the query found
    /// something inside it, which it did not.
    #[test]
    fn a_folder_nothing_matches_inside_is_not_a_row_when_searching() {
        let mut view = SidebarOrganizationView::default();
        assert!(view.organization.create_folder(
            "folder",
            "v.0.1.10",
            Some("project_project".to_string()),
            None
        ));
        let sessions = vec![
            session("session-a", "project", "Filed"),
            session("session-b", "project", "gpu-pre 与 gpu-fast 对比"),
        ];
        let projects = session_projects(&sessions);
        view.organization.reconcile(
            &["project_project".to_string()],
            &projects
                .iter()
                .map(|(session_id, project_id)| (session_id.clone(), project_id.clone()))
                .collect::<Vec<_>>(),
        );
        assert!(view.organization.move_many_into(
            &[SidebarOrganizationItem::Session(
                "session_session-a".to_string()
            )],
            "folder",
            &projects,
        ));
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &[SidebarProject {
                id: "project_project".to_string(),
                label: "vibex".to_string(),
            }],
            workspaces: &[],
            sessions: &sessions,
            selected_session_id: None,
            query: "gpu",
        });
        let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
        assert!(
            !labels.contains(&"v.0.1.10"),
            "an empty folder heading was left in the results: {labels:?}"
        );
        assert!(
            labels.contains(&"gpu-pre 与 gpu-fast 对比"),
            "the session that answers the query is missing: {labels:?}"
        );
    }

    /// A folder the query names is a row even when nothing inside it matches:
    /// the reader asked for the folder.
    #[test]
    fn a_folder_the_query_names_stays_a_row() {
        let mut view = SidebarOrganizationView::default();
        assert!(view.organization.create_folder(
            "folder",
            "Agent 委托测试",
            Some("project_project".to_string()),
            None
        ));
        let sessions = vec![
            session("session-a", "project", "Filed"),
            session("session-b", "project", "gpu-pre 与 gpu-fast 对比"),
        ];
        let projects = session_projects(&sessions);
        view.organization.reconcile(
            &["project_project".to_string()],
            &projects
                .iter()
                .map(|(session_id, project_id)| (session_id.clone(), project_id.clone()))
                .collect::<Vec<_>>(),
        );
        assert!(view.organization.move_many_into(
            &[SidebarOrganizationItem::Session(
                "session_session-a".to_string()
            )],
            "folder",
            &projects,
        ));
        let rows = sidebar_rows(SidebarRowInput {
            view: &view,
            projects: &[SidebarProject {
                id: "project_project".to_string(),
                label: "vibex".to_string(),
            }],
            workspaces: &[],
            sessions: &sessions,
            selected_session_id: None,
            query: "agent",
        });
        let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
        assert!(
            labels.contains(&"Agent 委托测试"),
            "the folder the query names was dropped: {labels:?}"
        );
    }

    #[test]
    fn an_empty_workspace_placeholder_is_not_a_drag_target() {
        let rows = vec![
            row(SidebarRowKind::Session, "dragged", 1),
            row(SidebarRowKind::EmptyWorkspace, "empty", 1),
        ];
        assert_eq!(drop_target(&rows, 0, 1.5), None);
    }

    #[test]
    fn local_collapse_state_overrides_desktop_snapshot_sets() {
        let mut view = SidebarOrganizationView::default();
        view.collapsed_project_ids.insert("proj-desktop".into());
        view.collapsed_workspace_ids.insert("ws-desktop".into());
        view.organization
            .collapsed_folder_ids
            .insert("folder-desktop".into());
        view.organization
            .collapsed_group_ids
            .insert("group-desktop".into());

        let mut local = LocalSidebarCollapseState::default();
        assert!(local.set_collapsed(SidebarRowKind::Project, "proj-mobile", true));
        assert!(!local.set_collapsed(SidebarRowKind::Project, "proj-mobile", true));
        assert!(local.set_collapsed(SidebarRowKind::Workspace, "ws-mobile", true));
        assert!(local.set_collapsed(SidebarRowKind::Folder, "folder-mobile", true));
        assert!(local.set_collapsed(SidebarRowKind::Group, "group-mobile", true));
        assert!(!local.set_collapsed(SidebarRowKind::Session, "sess-1", true));
        assert!(!local.set_collapsed(SidebarRowKind::EmptyWorkspace, "empty-1", true));

        local.apply_to_view(&mut view);
        assert_eq!(
            view.collapsed_project_ids,
            BTreeSet::from(["proj-mobile".to_owned()])
        );
        assert_eq!(
            view.collapsed_workspace_ids,
            BTreeSet::from(["ws-mobile".to_owned()])
        );
        assert_eq!(
            view.organization.collapsed_folder_ids,
            BTreeSet::from(["folder-mobile".to_owned()])
        );
        assert_eq!(
            view.organization.collapsed_group_ids,
            BTreeSet::from(["group-mobile".to_owned()])
        );
    }

    #[test]
    fn local_collapse_state_toggles_all_projects_and_expands_ancestors() {
        let mut local = LocalSidebarCollapseState::default();
        let projects = vec!["p1".to_owned(), "p2".to_owned()];

        assert!(local.toggle_all_projects(&projects));
        assert_eq!(
            local.projects,
            BTreeSet::from(["p1".to_owned(), "p2".to_owned()])
        );

        assert!(local.toggle_all_projects(&projects));
        assert!(local.projects.is_empty());

        local.set_collapsed(SidebarRowKind::Project, "p1", true);
        local.set_collapsed(SidebarRowKind::Workspace, "w1", true);
        local.set_collapsed(SidebarRowKind::Folder, "f1", true);
        local.set_collapsed(SidebarRowKind::Group, "g1", true);

        let ancestors = vec![
            (SidebarRowKind::Project, "p1".to_owned()),
            (SidebarRowKind::Workspace, "w1".to_owned()),
            (SidebarRowKind::Folder, "f1".to_owned()),
            (SidebarRowKind::Group, "g1".to_owned()),
        ];
        assert!(local.expand_ancestors(&ancestors));
        assert!(local.projects.is_empty());
        assert!(local.workspaces.is_empty());
        assert!(local.folders.is_empty());
        assert!(local.groups.is_empty());
        assert!(!local.expand_ancestors(&ancestors));
    }

    #[test]
    fn sidebar_session_filters_narrow_sessions_and_drop_empty_containers() {
        let mut view = SidebarOrganizationView {
            hierarchy_mode: SidebarHierarchyMode::Detailed,
            ..SidebarOrganizationView::default()
        };
        assert!(
            view.organization
                .create_folder("root-empty", "RootEmpty", None, None,)
        );
        assert!(view.organization.create_folder_with_workspace(
            "folder-empty",
            "EmptyFolder",
            Some("project_alpha".to_owned()),
            Some("workspace_a1".to_owned()),
            None,
        ));
        assert!(view.organization.create_folder_with_workspace(
            "folder-live",
            "LiveFolder",
            Some("project_alpha".to_owned()),
            Some("workspace_a1".to_owned()),
            None,
        ));

        let mut running = session("s-run", "alpha", "Running work");
        running.workspace_id = WorkspaceId::parse("workspace_a1").expect("valid workspace id");
        running.state = AgentSessionState::Initializing;

        let mut waiting = session("s-wait", "alpha", "Needs approval");
        waiting.workspace_id = WorkspaceId::parse("workspace_a1").expect("valid workspace id");
        waiting.state = AgentSessionState::NeedsInput;

        let mut idle = session("s-idle", "alpha", "Idle chat");
        idle.workspace_id = WorkspaceId::parse("workspace_a2").expect("valid workspace id");
        idle.state = AgentSessionState::Idle;

        let mut failed = session("s-fail", "alpha", "Failed task");
        failed.workspace_id = WorkspaceId::parse("workspace_a1").expect("valid workspace id");
        failed.state = AgentSessionState::Error;

        let mut unread = session("s-unread", "beta", "Unread summary");
        unread.workspace_id = WorkspaceId::parse("workspace_b1").expect("valid workspace id");
        unread.state = AgentSessionState::Idle;

        let mut pinned = session("s-pin", "beta", "Pinned notes");
        pinned.workspace_id = WorkspaceId::parse("workspace_b1").expect("valid workspace id");
        pinned.state = AgentSessionState::Idle;

        view.unread_session_ids
            .insert(unread.id.as_str().to_owned());
        view.pinned_session_ids
            .insert(pinned.id.as_str().to_owned());

        let sessions = vec![running, waiting, idle, failed, unread, pinned];
        let project_map = session_projects(&sessions);
        view.organization.reconcile(
            &["project_alpha".to_owned(), "project_beta".to_owned()],
            &project_map
                .iter()
                .map(|(sid, pid)| (sid.clone(), pid.clone()))
                .collect::<Vec<_>>(),
        );
        assert!(view.organization.move_many_into(
            &[SidebarOrganizationItem::Project("project_beta".to_owned())],
            "root-empty",
            &project_map,
        ));
        assert!(view.organization.move_many_into(
            &[SidebarOrganizationItem::Session("session_s-run".to_owned())],
            "folder-live",
            &project_map,
        ));

        let projects = vec![
            SidebarProject {
                id: "project_alpha".to_owned(),
                label: "Alpha".to_owned(),
            },
            SidebarProject {
                id: "project_beta".to_owned(),
                label: "Beta".to_owned(),
            },
        ];
        let workspaces = vec![
            SidebarWorkspace {
                id: "workspace_a1".to_owned(),
                project_id: "project_alpha".to_owned(),
                label: "main".to_owned(),
                detail: "/tmp/alpha".to_owned(),
                branch: Some("main".to_owned()),
                mode: WorkspaceMode::CurrentCheckout,
                collapsed: false,
                lifecycle: None,
            },
            SidebarWorkspace {
                id: "workspace_a2".to_owned(),
                project_id: "project_alpha".to_owned(),
                label: "feat".to_owned(),
                detail: "/tmp/alpha-feat".to_owned(),
                branch: Some("feat".to_owned()),
                mode: WorkspaceMode::VibexWorktree,
                collapsed: false,
                lifecycle: None,
            },
            SidebarWorkspace {
                id: "workspace_b1".to_owned(),
                project_id: "project_beta".to_owned(),
                label: "main".to_owned(),
                detail: "/tmp/beta".to_owned(),
                branch: Some("main".to_owned()),
                mode: WorkspaceMode::CurrentCheckout,
                collapsed: false,
                lifecycle: None,
            },
        ];

        // Running (includes Initializing): drops Beta, drops RootEmpty, drops workspace_a2, drops EmptyFolder.
        let mut filters = SidebarSessionFilters::default();
        filters.toggle(SidebarSessionFilter::Running, true);
        let rows = sidebar_rows_with(
            SidebarRowInput {
                view: &view,
                projects: &projects,
                workspaces: &workspaces,
                sessions: &sessions,
                selected_session_id: None,
                query: "",
            },
            filters,
            SidebarSessionSort::Created,
        );
        let ids: Vec<(&str, SidebarRowKind)> =
            rows.iter().map(|row| (row.id(), row.kind)).collect();
        assert!(ids.contains(&("project_alpha", SidebarRowKind::Project)));
        assert!(!ids.contains(&("project_beta", SidebarRowKind::Project)));
        assert!(!ids.contains(&("root-empty", SidebarRowKind::Folder)));
        assert!(ids.contains(&("workspace_a1", SidebarRowKind::Workspace)));
        assert!(!ids.contains(&("workspace_a2", SidebarRowKind::Workspace)));
        assert!(ids.contains(&("folder-live", SidebarRowKind::Folder)));
        assert!(!ids.contains(&("folder-empty", SidebarRowKind::Folder)));
        assert!(ids.contains(&("session_s-run", SidebarRowKind::Session)));
        assert!(!ids.contains(&("session_s-wait", SidebarRowKind::Session)));
        // Surviving project keeps its real unfiltered child_count (4 sessions in Alpha).
        let alpha = rows
            .iter()
            .find(|row| row.id() == "project_alpha")
            .expect("alpha row");
        assert_eq!(alpha.child_count, 4);

        // Union: Running + Pinned brings back Beta (and RootEmpty) plus both matching sessions.
        filters.toggle(SidebarSessionFilter::Pinned, true);
        let union_rows = sidebar_rows_with(
            SidebarRowInput {
                view: &view,
                projects: &projects,
                workspaces: &workspaces,
                sessions: &sessions,
                selected_session_id: None,
                query: "",
            },
            filters,
            SidebarSessionSort::Created,
        );
        let union_ids: Vec<(&str, SidebarRowKind)> =
            union_rows.iter().map(|row| (row.id(), row.kind)).collect();
        assert!(union_ids.contains(&("root-empty", SidebarRowKind::Folder)));
        assert!(union_ids.contains(&("project_beta", SidebarRowKind::Project)));
        let session_ids: Vec<&str> = union_rows
            .iter()
            .filter(|row| row.kind == SidebarRowKind::Session)
            .map(SidebarRow::id)
            .collect();
        assert_eq!(session_ids, vec!["session_s-pin", "session_s-run"]);

        // WaitingForYou, Unread, Failed individually.
        for (posture, expected) in [
            (SidebarSessionFilter::WaitingForYou, "session_s-wait"),
            (SidebarSessionFilter::Unread, "session_s-unread"),
            (SidebarSessionFilter::Failed, "session_s-fail"),
        ] {
            let mut single = SidebarSessionFilters::default();
            single.toggle(posture, true);
            let rows = sidebar_rows_with(
                SidebarRowInput {
                    view: &view,
                    projects: &projects,
                    workspaces: &workspaces,
                    sessions: &sessions,
                    selected_session_id: None,
                    query: "",
                },
                single,
                SidebarSessionSort::Created,
            );
            let matched: Vec<&str> = rows
                .iter()
                .filter(|row| row.kind == SidebarRowKind::Session)
                .map(SidebarRow::id)
                .collect();
            assert_eq!(matched, vec![expected], "posture {posture:?}");
        }
    }

    #[test]
    fn sidebar_today_filter_keeps_only_todays_sessions_and_intersects_postures() {
        let now = chrono::Local::now();
        let today = now.date_naive();
        let today_ms = now.timestamp_millis();
        let yesterday_ms = (now - chrono::Duration::days(1)).timestamp_millis();

        let view = SidebarOrganizationView::default();

        let mut created_today = session("created-today", "alpha", "Created today");
        created_today.created_at_ms = today_ms;
        created_today.last_message_at_ms = 0;
        created_today.state = AgentSessionState::Idle;

        let mut active_today = session("active-today", "alpha", "Active today");
        active_today.created_at_ms = yesterday_ms;
        active_today.last_message_at_ms = today_ms;
        active_today.state = AgentSessionState::Running;

        let mut failed_today = session("failed-today", "alpha", "Failed today");
        failed_today.created_at_ms = today_ms;
        failed_today.last_message_at_ms = today_ms;
        failed_today.state = AgentSessionState::Error;

        let mut running_yesterday = session("running-yesterday", "beta", "Running yesterday");
        running_yesterday.created_at_ms = yesterday_ms;
        running_yesterday.last_message_at_ms = yesterday_ms;
        // Metadata updates alone do not turn an old session into today's session.
        running_yesterday.updated_at_ms = today_ms;
        running_yesterday.state = AgentSessionState::Running;

        let mut unset_timestamp = session("unset", "beta", "Unset");
        unset_timestamp.created_at_ms = 0;
        unset_timestamp.last_message_at_ms = 0;

        let mut today_only = SidebarSessionFilters::default();
        today_only.toggle(SidebarSessionFilter::Today, true);
        assert!(session_matches_filters_on_date(
            &created_today,
            &view,
            today_only,
            today
        ));
        assert!(session_matches_filters_on_date(
            &active_today,
            &view,
            today_only,
            today
        ));
        assert!(session_matches_filters_on_date(
            &failed_today,
            &view,
            today_only,
            today
        ));
        assert!(!session_matches_filters_on_date(
            &running_yesterday,
            &view,
            today_only,
            today
        ));
        assert!(!session_matches_filters_on_date(
            &unset_timestamp,
            &view,
            today_only,
            today
        ));

        // Today intersects with checked posture filters (which remain a union among themselves).
        let mut today_and_running_or_failed = today_only;
        today_and_running_or_failed.toggle(SidebarSessionFilter::Running, true);
        today_and_running_or_failed.toggle(SidebarSessionFilter::Failed, true);
        assert!(!session_matches_filters_on_date(
            &created_today,
            &view,
            today_and_running_or_failed,
            today
        ));
        assert!(session_matches_filters_on_date(
            &active_today,
            &view,
            today_and_running_or_failed,
            today
        ));
        assert!(session_matches_filters_on_date(
            &failed_today,
            &view,
            today_and_running_or_failed,
            today
        ));
        assert!(!session_matches_filters_on_date(
            &running_yesterday,
            &view,
            today_and_running_or_failed,
            today
        ));

        // Projects with only older sessions are pruned when Today is selected.
        let sessions = vec![
            created_today,
            active_today,
            failed_today,
            running_yesterday,
            unset_timestamp,
        ];
        let projects = vec![
            SidebarProject {
                id: "project_alpha".to_owned(),
                label: "Alpha".to_owned(),
            },
            SidebarProject {
                id: "project_beta".to_owned(),
                label: "Beta".to_owned(),
            },
        ];
        let rows = sidebar_rows_with(
            SidebarRowInput {
                view: &view,
                projects: &projects,
                workspaces: &[],
                sessions: &sessions,
                selected_session_id: None,
                query: "",
            },
            today_only,
            SidebarSessionSort::Created,
        );
        let project_ids: Vec<&str> = rows
            .iter()
            .filter(|row| row.kind == SidebarRowKind::Project)
            .map(SidebarRow::id)
            .collect();
        assert_eq!(project_ids, vec!["project_alpha"]);
        let session_ids: Vec<&str> = rows
            .iter()
            .filter(|row| row.kind == SidebarRowKind::Session)
            .map(SidebarRow::id)
            .collect();
        assert_eq!(session_ids.len(), 3);
        assert!(session_ids.contains(&"session_created-today"));
        assert!(session_ids.contains(&"session_active-today"));
        assert!(session_ids.contains(&"session_failed-today"));
    }

    #[test]
    fn sidebar_session_sort_orders_unpinned_below_pins_and_keeps_containers() {
        let mut view = SidebarOrganizationView {
            project_order: vec!["project_p2".to_owned(), "project_p1".to_owned()],
            session_order: vec![
                "session_b".to_owned(),
                "session_c".to_owned(),
                "session_a".to_owned(),
            ],
            session_order_anchored_at_ms: 10_000,
            ..SidebarOrganizationView::default()
        };
        view.pinned_session_ids.insert("session_pin".to_owned());

        let mut pinned = session("pin", "p1", "Zebra pinned");
        pinned.created_at_ms = 100;
        pinned.last_message_at_ms = 100;

        let mut a = session("a", "p1", "Bravo");
        a.created_at_ms = 300;
        a.last_message_at_ms = 500;

        let mut b = session("b", "p1", "alpha");
        b.created_at_ms = 200;
        b.last_message_at_ms = 900;

        let mut c = session("c", "p1", "Charlie");
        c.created_at_ms = 400;
        c.last_message_at_ms = 200;

        let p2_sess = session("p2-s", "p2", "Other");
        let sessions = vec![pinned, a, b, c, p2_sess];
        let projects = vec![
            SidebarProject {
                id: "project_p1".to_owned(),
                label: "P1".to_owned(),
            },
            SidebarProject {
                id: "project_p2".to_owned(),
                label: "P2".to_owned(),
            },
        ];

        let run = |sort| {
            let rows = sidebar_rows_with(
                SidebarRowInput {
                    view: &view,
                    projects: &projects,
                    workspaces: &[],
                    sessions: &sessions,
                    selected_session_id: None,
                    query: "",
                },
                SidebarSessionFilters::default(),
                sort,
            );
            // Project order stays untouched regardless of session sort.
            let project_ids: Vec<&str> = rows
                .iter()
                .filter(|row| row.kind == SidebarRowKind::Project)
                .map(SidebarRow::id)
                .collect();
            assert_eq!(project_ids, vec!["project_p2", "project_p1"]);

            rows.into_iter()
                .filter(|row| {
                    row.kind == SidebarRowKind::Session
                        && row.project_id.as_deref() == Some("project_p1")
                })
                .map(|row| row.id().to_owned())
                .collect::<Vec<_>>()
        };

        assert_eq!(
            run(SidebarSessionSort::Created),
            vec!["session_pin", "session_c", "session_a", "session_b"]
        );
        assert_eq!(
            run(SidebarSessionSort::Updated),
            vec!["session_pin", "session_b", "session_a", "session_c"]
        );
        assert_eq!(
            run(SidebarSessionSort::Title),
            vec!["session_pin", "session_b", "session_a", "session_c"]
        );
        assert_eq!(
            run(SidebarSessionSort::Manual),
            vec!["session_pin", "session_b", "session_c", "session_a"]
        );
    }

    #[nsh_core::prelude::component]
    fn SidebarSortStorageProbe() -> impl nsh_core::prelude::IntoElement {
        let host_a = format!("host-sort-a-{}", VibexSessionId::new());
        let host_b = format!("host-sort-b-{}", VibexSessionId::new());
        assert_eq!(
            load_sidebar_session_sort_for_host(&host_a),
            SidebarSessionSortMode::Created
        );
        save_sidebar_session_sort_for_host(&host_a, SidebarSessionSortMode::Title);
        save_sidebar_session_sort_for_host(&host_b, SidebarSessionSortMode::Manual);
        assert_eq!(
            load_sidebar_session_sort_for_host(&host_a),
            SidebarSessionSortMode::Title
        );
        assert_eq!(
            load_sidebar_session_sort_for_host(&host_b),
            SidebarSessionSortMode::Manual
        );
        nsh_core::prelude::text("sidebar-sort-storage-ok")
    }

    #[test]
    fn sidebar_session_sort_persists_per_host() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut config =
            nsh_engine::EngineConfig::new(nsh_engine::Root::of::<SidebarSortStorageProbe>());
        config.data_dir = Some(dir.path().to_path_buf());
        let mut app = nsh_testing::Headless::start(config).unwrap();
        app.wait_for("sidebar-sort-storage-ok").unwrap();
    }

    #[test]
    fn bot_home_workspaces_and_sessions_are_excluded_from_projects_and_rows() {
        let bot_project_id = vibex_core::ProjectId::new();
        let bot_ws_id = vibex_core::WorkspaceId::new();
        let bot_space = WorkspaceSummary {
            project: vibex_core::ProjectRecord {
                id: bot_project_id.clone(),
                name: "Nova".to_owned(),
                root_path: "/home/user/.vibex/bots/nova/home".to_owned(),
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            workspace: vibex_core::WorkspaceRecord {
                id: bot_ws_id,
                project_id: bot_project_id.clone(),
                root_path: "/home/user/.vibex/bots/nova/home".to_owned(),
                mode: WorkspaceMode::CurrentCheckout,
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            git_branch: None,
        };
        let human_project_id = vibex_core::ProjectId::new();
        let human_ws_id = vibex_core::WorkspaceId::new();
        let human_space = WorkspaceSummary {
            project: vibex_core::ProjectRecord {
                id: human_project_id.clone(),
                name: "vibex".to_owned(),
                root_path: "/repo/vibex".to_owned(),
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            workspace: vibex_core::WorkspaceRecord {
                id: human_ws_id,
                project_id: human_project_id.clone(),
                root_path: "/repo/vibex".to_owned(),
                mode: WorkspaceMode::CurrentCheckout,
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            git_branch: Some("main".to_owned()),
        };

        let mut bot_session = session("bot", "bot", "Nova home");
        bot_session.project_id = bot_project_id.clone();
        bot_session.workspace_id = bot_space.workspace.id.clone();
        bot_session.workspace_root = "/home/user/.vibex/bots/nova/home".to_owned();
        let mut human_session = session("human", "human", "Fix bug");
        human_session.project_id = human_project_id.clone();
        human_session.workspace_id = human_space.workspace.id.clone();
        human_session.workspace_root = "/repo/vibex".to_owned();

        let spaces = vec![bot_space, human_space];
        let sessions = vec![bot_session, human_session];

        let projs = projects(&spaces, &sessions);
        assert_eq!(projs.len(), 1);
        assert_eq!(projs[0].id, human_project_id.as_str());

        let rows = project_rows(
            &SidebarOrganizationView::default(),
            &spaces,
            &sessions,
            None,
            "",
            SidebarSessionFilters::default(),
            SidebarSessionSort::Created,
        );
        assert!(rows.iter().all(|row| row.id() != "session_bot"));
        assert!(rows.iter().all(|row| row.id() != bot_project_id.as_str()));
        assert!(rows.iter().any(|row| row.id() == "session_human"));
    }

    #[test]
    fn side_chat_sessions_are_hidden_from_mobile_left_screen_rows() {
        let project_id = vibex_core::ProjectId::new();
        let ws_id = vibex_core::WorkspaceId::new();
        let space = WorkspaceSummary {
            project: vibex_core::ProjectRecord {
                id: project_id.clone(),
                name: "vibex".to_owned(),
                root_path: "/repo/vibex".to_owned(),
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            workspace: vibex_core::WorkspaceRecord {
                id: ws_id.clone(),
                project_id: project_id.clone(),
                root_path: "/repo/vibex".to_owned(),
                mode: WorkspaceMode::CurrentCheckout,
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            git_branch: Some("main".to_owned()),
        };

        let mut main = session("main", "main", "Main chat");
        main.project_id = project_id.clone();
        main.workspace_id = ws_id.clone();
        main.workspace_root = "/repo/vibex".to_owned();

        let mut side = session("side", "side", "侧聊");
        side.project_id = project_id.clone();
        side.workspace_id = ws_id.clone();
        side.workspace_root = "/repo/vibex".to_owned();

        let mut view = SidebarOrganizationView::default();
        view.side_chat_session_ids
            .insert(side.id.as_str().to_owned());

        let rows = project_rows(
            &view,
            &[space],
            &[main.clone(), side.clone()],
            None,
            "",
            SidebarSessionFilters::default(),
            SidebarSessionSort::Created,
        );
        assert!(
            rows.iter().any(|row| row.id() == main.id.as_str()),
            "main conversation should stay visible on mobile left screen"
        );
        assert!(
            rows.iter().all(|row| row.id() != side.id.as_str()),
            "side chat belongs to its parent chat and must not appear on mobile left screen"
        );
        let project_row = rows
            .iter()
            .find(|row| row.kind == SidebarRowKind::Project && row.id() == project_id.as_str())
            .expect("project row should be present");
        assert_eq!(project_row.child_count, 1);
    }
}
