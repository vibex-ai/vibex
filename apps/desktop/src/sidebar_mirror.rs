//! L1 lightweight sidebar mirror registry and debounced offline cache.
//!
//! Each online remote runtime in `RuntimeConnectionPool` maintains a compact
//! [`RuntimeSidebarMirror`] populated solely from L1 summary calls
//! (`list_workspaces`, `list_sessions(false)`, `sidebar_organization`), never
//! fetching message timelines, diffs, PTY streams, or heavy approval payloads.
//!
//! Before persisting to `<home_dir>/desktop/remote-sidebar-cache.json`, all
//! rapidly-churning transient fields (`running`, `needs_attention`, `is_live`)
//! are stripped so streaming output never causes disk write storms.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::Task;
use serde::{Deserialize, Serialize};
use vibex_backend::{BackendFacade, BackendResult};
use vibex_core::{
    AgentId, AgentSession, AgentSessionSafety, AgentSessionState, BotAvatar, BotHomeSessionSummary,
    BotId, BotManagedSessionOrigin, BotManagedSessionState, BotManagedSessionSummary,
    BotRoomRecord, BotStatusSnapshot, ProjectId, ProjectRecord, RemoteSidebarOrganizationSnapshot,
    SessionToolSettings, VibexSessionId, WorkspaceId, WorkspaceMode, WorkspaceRecord,
};
use vibex_desktop_model::WorkspaceContextProjection;

pub const SIDEBAR_CACHE_SCHEMA_VERSION: u32 = 1;
pub const SIDEBAR_CACHE_SUBDIR: &str = "desktop";
pub const SIDEBAR_CACHE_FILE_NAME: &str = "remote-sidebar-cache.json";
pub const MAX_CACHED_SESSIONS_PER_RUNTIME: usize = 200;
pub const MAX_CACHE_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const CACHE_FLUSH_DEBOUNCE: Duration = Duration::from_millis(2000);

pub type SidebarMirrorProjectionInputs = (
    Vec<(ProjectRecord, WorkspaceRecord)>,
    Vec<AgentSession>,
    BTreeMap<String, WorkspaceContextProjection>,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarProjectMirror {
    pub id: ProjectId,
    pub name: String,
    pub root_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarWorkspaceMirror {
    pub id: WorkspaceId,
    pub project_id: ProjectId,
    pub root_path: String,
    pub branch: Option<String>,
    pub is_worktree: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarSessionMirror {
    pub id: VibexSessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub title: String,
    pub agent_id: String,
    pub state: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at_ms: Option<i64>,
    #[serde(default)]
    pub needs_attention: bool,
    #[serde(default)]
    pub is_running: bool,
}

impl SidebarSessionMirror {
    pub fn from_session(session: &AgentSession) -> Self {
        let display_state = session.display_state();
        let is_running = matches!(
            display_state,
            AgentSessionState::Initializing | AgentSessionState::Running
        );
        let needs_attention = matches!(
            display_state,
            AgentSessionState::NeedsInput | AgentSessionState::Error
        );
        let state = match display_state {
            AgentSessionState::Initializing => "initializing",
            AgentSessionState::Idle => "idle",
            AgentSessionState::Running => "running",
            AgentSessionState::NeedsInput => "needs_input",
            AgentSessionState::Error => "error",
            AgentSessionState::Closed => "closed",
            AgentSessionState::Archived => "archived",
        }
        .to_string();
        Self {
            id: session.id.clone(),
            workspace_id: session.workspace_id.clone(),
            project_id: session.project_id.clone(),
            title: session.title.clone(),
            agent_id: session.agent_id.as_str().to_string(),
            state,
            created_at_ms: session.created_at_ms,
            updated_at_ms: session.updated_at_ms,
            last_message_at_ms: Some(session.last_message_at_ms),
            archived_at_ms: session.archived_at_ms,
            deleted_at_ms: session.deleted_at_ms,
            needs_attention,
            is_running,
        }
    }

    pub fn is_visible_on_sidebar(&self) -> bool {
        self.deleted_at_ms.is_none() && self.archived_at_ms.is_none()
    }

    fn stripped_for_cache(&self) -> Self {
        let stable_state = match self.state.as_str() {
            "error" | "closed" | "archived" => self.state.clone(),
            _ => "idle".to_string(),
        };
        Self {
            id: self.id.clone(),
            workspace_id: self.workspace_id.clone(),
            project_id: self.project_id.clone(),
            title: self.title.clone(),
            agent_id: self.agent_id.clone(),
            state: stable_state,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            last_message_at_ms: self.last_message_at_ms,
            archived_at_ms: self.archived_at_ms,
            deleted_at_ms: self.deleted_at_ms,
            needs_attention: false,
            is_running: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarSessionGroupMirror {
    pub id: String,
    pub name: String,
    pub session_ids: Vec<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarBotManagedSessionMirror {
    pub bot_id: BotId,
    pub bot_name: String,
    pub bot_avatar: BotAvatar,
    pub origin: BotManagedSessionOrigin,
    pub custody_state: BotManagedSessionState,
}

/// Collects active Bot custody metadata (`Controlled` taking precedence over
/// `PausedByHuman`; `Released` excluded) for the provided visible session IDs.
pub fn collect_bot_managed_session_mirrors<'a>(
    managed_sessions: impl IntoIterator<Item = &'a BotManagedSessionSummary>,
    visible_session_ids: &BTreeSet<&VibexSessionId>,
) -> BTreeMap<VibexSessionId, SidebarBotManagedSessionMirror> {
    let mut by_session = BTreeMap::<VibexSessionId, SidebarBotManagedSessionMirror>::new();
    for managed in managed_sessions {
        if !visible_session_ids.contains(&managed.session_id) {
            continue;
        }
        match managed.custody_state {
            BotManagedSessionState::Controlled => {
                by_session.insert(
                    managed.session_id.clone(),
                    SidebarBotManagedSessionMirror {
                        bot_id: managed.bot_id.clone(),
                        bot_name: managed.bot_name.clone(),
                        bot_avatar: managed.bot_avatar.clone(),
                        origin: managed.origin,
                        custody_state: managed.custody_state,
                    },
                );
            }
            BotManagedSessionState::PausedByHuman => {
                by_session
                    .entry(managed.session_id.clone())
                    .or_insert_with(|| SidebarBotManagedSessionMirror {
                        bot_id: managed.bot_id.clone(),
                        bot_name: managed.bot_name.clone(),
                        bot_avatar: managed.bot_avatar.clone(),
                        origin: managed.origin,
                        custody_state: managed.custody_state,
                    });
            }
            BotManagedSessionState::Released => {}
        }
    }
    by_session
}

/// Collects visible project session IDs created by any Bot (including sessions
/// whose active Bot custody was later paused or released) so sidebar filters
/// classify mirrored runtimes identically to the live focal workbench.
pub fn collect_bot_created_session_ids<'a>(
    managed_sessions: impl IntoIterator<Item = &'a BotManagedSessionSummary>,
    visible_session_ids: &BTreeSet<&VibexSessionId>,
) -> BTreeSet<VibexSessionId> {
    managed_sessions
        .into_iter()
        .filter(|managed| {
            managed.origin == BotManagedSessionOrigin::Created
                && visible_session_ids.contains(&managed.session_id)
        })
        .map(|managed| managed.session_id.clone())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSidebarMirror {
    pub runtime_id: String,
    pub display_name: String,
    #[serde(default)]
    pub is_live: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_at_ms: Option<i64>,
    #[serde(default)]
    pub projects: Vec<SidebarProjectMirror>,
    #[serde(default)]
    pub workspaces: Vec<SidebarWorkspaceMirror>,
    #[serde(default)]
    pub sessions: Vec<SidebarSessionMirror>,
    #[serde(default)]
    pub session_groups: Vec<SidebarSessionGroupMirror>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<RemoteSidebarOrganizationSnapshot>,
    #[serde(default)]
    pub attention_session_ids: BTreeSet<VibexSessionId>,
    #[serde(default)]
    pub running_session_count: usize,
    #[serde(default)]
    pub bot_managed_sessions: BTreeMap<VibexSessionId, SidebarBotManagedSessionMirror>,
    #[serde(default)]
    pub bot_created_session_ids: BTreeSet<VibexSessionId>,
}

impl RuntimeSidebarMirror {
    pub fn visible_session_count(&self) -> usize {
        self.sessions
            .iter()
            .filter(|session| session.is_visible_on_sidebar())
            .count()
    }

    /// Returns `(bot_created, bot_controlled)` flags for `session_id` derived
    /// from this mirror's Bot custody and creation metadata.
    pub fn bot_session_control_flags(&self, session_id: &VibexSessionId) -> (bool, bool) {
        let managed = self.bot_managed_sessions.get(session_id);
        let bot_created = self.bot_created_session_ids.contains(session_id)
            || managed.is_some_and(|entry| entry.origin == BotManagedSessionOrigin::Created);
        let bot_controlled =
            managed.is_some_and(|entry| entry.custody_state == BotManagedSessionState::Controlled);
        (bot_created, bot_controlled)
    }

    pub fn has_any_bot_linked_sessions(&self) -> bool {
        !self.bot_created_session_ids.is_empty()
            || self.bot_managed_sessions.values().any(|entry| {
                entry.origin == BotManagedSessionOrigin::Created
                    || entry.custody_state == BotManagedSessionState::Controlled
            })
    }

    /// Produces a disk-safe mirror with transient streaming/running flags
    /// removed and sessions bounded to [`MAX_CACHED_SESSIONS_PER_RUNTIME`].
    pub fn strip_transient_for_cache(&self) -> Self {
        let mut sessions: Vec<SidebarSessionMirror> = self
            .sessions
            .iter()
            .filter(|s| s.is_visible_on_sidebar())
            .map(SidebarSessionMirror::stripped_for_cache)
            .collect();
        sessions.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
        sessions.truncate(MAX_CACHED_SESSIONS_PER_RUNTIME);

        let kept_session_ids: BTreeSet<&VibexSessionId> =
            sessions.iter().map(|session| &session.id).collect();
        let bot_managed_sessions = self
            .bot_managed_sessions
            .iter()
            .filter(|(session_id, _)| kept_session_ids.contains(session_id))
            .map(|(session_id, managed)| (session_id.clone(), managed.clone()))
            .collect();
        let bot_created_session_ids = self
            .bot_created_session_ids
            .iter()
            .filter(|session_id| kept_session_ids.contains(session_id))
            .cloned()
            .collect();

        let organization = self.organization.as_ref().map(|org| {
            let mut stripped = org.clone();
            stripped.revision = 0;
            stripped.unread_session_ids.clear();
            stripped.scheduled_sends.clear();
            stripped.queued_sends.clear();
            stripped.worktree_lifecycle.clear();
            stripped
        });

        Self {
            runtime_id: self.runtime_id.clone(),
            display_name: self.display_name.clone(),
            is_live: false,
            synced_at_ms: self.synced_at_ms,
            projects: self.projects.clone(),
            workspaces: self.workspaces.clone(),
            sessions,
            session_groups: self.session_groups.clone(),
            organization,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions,
            bot_created_session_ids,
        }
    }

    /// Drops any isolated Bot home projects/workspaces and sessions whose
    /// workspace or project belongs to a hidden/missing Bot home so stale
    /// offline caches never leak Bot sessions into the Projects sidebar.
    pub fn sanitize_bot_homes(&mut self) {
        let mut hidden_workspace_ids: BTreeSet<WorkspaceId> = BTreeSet::new();
        let mut hidden_project_ids: BTreeSet<ProjectId> = BTreeSet::new();
        self.projects.retain(|project| {
            let is_bot = vibex_core::is_bot_home_root_path(&project.root_path, None);
            if is_bot {
                hidden_project_ids.insert(project.id.clone());
            }
            !is_bot
        });
        self.workspaces.retain(|ws| {
            let is_bot = hidden_project_ids.contains(&ws.project_id)
                || vibex_core::is_bot_home_root_path(&ws.root_path, None);
            if is_bot {
                hidden_workspace_ids.insert(ws.id.clone());
                hidden_project_ids.insert(ws.project_id.clone());
            }
            !is_bot
        });
        let known_project_ids: BTreeSet<&str> =
            self.projects.iter().map(|p| p.id.as_str()).collect();
        self.sessions.retain(|s| {
            !hidden_workspace_ids.contains(&s.workspace_id)
                && !hidden_project_ids.contains(&s.project_id)
                && (known_project_ids.is_empty()
                    || known_project_ids.contains(s.project_id.as_str()))
        });
        let remaining_session_ids: BTreeSet<&VibexSessionId> =
            self.sessions.iter().map(|s| &s.id).collect();
        self.attention_session_ids
            .retain(|id| remaining_session_ids.contains(id));
        self.bot_managed_sessions
            .retain(|id, _| remaining_session_ids.contains(id));
        self.bot_created_session_ids
            .retain(|id| remaining_session_ids.contains(id));
        self.running_session_count = self
            .sessions
            .iter()
            .filter(|s| s.is_visible_on_sidebar() && s.is_running)
            .count();
    }

    /// Compares all user-visible fields (ignoring `synced_at_ms`) so background
    /// mirror polls that produce an identical snapshot do not trigger redundant
    /// UI redraws or projection cache invalidations.
    pub fn visually_equivalent_to(&self, other: &Self) -> bool {
        self.runtime_id == other.runtime_id
            && self.display_name == other.display_name
            && self.is_live == other.is_live
            && self.projects == other.projects
            && self.workspaces == other.workspaces
            && self.sessions == other.sessions
            && self.session_groups == other.session_groups
            && self.organization == other.organization
            && self.attention_session_ids == other.attention_session_ids
            && self.running_session_count == other.running_session_count
            && self.bot_managed_sessions == other.bot_managed_sessions
            && self.bot_created_session_ids == other.bot_created_session_ids
    }

    /// Compares only durable cached fields so transient running-state churn
    /// does not trigger redundant disk writes.
    pub fn cache_equivalent_to(&self, other: &Self) -> bool {
        let mut a = self.strip_transient_for_cache();
        let mut b = other.strip_transient_for_cache();
        a.synced_at_ms = None;
        b.synced_at_ms = None;
        a == b
    }

    /// Converts this L1 mirror into the standard `(ProjectRecord, WorkspaceRecord)`,
    /// `AgentSession`, and `WorkspaceContextProjection` inputs consumed by
    /// `sidebar_project_projections_with_workspace_order_and_sort`.
    ///
    /// Isolated Bot homes are excluded so non-focal trees share the exact same
    /// project/worktree/session projection pipeline as the focal workbench.
    pub fn to_projection_inputs(&self) -> SidebarMirrorProjectionInputs {
        let mut projects_by_id = BTreeMap::<String, ProjectRecord>::new();
        for project in &self.projects {
            if vibex_core::is_bot_home_root_path(&project.root_path, None) {
                continue;
            }
            projects_by_id.insert(
                project.id.as_str().to_string(),
                ProjectRecord {
                    id: project.id.clone(),
                    name: project.name.clone(),
                    root_path: project.root_path.clone(),
                    created_at_ms: 0,
                    updated_at_ms: 0,
                },
            );
        }

        let worktree_lifecycle = self
            .organization
            .as_ref()
            .map(|org| &org.worktree_lifecycle);
        let mut workspace_pairs = Vec::with_capacity(self.workspaces.len());
        let mut workspace_contexts = BTreeMap::<String, WorkspaceContextProjection>::new();
        let mut workspace_lookup = BTreeMap::<String, (String, WorkspaceMode)>::new();
        let mut projects_with_workspaces = BTreeSet::<String>::new();

        for ws in &self.workspaces {
            let pid = ws.project_id.as_str().to_string();
            let Some(project) = projects_by_id.get(&pid) else {
                continue;
            };
            if vibex_core::is_bot_home_root_path(&ws.root_path, None) {
                continue;
            }
            let mode = if ws.is_worktree {
                WorkspaceMode::VibexWorktree
            } else {
                WorkspaceMode::CurrentCheckout
            };
            let workspace_record = WorkspaceRecord {
                id: ws.id.clone(),
                project_id: ws.project_id.clone(),
                root_path: ws.root_path.clone(),
                mode,
                created_at_ms: 0,
                updated_at_ms: 0,
            };
            let ws_id = ws.id.as_str().to_string();
            workspace_lookup.insert(ws_id.clone(), (ws.root_path.clone(), mode));
            let lifecycle_state = worktree_lifecycle
                .and_then(|map| map.get(&ws_id))
                .copied()
                .map(vibex_desktop_model::WorktreeLifecycleDisplayState::from);
            workspace_contexts.insert(
                ws_id,
                WorkspaceContextProjection {
                    project_id: project.id.clone(),
                    project_name: project.name.clone(),
                    workspace_id: ws.id.clone(),
                    workspace_mode: mode,
                    workspace_root: ws.root_path.clone(),
                    branch: ws.branch.clone(),
                    managed_worktree_id: None,
                    git_available: ws.branch.is_some() || ws.is_worktree,
                    git_dirty: false,
                    worktree_lifecycle_state: lifecycle_state,
                },
            );
            projects_with_workspaces.insert(pid);
            workspace_pairs.push((project.clone(), workspace_record));
        }

        // Ensure projects without explicit workspace rows still project cleanly.
        for (pid, project) in &projects_by_id {
            if !projects_with_workspaces.contains(pid)
                && let Ok(fallback_ws_id) = WorkspaceId::parse(format!("ws_mirror_{pid}"))
            {
                let workspace_record = WorkspaceRecord {
                    id: fallback_ws_id,
                    project_id: project.id.clone(),
                    root_path: project.root_path.clone(),
                    mode: WorkspaceMode::CurrentCheckout,
                    created_at_ms: 0,
                    updated_at_ms: 0,
                };
                workspace_pairs.push((project.clone(), workspace_record));
            }
        }

        let mut sessions = Vec::with_capacity(self.sessions.len());
        for s in &self.sessions {
            if !s.is_visible_on_sidebar() {
                continue;
            }
            let pid = s.project_id.as_str();
            let Some(project) = projects_by_id.get(pid) else {
                continue;
            };
            let (workspace_root, workspace_mode) = workspace_lookup
                .get(s.workspace_id.as_str())
                .cloned()
                .unwrap_or_else(|| (project.root_path.clone(), WorkspaceMode::CurrentCheckout));
            let agent_id = AgentId::parse(s.agent_id.clone())
                .unwrap_or_else(|_| AgentId::parse("codex").expect("default agent id"));
            let state = parse_mirrored_session_state(&s.state, s.is_running, s.needs_attention);
            sessions.push(AgentSession {
                id: s.id.clone(),
                title: s.title.clone(),
                project_id: s.project_id.clone(),
                workspace_id: s.workspace_id.clone(),
                workspace_root,
                workspace_mode,
                agent_id,
                state,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: s.created_at_ms,
                updated_at_ms: s.updated_at_ms,
                last_message_at_ms: s.last_message_at_ms.unwrap_or(s.updated_at_ms),
                archived_at_ms: s.archived_at_ms,
                deleted_at_ms: s.deleted_at_ms,
                tools: SessionToolSettings::default(),
                transport: Default::default(),
                terminal: None,
            });
        }

        (workspace_pairs, sessions, workspace_contexts)
    }

    pub fn rename_project_optimistic(&mut self, project_id: &ProjectId, name: &str) -> bool {
        let mut changed = false;
        for project in &mut self.projects {
            if &project.id == project_id && project.name != name {
                project.name = name.to_string();
                changed = true;
            }
        }
        changed
    }

    pub fn rename_session_optimistic(&mut self, session_id: &VibexSessionId, title: &str) -> bool {
        let mut changed = false;
        for session in &mut self.sessions {
            if &session.id == session_id && session.title != title {
                session.title = title.to_string();
                changed = true;
            }
        }
        changed
    }

    pub fn remove_session_optimistic(&mut self, session_id: &VibexSessionId) -> bool {
        let before = self.sessions.len();
        self.sessions.retain(|s| &s.id != session_id);
        let removed = self.sessions.len() != before;
        if removed {
            self.attention_session_ids.remove(session_id);
            self.bot_managed_sessions.remove(session_id);
            self.bot_created_session_ids.remove(session_id);
            self.running_session_count = self
                .sessions
                .iter()
                .filter(|s| s.is_visible_on_sidebar() && s.is_running)
                .count();
        }
        removed
    }

    pub fn strip_sessions(&mut self, excluded_ids: &BTreeSet<String>) -> bool {
        if excluded_ids.is_empty() {
            return false;
        }
        let before = self.sessions.len();
        self.sessions
            .retain(|s| !excluded_ids.contains(s.id.as_str()));
        let removed = self.sessions.len() != before;
        if removed {
            self.attention_session_ids
                .retain(|id| !excluded_ids.contains(id.as_str()));
            self.bot_managed_sessions
                .retain(|id, _| !excluded_ids.contains(id.as_str()));
            self.bot_created_session_ids
                .retain(|id| !excluded_ids.contains(id.as_str()));
            self.running_session_count = self
                .sessions
                .iter()
                .filter(|s| s.is_visible_on_sidebar() && s.is_running)
                .count();
        }
        removed
    }

    pub fn sanitize_side_chats(&mut self) -> bool {
        let Some(org) = self.organization.as_ref() else {
            return false;
        };
        let side_chat_ids = snapshot_side_chat_ids(org);
        self.strip_sessions(&side_chat_ids)
    }

    pub fn remove_project_optimistic(&mut self, project_id: &ProjectId) -> bool {
        let before_projects = self.projects.len();
        self.projects.retain(|p| &p.id != project_id);
        self.workspaces.retain(|w| &w.project_id != project_id);
        self.sessions.retain(|s| &s.project_id != project_id);
        let removed = self.projects.len() != before_projects;
        if removed {
            let live_ids = self
                .sessions
                .iter()
                .filter(|s| s.is_visible_on_sidebar())
                .map(|s| s.id.clone())
                .collect::<BTreeSet<_>>();
            self.attention_session_ids
                .retain(|id| live_ids.contains(id));
            self.bot_managed_sessions
                .retain(|id, _| live_ids.contains(id));
            self.bot_created_session_ids
                .retain(|id| live_ids.contains(id));
            self.running_session_count = self
                .sessions
                .iter()
                .filter(|s| s.is_visible_on_sidebar() && s.is_running)
                .count();
        }
        removed
    }
}

/// Parses a serialized mirrored session state string plus transient flags into
/// an [`AgentSessionState`].
///
/// Mirrors the focal row precedence in `sidebar_session_row_state`: an active
/// user-input / approval wait (`needs_attention` with non-error state) outranks
/// a still-open running turn (`is_running`).
pub fn parse_mirrored_session_state(
    state: &str,
    is_running: bool,
    needs_attention: bool,
) -> AgentSessionState {
    if needs_attention && state != "error" {
        return AgentSessionState::NeedsInput;
    }
    if is_running {
        return AgentSessionState::Running;
    }
    if needs_attention {
        return AgentSessionState::Error;
    }
    match state {
        "initializing" => AgentSessionState::Initializing,
        "running" => AgentSessionState::Running,
        "needs_input" => AgentSessionState::NeedsInput,
        "error" => AgentSessionState::Error,
        "closed" => AgentSessionState::Closed,
        "archived" => AgentSessionState::Archived,
        _ => AgentSessionState::Idle,
    }
}

/// Outcome of upserting a [`RuntimeSidebarMirror`] into [`SidebarMirrorRegistry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MirrorUpsertOutcome {
    /// Whether any visually observable field changed (caller should invalidate
    /// that runtime's projection cache and notify the UI).
    pub visual_changed: bool,
    /// Whether any durable cached field changed (caller should schedule a
    /// debounced offline-cache disk flush).
    pub cache_changed: bool,
}

/// Recent live activity hint persisted alongside the stripped sidebar cache so
/// desktop restarts can immediately display running / needs-attention badges
/// while remote runtimes finish reconnecting (ignored if older than 10 min).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidebarLiveActivityHint {
    saved_at_ms: i64,
    #[serde(default)]
    running_session_ids: BTreeSet<VibexSessionId>,
    #[serde(default)]
    attention_session_ids: BTreeSet<VibexSessionId>,
}

const LIVE_ACTIVITY_HINT_MAX_AGE_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidebarCacheFile {
    schema_version: u32,
    mirrors: BTreeMap<String, RuntimeSidebarMirror>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    live_activity_hints: BTreeMap<String, SidebarLiveActivityHint>,
}

/// Fetches an L1 sidebar summary snapshot for a remote runtime without loading
/// message bodies, git diffs, or PTY streams.
pub async fn fetch_runtime_sidebar_mirror(
    runtime_id: String,
    display_name: String,
    facade: &BackendFacade,
    now_ms: i64,
) -> BackendResult<RuntimeSidebarMirror> {
    let workspace_summaries = facade.workspace().list_workspaces().await?;
    let raw_sessions = facade.agent().list_sessions(false).await?;
    let org_snapshot: Option<RemoteSidebarOrganizationSnapshot> =
        facade.sidebar().sidebar_organization().await.ok();
    let (bots_result, managed_sessions_result) = tokio::join!(
        facade.bot().list_bots(true),
        facade.bot().list_managed_sessions(None, true),
    );
    let bots = bots_result.unwrap_or_default();
    let managed_sessions = match managed_sessions_result {
        Ok(managed) => managed,
        Err(_) if !bots.is_empty() => facade
            .bot()
            .list_bot_statuses()
            .await
            .map(|statuses| {
                statuses
                    .into_iter()
                    .flat_map(|status| status.managed_sessions)
                    .collect()
            })
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let mut bot_home_workspace_ids: BTreeSet<WorkspaceId> = BTreeSet::new();
    let mut bot_session_ids: BTreeSet<VibexSessionId> = BTreeSet::new();
    for bot in &bots {
        bot_home_workspace_ids.insert(bot.home_workspace_id.clone());
        if let Some(home_session_id) = &bot.home_session_id {
            bot_session_ids.insert(home_session_id.clone());
        }
        if let Ok(links) = facade.bot().list_bot_sessions(bot.id.clone()).await {
            for link in links {
                bot_session_ids.insert(link.session_id);
            }
        }
    }

    let mut project_map: BTreeMap<String, SidebarProjectMirror> = BTreeMap::new();
    let mut workspaces = Vec::with_capacity(workspace_summaries.len());
    for summary in workspace_summaries {
        if bot_home_workspace_ids.contains(&summary.workspace.id)
            || vibex_core::is_bot_home_root_path(&summary.workspace.root_path, None)
            || vibex_core::is_bot_home_root_path(&summary.project.root_path, None)
        {
            bot_home_workspace_ids.insert(summary.workspace.id.clone());
            continue;
        }
        project_map
            .entry(summary.project.id.as_str().to_string())
            .or_insert_with(|| SidebarProjectMirror {
                id: summary.project.id.clone(),
                name: summary.project.name.clone(),
                root_path: summary.project.root_path.clone(),
            });
        workspaces.push(SidebarWorkspaceMirror {
            id: summary.workspace.id,
            project_id: summary.workspace.project_id,
            root_path: summary.workspace.root_path,
            branch: summary.git_branch,
            is_worktree: summary.workspace.mode == WorkspaceMode::VibexWorktree,
        });
    }

    let side_chat_session_ids: BTreeSet<String> = org_snapshot
        .as_ref()
        .map(snapshot_side_chat_ids)
        .unwrap_or_default();

    let mut sessions = Vec::with_capacity(raw_sessions.len());
    let mut attention_session_ids = BTreeSet::new();
    let mut running_session_count = 0usize;
    for session in &raw_sessions {
        if bot_session_ids.contains(&session.id)
            || bot_home_workspace_ids.contains(&session.workspace_id)
            || vibex_core::is_bot_home_root_path(&session.workspace_root, None)
            || side_chat_session_ids.contains(session.id.as_str())
            || !project_map.contains_key(session.project_id.as_str())
        {
            continue;
        }
        let mirror = SidebarSessionMirror::from_session(session);
        if mirror.is_visible_on_sidebar() {
            if mirror.needs_attention {
                attention_session_ids.insert(mirror.id.clone());
            }
            if mirror.is_running {
                running_session_count += 1;
            }
        }
        sessions.push(mirror);
    }

    let visible_session_ids: BTreeSet<&VibexSessionId> = sessions
        .iter()
        .filter(|session| session.is_visible_on_sidebar())
        .map(|session| &session.id)
        .collect();
    let bot_managed_sessions =
        collect_bot_managed_session_mirrors(&managed_sessions, &visible_session_ids);
    let bot_created_session_ids =
        collect_bot_created_session_ids(&managed_sessions, &visible_session_ids);

    let session_groups = org_snapshot
        .as_ref()
        .map(|snapshot| {
            snapshot
                .groups
                .iter()
                .map(|group| SidebarSessionGroupMirror {
                    id: group.id.clone(),
                    name: group.name.clone(),
                    session_ids: group
                        .member_session_ids
                        .iter()
                        .filter_map(|id| VibexSessionId::parse(id.clone()).ok())
                        .collect(),
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(RuntimeSidebarMirror {
        runtime_id,
        display_name,
        is_live: true,
        synced_at_ms: Some(now_ms),
        projects: project_map.into_values().collect(),
        workspaces,
        sessions,
        session_groups,
        organization: org_snapshot,
        attention_session_ids,
        running_session_count,
        bot_managed_sessions,
        bot_created_session_ids,
    })
}

/// Lightweight per-runtime Bot & Group Room mirror maintained for non-focal
/// online instances (and preserved across focal switches) so the Bots sidebar
/// supports instant multi-instance `Tabs` and `Grouped` rendering.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BotRuntimeMirror {
    pub statuses: Vec<BotStatusSnapshot>,
    pub rooms: Vec<BotRoomRecord>,
    pub bot_topics: HashMap<BotId, Vec<BotHomeSessionSummary>>,
    pub bot_previews: HashMap<BotId, String>,
    pub bot_last_activity_ms: HashMap<BotId, i64>,
    pub room_previews: HashMap<String, String>,
    pub room_unread_counts: HashMap<String, usize>,
    pub selected_session_by_bot: HashMap<BotId, VibexSessionId>,
}

/// Fetches a lightweight Bot & Group Room sidebar mirror for a runtime using
/// only summary RPCs (`list_bot_statuses`, `list_bot_rooms`, `list_home_sessions`).
pub async fn fetch_runtime_bot_mirror(facade: &BackendFacade) -> BackendResult<BotRuntimeMirror> {
    let bot_api = facade.bot();
    let (statuses_res, rooms_res) =
        tokio::join!(bot_api.list_bot_statuses(), bot_api.list_bot_rooms());
    let statuses = statuses_res?;
    let rooms = rooms_res.unwrap_or_default();

    let topic_futs = statuses.iter().map(|status| {
        let bot_id = status.bot.id.clone();
        let api = facade.bot();
        async move { (bot_id.clone(), api.list_home_sessions(bot_id).await) }
    });
    let mut bot_topics: HashMap<BotId, Vec<BotHomeSessionSummary>> = HashMap::new();
    let mut bot_previews: HashMap<BotId, String> = HashMap::new();
    let mut bot_last_activity_ms: HashMap<BotId, i64> = HashMap::new();

    for (bot_id, res) in futures_util::future::join_all(topic_futs).await {
        if let Ok(topics) = res {
            let mut latest_ts = 0_i64;
            let mut latest_preview: Option<(i64, String)> = None;
            for topic in &topics {
                if topic.archived_at_ms.is_some() {
                    continue;
                }
                latest_ts = latest_ts.max(topic.updated_at_ms);
                if let Some(preview) = topic
                    .preview
                    .as_deref()
                    .and_then(vibex_core::sanitize_bot_preview_text)
                    && latest_preview
                        .as_ref()
                        .is_none_or(|(ts, _)| topic.updated_at_ms >= *ts)
                {
                    latest_preview = Some((topic.updated_at_ms, preview));
                }
            }
            if latest_ts > 0 {
                bot_last_activity_ms.insert(bot_id.clone(), latest_ts);
            }
            if let Some((_, preview)) = latest_preview {
                bot_previews.insert(bot_id.clone(), preview);
            }
            bot_topics.insert(bot_id, topics);
        }
    }

    Ok(BotRuntimeMirror {
        statuses,
        rooms,
        bot_topics,
        bot_previews,
        bot_last_activity_ms,
        room_previews: HashMap::new(),
        room_unread_counts: HashMap::new(),
        selected_session_by_bot: HashMap::new(),
    })
}

/// Client-side registry of L1 sidebar mirrors across all paired remote
/// runtimes, backed by a debounced, atomic offline cache file.
#[derive(Default)]
pub struct SidebarMirrorRegistry {
    mirrors: BTreeMap<String, RuntimeSidebarMirror>,
    cache_path: Option<PathBuf>,
    dirty: bool,
    flush_task: Option<Task<()>>,
    revision: u64,
}

impl SidebarMirrorRegistry {
    pub fn new(home_dir: Option<&Path>) -> Self {
        let cache_path =
            home_dir.map(|dir| dir.join(SIDEBAR_CACHE_SUBDIR).join(SIDEBAR_CACHE_FILE_NAME));
        let mut registry = Self {
            mirrors: BTreeMap::new(),
            cache_path,
            dirty: false,
            flush_task: None,
            revision: 0,
        };
        registry.load_from_disk();
        registry
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn get(&self, runtime_id: &str) -> Option<&RuntimeSidebarMirror> {
        self.mirrors.get(runtime_id)
    }

    pub fn visible_session_count(&self, runtime_id: &str) -> Option<usize> {
        self.mirrors
            .get(runtime_id)
            .map(RuntimeSidebarMirror::visible_session_count)
    }

    pub fn has_any_bot_linked_sessions(&self) -> bool {
        self.mirrors
            .values()
            .any(RuntimeSidebarMirror::has_any_bot_linked_sessions)
    }

    /// Updates the in-memory mirror and returns `true` when durable cached
    /// fields changed (meaning the caller should schedule a debounced flush).
    pub fn upsert(&mut self, mirror: RuntimeSidebarMirror) -> bool {
        self.upsert_with_barrier(mirror, false).cache_changed
    }

    /// Updates the in-memory mirror with an optional optimistic-organization
    /// anti-rebound barrier.
    ///
    /// When `preserve_organization` is `true` (because the runtime has pending
    /// or in-flight sidebar mutations), live projects, workspaces, sessions,
    /// running counts, and attention badges are merged from `mirror` while the
    /// existing optimistic `organization` and `session_groups` are preserved
    /// until the mutation queue drains.
    pub fn upsert_with_barrier(
        &mut self,
        mut mirror: RuntimeSidebarMirror,
        preserve_organization: bool,
    ) -> MirrorUpsertOutcome {
        if preserve_organization
            && let Some(prev) = self.mirrors.get(&mirror.runtime_id)
            && prev.organization.is_some()
        {
            mirror.organization = prev.organization.clone();
            mirror.session_groups = prev.session_groups.clone();
        }
        mirror.sanitize_side_chats();
        let (visual_changed, cache_changed) = match self.mirrors.get(&mirror.runtime_id) {
            Some(prev) => {
                let activity_transitioned = prev.running_session_count
                    != mirror.running_session_count
                    || prev.attention_session_ids != mirror.attention_session_ids;
                (
                    !prev.visually_equivalent_to(&mirror),
                    !prev.cache_equivalent_to(&mirror) || activity_transitioned,
                )
            }
            None => (true, true),
        };
        self.mirrors.insert(mirror.runtime_id.clone(), mirror);
        if visual_changed {
            self.revision = self.revision.wrapping_add(1);
        }
        if cache_changed {
            self.dirty = true;
        }
        MirrorUpsertOutcome {
            visual_changed,
            cache_changed,
        }
    }

    /// Applies an authoritative live `AgentSession` update directly onto an
    /// existing background remote mirror so running / needs-attention / title
    /// transitions show up immediately (~20ms) instead of waiting for the next
    /// paced mirror poll.
    pub fn patch_session_live(&mut self, runtime_id: &str, session: &AgentSession) -> bool {
        let Some(mirror) = self.mirrors.get_mut(runtime_id) else {
            return false;
        };
        let next = SidebarSessionMirror::from_session(session);
        let Some(existing) = mirror.sessions.iter_mut().find(|s| s.id == session.id) else {
            return false;
        };
        if *existing == next {
            return false;
        }
        let activity_changed = existing.is_running != next.is_running
            || existing.needs_attention != next.needs_attention
            || existing.state != next.state;
        *existing = next;
        mirror.running_session_count = mirror
            .sessions
            .iter()
            .filter(|s| s.is_visible_on_sidebar() && s.is_running)
            .count();
        mirror.attention_session_ids = mirror
            .sessions
            .iter()
            .filter(|s| s.is_visible_on_sidebar() && s.needs_attention)
            .map(|s| s.id.clone())
            .collect();
        self.revision = self.revision.wrapping_add(1);
        if activity_changed {
            self.dirty = true;
        }
        true
    }

    /// Updates only the organization snapshot (and derived `session_groups`) of
    /// an existing mirror in place, returning `true` when the mirror changed.
    pub fn update_organization(
        &mut self,
        runtime_id: &str,
        organization: RemoteSidebarOrganizationSnapshot,
    ) -> bool {
        let Some(mirror) = self.mirrors.get_mut(runtime_id) else {
            return false;
        };
        let session_groups: Vec<SidebarSessionGroupMirror> = organization
            .groups
            .iter()
            .map(|group| SidebarSessionGroupMirror {
                id: group.id.clone(),
                name: group.name.clone(),
                session_ids: group
                    .member_session_ids
                    .iter()
                    .filter_map(|id| VibexSessionId::parse(id.clone()).ok())
                    .collect(),
            })
            .collect();
        let side_chat_ids = snapshot_side_chat_ids(&organization);
        let stripped = mirror.strip_sessions(&side_chat_ids);
        if !stripped
            && mirror.organization.as_ref() == Some(&organization)
            && mirror.session_groups == session_groups
        {
            return false;
        }
        mirror.organization = Some(organization);
        mirror.session_groups = session_groups;
        self.revision = self.revision.wrapping_add(1);
        self.dirty = true;
        true
    }

    pub fn strip_sessions_all(&mut self, excluded_ids: &BTreeSet<String>) -> bool {
        if excluded_ids.is_empty() {
            return false;
        }
        let mut changed = false;
        for mirror in self.mirrors.values_mut() {
            if mirror.strip_sessions(excluded_ids) {
                changed = true;
            }
        }
        if changed {
            self.revision = self.revision.wrapping_add(1);
            self.dirty = true;
        }
        changed
    }

    pub fn rename_project(&mut self, runtime_id: &str, project_id: &ProjectId, name: &str) -> bool {
        let Some(mirror) = self.mirrors.get_mut(runtime_id) else {
            return false;
        };
        if !mirror.rename_project_optimistic(project_id, name) {
            return false;
        }
        self.revision = self.revision.wrapping_add(1);
        self.dirty = true;
        true
    }

    pub fn rename_session(
        &mut self,
        runtime_id: &str,
        session_id: &VibexSessionId,
        title: &str,
    ) -> bool {
        let Some(mirror) = self.mirrors.get_mut(runtime_id) else {
            return false;
        };
        if !mirror.rename_session_optimistic(session_id, title) {
            return false;
        }
        self.revision = self.revision.wrapping_add(1);
        self.dirty = true;
        true
    }

    pub fn remove_session(&mut self, runtime_id: &str, session_id: &VibexSessionId) -> bool {
        let Some(mirror) = self.mirrors.get_mut(runtime_id) else {
            return false;
        };
        if !mirror.remove_session_optimistic(session_id) {
            return false;
        }
        self.revision = self.revision.wrapping_add(1);
        self.dirty = true;
        true
    }

    pub fn remove_project(&mut self, runtime_id: &str, project_id: &ProjectId) -> bool {
        let Some(mirror) = self.mirrors.get_mut(runtime_id) else {
            return false;
        };
        if !mirror.remove_project_optimistic(project_id) {
            return false;
        }
        self.revision = self.revision.wrapping_add(1);
        self.dirty = true;
        true
    }

    pub fn mark_offline(&mut self, runtime_id: &str) {
        if let Some(mirror) = self.mirrors.get_mut(runtime_id) {
            mirror.is_live = false;
            mirror.running_session_count = 0;
            mirror.attention_session_ids.clear();
            for session in &mut mirror.sessions {
                session.is_running = false;
                session.needs_attention = false;
            }
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn remove(&mut self, runtime_id: &str) -> bool {
        if self.mirrors.remove(runtime_id).is_some() {
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn set_flush_task(&mut self, task: Option<Task<()>>) {
        self.flush_task = task;
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn cache_path(&self) -> Option<&Path> {
        self.cache_path.as_deref()
    }

    /// Produces a serialized cache payload with transient fields stripped,
    /// clearing the dirty flag.
    pub fn take_cache_payload_for_flush(&mut self) -> Option<(PathBuf, Vec<u8>)> {
        if !self.dirty {
            return None;
        }
        let path = self.cache_path.clone()?;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut live_activity_hints = BTreeMap::new();
        for (id, mirror) in &self.mirrors {
            if !mirror.is_live {
                continue;
            }
            let running_session_ids: BTreeSet<VibexSessionId> = mirror
                .sessions
                .iter()
                .filter(|s| s.is_visible_on_sidebar() && s.is_running)
                .map(|s| s.id.clone())
                .collect();
            let attention_session_ids: BTreeSet<VibexSessionId> = mirror
                .sessions
                .iter()
                .filter(|s| s.is_visible_on_sidebar() && s.needs_attention)
                .map(|s| s.id.clone())
                .collect();
            if !running_session_ids.is_empty() || !attention_session_ids.is_empty() {
                live_activity_hints.insert(
                    id.clone(),
                    SidebarLiveActivityHint {
                        saved_at_ms: now_ms,
                        running_session_ids,
                        attention_session_ids,
                    },
                );
            }
        }
        let stripped: BTreeMap<String, RuntimeSidebarMirror> = self
            .mirrors
            .iter()
            .map(|(id, mirror)| (id.clone(), mirror.strip_transient_for_cache()))
            .collect();
        let file = SidebarCacheFile {
            schema_version: SIDEBAR_CACHE_SCHEMA_VERSION,
            mirrors: stripped,
            live_activity_hints,
        };
        let bytes = serde_json::to_vec(&file).ok()?;
        if bytes.len() > MAX_CACHE_FILE_BYTES {
            return None;
        }
        self.dirty = false;
        Some((path, bytes))
    }

    pub fn flush_now(&mut self) {
        if let Some((path, bytes)) = self.take_cache_payload_for_flush() {
            let _ = write_cache_atomic(&path, &bytes);
        }
    }

    /// Forces a final cache flush on clean exit so the latest live running and
    /// needs-attention hints are captured for instant restore on next launch.
    pub fn flush_on_exit(&mut self) {
        if !self.mirrors.is_empty() {
            self.dirty = true;
            self.flush_now();
        }
    }

    fn load_from_disk(&mut self) {
        let Some(path) = self.cache_path.as_deref() else {
            return;
        };
        let Ok(bytes) = read_cache_regular_file_bounded(path, MAX_CACHE_FILE_BYTES) else {
            return;
        };
        let Ok(parsed) = serde_json::from_slice::<SidebarCacheFile>(&bytes) else {
            return;
        };
        if parsed.schema_version != SIDEBAR_CACHE_SCHEMA_VERSION {
            return;
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let hints = parsed.live_activity_hints;
        self.mirrors = parsed
            .mirrors
            .into_iter()
            .map(|(id, mirror)| {
                let mut cleaned = mirror.strip_transient_for_cache();
                cleaned.sanitize_bot_homes();
                cleaned.sanitize_side_chats();
                if let Some(hint) = hints.get(&id)
                    && now_ms.saturating_sub(hint.saved_at_ms) <= LIVE_ACTIVITY_HINT_MAX_AGE_MS
                {
                    for session in &mut cleaned.sessions {
                        if !session.is_visible_on_sidebar() {
                            continue;
                        }
                        if hint.running_session_ids.contains(&session.id) {
                            session.is_running = true;
                            session.state = "running".to_string();
                        }
                        if hint.attention_session_ids.contains(&session.id) {
                            session.needs_attention = true;
                            if !session.is_running && session.state == "idle" {
                                session.state = "needs_input".to_string();
                            }
                        }
                    }
                    cleaned.running_session_count = cleaned
                        .sessions
                        .iter()
                        .filter(|s| s.is_visible_on_sidebar() && s.is_running)
                        .count();
                    cleaned.attention_session_ids = cleaned
                        .sessions
                        .iter()
                        .filter(|s| s.is_visible_on_sidebar() && s.needs_attention)
                        .map(|s| s.id.clone())
                        .collect();
                }
                (id, cleaned)
            })
            .collect();
    }
}

static SIDEBAR_CACHE_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn ensure_private_cache_dir(dir: &Path) -> std::io::Result<()> {
    if dir.as_os_str().is_empty() || dir == Path::new(".") {
        return Ok(());
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)
}

fn read_cache_regular_file_bounded(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;

    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to read symlink or non-regular cache file",
        ));
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100` (stable Darwin ABI).
        options.custom_flags(0x0100);
    }

    let file = options.open(path)?;
    let fstat = file.metadata()?;
    if !fstat.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to read non-regular cache file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(std::io::Error::other(
                "cache file changed concurrently while opening",
            ));
        }
    }
    if fstat.len() > max_bytes as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("cache file exceeds maximum size of {max_bytes} bytes"),
        ));
    }

    let initial_cap = (fstat.len() as usize).min(max_bytes).min(64 * 1024);
    let mut bytes = Vec::with_capacity(initial_cap);
    let limit = (max_bytes as u64).saturating_add(1);
    file.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("cache file exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    Ok(bytes)
}

#[cfg(not(windows))]
fn replace_cache_file_atomically(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}

#[cfg(windows)]
fn replace_cache_file_atomically(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0u64;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) => {
                if fs::symlink_metadata(to).is_ok_and(|meta| meta.is_dir()) {
                    return Err(error);
                }
                let retryable = matches!(
                    error.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) || error.raw_os_error() == Some(32);
                if !retryable || attempt >= 32 {
                    return Err(error);
                }
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    let _ = fs::remove_file(to);
                }
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(attempt.min(10)));
            }
        }
    }
}

fn snapshot_side_chat_ids(snapshot: &RemoteSidebarOrganizationSnapshot) -> BTreeSet<String> {
    snapshot
        .side_chat_session_ids
        .iter()
        .chain(snapshot.side_chat_parents.keys())
        .cloned()
        .collect()
}

/// Atomically writes `bytes` to `path` using a unique `0600` sibling temp file
/// + rename, cleaning up the temp file on any error.
pub fn write_cache_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::ffi::OsString;

    if bytes.len() > MAX_CACHE_FILE_BYTES {
        return Ok(());
    }
    let Some(file_name) = path.file_name().filter(|name| !name.is_empty()) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "sidebar cache path must include a file name",
        ));
    };
    if let Some(parent) = path.parent() {
        ensure_private_cache_dir(parent)?;
    }

    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = SIDEBAR_CACHE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp-{pid}-{seq}"));
        let candidate = path.with_file_name(tmp_name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                opened = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    let Some((tmp_path, file)) = opened else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate unique temp file for sidebar cache",
        ));
    };

    struct TempCleanup<'a> {
        path: &'a Path,
        armed: bool,
    }
    impl Drop for TempCleanup<'_> {
        fn drop(&mut self) {
            if self.armed {
                let _ = fs::remove_file(self.path);
            }
        }
    }
    let mut cleanup = TempCleanup {
        path: &tmp_path,
        armed: true,
    };

    {
        let mut file = file;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
    }

    replace_cache_file_atomically(&tmp_path, path)?;
    cleanup.armed = false;

    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_session(
        id: &str,
        updated_at_ms: i64,
        running: bool,
        attention: bool,
    ) -> SidebarSessionMirror {
        SidebarSessionMirror {
            id: VibexSessionId::parse(format!("session_{id}")).expect("session id"),
            workspace_id: WorkspaceId::parse("workspace_1").expect("workspace id"),
            project_id: ProjectId::parse("project_1").expect("project id"),
            title: format!("Session {id}"),
            agent_id: "codex".to_string(),
            state: if running {
                "running"
            } else if attention {
                "needs_input"
            } else {
                "idle"
            }
            .to_string(),
            created_at_ms: 100,
            updated_at_ms,
            last_message_at_ms: Some(updated_at_ms),
            archived_at_ms: None,
            deleted_at_ms: None,
            needs_attention: attention,
            is_running: running,
        }
    }

    fn sample_mirror(
        runtime_id: &str,
        sessions: Vec<SidebarSessionMirror>,
    ) -> RuntimeSidebarMirror {
        let mut attention_session_ids = BTreeSet::new();
        let mut running_session_count = 0;
        for s in &sessions {
            if s.needs_attention {
                attention_session_ids.insert(s.id.clone());
            }
            if s.is_running {
                running_session_count += 1;
            }
        }
        RuntimeSidebarMirror {
            runtime_id: runtime_id.to_string(),
            display_name: "gpu-box".to_string(),
            is_live: true,
            synced_at_ms: Some(1_700_000_000_000),
            projects: vec![SidebarProjectMirror {
                id: ProjectId::parse("project_1").expect("project id"),
                name: "vibex".to_string(),
                root_path: "/home/dev/vibex".to_string(),
            }],
            workspaces: vec![SidebarWorkspaceMirror {
                id: WorkspaceId::parse("workspace_1").expect("workspace id"),
                project_id: ProjectId::parse("project_1").expect("project id"),
                root_path: "/home/dev/vibex".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions,
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids,
            running_session_count,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        }
    }

    #[test]
    fn transient_fields_are_stripped_and_streaming_churn_is_cache_equivalent() {
        let live_running = sample_mirror("ssh-1", vec![sample_session("s1", 500, true, true)]);
        let live_idle = sample_mirror("ssh-1", vec![sample_session("s1", 500, false, false)]);
        assert!(
            live_running.cache_equivalent_to(&live_idle),
            "transient running/attention flickers must not trigger cache writes"
        );

        let stripped = live_running.strip_transient_for_cache();
        assert!(!stripped.is_live);
        assert_eq!(stripped.running_session_count, 0);
        assert!(stripped.attention_session_ids.is_empty());
        assert!(!stripped.sessions[0].is_running);
        assert!(!stripped.sessions[0].needs_attention);
        assert_eq!(stripped.sessions[0].state, "idle");
    }

    #[test]
    fn cache_truncates_to_most_recent_sessions_and_round_trips_atomically() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut sessions = Vec::new();
        for i in 0..(MAX_CACHED_SESSIONS_PER_RUNTIME + 25) {
            sessions.push(sample_session(
                &format!("s-{i:03}"),
                i as i64 * 10,
                false,
                false,
            ));
        }

        let mut registry = SidebarMirrorRegistry::new(Some(temp.path()));
        let dirty = registry.upsert(sample_mirror("ssh-big", sessions));
        assert!(dirty);
        registry.flush_now();
        assert!(!registry.is_dirty());

        let reloaded = SidebarMirrorRegistry::new(Some(temp.path()));
        let mirror = reloaded.get("ssh-big").expect("cached mirror reloaded");
        assert!(!mirror.is_live);
        assert_eq!(mirror.sessions.len(), MAX_CACHED_SESSIONS_PER_RUNTIME);
        assert_eq!(
            mirror.sessions[0].id.as_str(),
            format!("session_s-{:03}", MAX_CACHED_SESSIONS_PER_RUNTIME + 24),
            "newest session must be kept first"
        );
    }

    #[test]
    fn corrupt_or_unknown_schema_cache_is_silently_ignored() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp
            .path()
            .join(SIDEBAR_CACHE_SUBDIR)
            .join(SIDEBAR_CACHE_FILE_NAME);
        write_cache_atomic(&path, b"{not-valid-json").expect("write corrupt");
        let reg = SidebarMirrorRegistry::new(Some(temp.path()));
        assert!(reg.get("any").is_none());

        write_cache_atomic(&path, br#"{"schemaVersion":999,"mirrors":{}}"#)
            .expect("write future version");
        let reg2 = SidebarMirrorRegistry::new(Some(temp.path()));
        assert!(reg2.get("any").is_none());
    }

    #[test]
    fn sanitize_bot_homes_drops_bot_projects_and_orphan_sessions() {
        let mut mirror = sample_mirror("ssh-bots", vec![sample_session("s1", 500, false, false)]);
        let bot_project_id = ProjectId::parse("project_bot_home").expect("project id");
        let bot_ws_id = WorkspaceId::parse("workspace_bot_home").expect("workspace id");
        mirror.projects.push(SidebarProjectMirror {
            id: bot_project_id.clone(),
            name: "bot-home".to_string(),
            root_path: "/home/dev/.vibex/bots/bot_1/home".to_string(),
        });
        mirror.workspaces.push(SidebarWorkspaceMirror {
            id: bot_ws_id.clone(),
            project_id: bot_project_id.clone(),
            root_path: "/home/dev/.vibex/bots/bot_1/home".to_string(),
            branch: None,
            is_worktree: false,
        });
        let mut bot_session = sample_session("bot_home", 600, true, true);
        bot_session.project_id = bot_project_id;
        bot_session.workspace_id = bot_ws_id;
        mirror.sessions.push(bot_session);

        let mut orphan_bot_session = sample_session("orphan_bot", 700, false, false);
        orphan_bot_session.project_id =
            ProjectId::parse("project_removed_bot").expect("orphan project id");
        mirror.sessions.push(orphan_bot_session);

        mirror.sanitize_bot_homes();
        assert_eq!(mirror.projects.len(), 1);
        assert_eq!(mirror.projects[0].id.as_str(), "project_1");
        assert_eq!(mirror.workspaces.len(), 1);
        assert_eq!(mirror.sessions.len(), 1);
        assert_eq!(mirror.sessions[0].id.as_str(), "session_s1");
        assert!(mirror.attention_session_ids.is_empty());
        assert_eq!(mirror.running_session_count, 0);
    }

    #[test]
    fn upsert_with_barrier_preserves_optimistic_organization_while_merging_live_sessions() {
        let mut registry = SidebarMirrorRegistry::new(None);
        let mut initial = sample_mirror("remote-b", vec![sample_session("s1", 500, false, false)]);
        initial.organization = Some(RemoteSidebarOrganizationSnapshot {
            revision: 3,
            folders: vec![vibex_core::RemoteSidebarFolder {
                id: "folder-1".to_string(),
                name: "Optimistic Name".to_string(),
                project_id: Some("project_1".to_string()),
                workspace_id: None,
                auto_archive_after_days: None,
            }],
            ..Default::default()
        });
        let first = registry.upsert_with_barrier(initial, false);
        assert!(first.visual_changed);
        assert!(first.cache_changed);

        // Background poll returns a newer live session list paired with an older
        // pre-mutation organization snapshot.
        let mut stale_poll = sample_mirror(
            "remote-b",
            vec![
                sample_session("s1", 500, true, false),
                sample_session("s2", 600, false, true),
            ],
        );
        stale_poll.synced_at_ms = Some(1_700_000_001_000);
        stale_poll.organization = Some(RemoteSidebarOrganizationSnapshot {
            revision: 2,
            folders: vec![vibex_core::RemoteSidebarFolder {
                id: "folder-1".to_string(),
                name: "Stale Name".to_string(),
                project_id: Some("project_1".to_string()),
                workspace_id: None,
                auto_archive_after_days: None,
            }],
            ..Default::default()
        });

        let guarded = registry.upsert_with_barrier(stale_poll, true);
        assert!(guarded.visual_changed);
        assert!(guarded.cache_changed);

        let merged = registry.get("remote-b").expect("mirror present");
        assert_eq!(
            merged.sessions.len(),
            2,
            "live session updates must still merge while barrier is active"
        );
        assert_eq!(merged.running_session_count, 1);
        assert_eq!(
            merged
                .organization
                .as_ref()
                .expect("organization preserved")
                .folders[0]
                .name,
            "Optimistic Name",
            "stale poll must not clobber optimistic organization while mutations are in flight"
        );
    }

    #[test]
    fn upsert_with_barrier_suppresses_visual_changed_when_only_synced_at_differs() {
        let mut registry = SidebarMirrorRegistry::new(None);
        let first = sample_mirror("remote-a", vec![sample_session("s1", 500, false, false)]);
        assert!(
            registry
                .upsert_with_barrier(first.clone(), false)
                .visual_changed
        );
        let rev_after_first = registry.revision();

        let mut identical = first;
        identical.synced_at_ms = Some(1_700_000_099_000);
        let second = registry.upsert_with_barrier(identical, false);
        assert!(
            !second.visual_changed,
            "identical poll differing only in synced_at_ms must not trigger UI redraws"
        );
        assert!(!second.cache_changed);
        assert_eq!(registry.revision(), rev_after_first);
    }

    #[test]
    fn mirror_projection_inputs_and_optimistic_mutators_stay_consistent() {
        let mut registry = SidebarMirrorRegistry::new(None);
        let mirror = sample_mirror(
            "remote-b",
            vec![
                sample_session("s1", 500, true, false),
                sample_session("s2", 600, false, true),
            ],
        );
        registry.upsert(mirror);

        let proj_id = ProjectId::parse("project_1").expect("project id");
        let s1_id = VibexSessionId::parse("session_s1").expect("session id");
        let s2_id = VibexSessionId::parse("session_s2").expect("session id");

        assert!(registry.rename_project("remote-b", &proj_id, "Renamed Repo"));
        assert!(registry.rename_session("remote-b", &s1_id, "Renamed Session 1"));

        let (workspaces, sessions, contexts) = registry
            .get("remote-b")
            .expect("mirror present")
            .to_projection_inputs();
        assert_eq!(workspaces.len(), 1);
        assert_eq!(workspaces[0].0.name, "Renamed Repo");
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].title, "Renamed Session 1");
        assert_eq!(sessions[0].state, AgentSessionState::Running);
        assert_eq!(sessions[1].state, AgentSessionState::NeedsInput);
        let ws_ctx = contexts.get("workspace_1").expect("workspace context");
        assert_eq!(ws_ctx.branch.as_deref(), Some("main"));
        assert!(ws_ctx.git_available);

        assert!(registry.remove_session("remote-b", &s1_id));
        let after_remove = registry.get("remote-b").expect("mirror present");
        assert_eq!(after_remove.sessions.len(), 1);
        assert_eq!(after_remove.sessions[0].id, s2_id);
        assert_eq!(after_remove.running_session_count, 0);
        assert!(after_remove.attention_session_ids.contains(&s2_id));
    }

    #[test]
    fn bot_managed_session_mirrors_apply_precedence_round_trip_and_cleanup() {
        let s1 = VibexSessionId::parse("session_s1").expect("session id");
        let s2 = VibexSessionId::parse("session_s2").expect("session id");
        let hidden = VibexSessionId::parse("session_hidden").expect("session id");
        let proj = ProjectId::parse("project_1").expect("project id");
        let ws = WorkspaceId::parse("workspace_1").expect("workspace id");
        let bot_a = BotId::parse("bot_a").expect("bot id");
        let bot_b = BotId::parse("bot_b").expect("bot id");

        let make_summary = |bot_id: &BotId,
                            bot_name: &str,
                            session_id: &VibexSessionId,
                            origin: BotManagedSessionOrigin,
                            custody_state: BotManagedSessionState| {
            BotManagedSessionSummary {
                bot_id: bot_id.clone(),
                bot_name: bot_name.to_string(),
                bot_avatar: BotAvatar::default(),
                session_id: session_id.clone(),
                project_id: proj.clone(),
                project_name: "vibex".to_string(),
                workspace_id: ws.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                branch_name: Some("main".to_string()),
                title: "Task".to_string(),
                session_state: AgentSessionState::Idle,
                origin,
                custody_state,
                keep_open: false,
                needs_attention: false,
                item_id: None,
                item_number: None,
                created_at_ms: 100,
                updated_at_ms: 200,
            }
        };

        let summaries = vec![
            make_summary(
                &bot_a,
                "PausedBot",
                &s1,
                BotManagedSessionOrigin::HandedOver,
                BotManagedSessionState::PausedByHuman,
            ),
            make_summary(
                &bot_b,
                "ActiveBot",
                &s1,
                BotManagedSessionOrigin::Created,
                BotManagedSessionState::Controlled,
            ),
            make_summary(
                &bot_a,
                "ReleasedBot",
                &s2,
                BotManagedSessionOrigin::Created,
                BotManagedSessionState::Released,
            ),
            make_summary(
                &bot_b,
                "HiddenBot",
                &hidden,
                BotManagedSessionOrigin::Created,
                BotManagedSessionState::Controlled,
            ),
        ];

        let visible = BTreeSet::from([&s1, &s2]);
        let collected = collect_bot_managed_session_mirrors(&summaries, &visible);
        assert_eq!(collected.len(), 1);
        let entry = collected.get(&s1).expect("s1 should be tracked");
        assert_eq!(entry.bot_id, bot_b);
        assert_eq!(entry.bot_name, "ActiveBot");
        assert_eq!(entry.custody_state, BotManagedSessionState::Controlled);
        assert_eq!(entry.origin, BotManagedSessionOrigin::Created);
        assert!(!collected.contains_key(&s2));
        assert!(!collected.contains_key(&hidden));

        let temp = tempfile::tempdir().expect("tempdir");
        let mut registry = SidebarMirrorRegistry::new(Some(temp.path()));
        let base = sample_mirror(
            "remote-bot",
            vec![
                sample_session("s1", 500, false, false),
                sample_session("s2", 600, false, false),
            ],
        );
        let mut with_bot = base.clone();
        with_bot.bot_managed_sessions = collected;
        assert!(!base.visually_equivalent_to(&with_bot));
        assert!(registry.upsert(with_bot));
        registry.flush_now();

        let reloaded = SidebarMirrorRegistry::new(Some(temp.path()));
        let cached = reloaded.get("remote-bot").expect("cached mirror");
        assert_eq!(
            cached
                .bot_managed_sessions
                .get(&s1)
                .map(|m| m.bot_name.as_str()),
            Some("ActiveBot")
        );

        let mut mutable = cached.clone();
        assert!(mutable.remove_session_optimistic(&s1));
        assert!(!mutable.bot_managed_sessions.contains_key(&s1));
    }

    #[test]
    fn bot_session_control_flags_cover_active_paused_released_and_legacy_cache() {
        let proj = ProjectId::parse("project_1").expect("project id");
        let ws = WorkspaceId::parse("workspace_1").expect("workspace id");
        let bot_id = BotId::parse("bot_filter").expect("bot id");
        let created_active = VibexSessionId::parse("session_created_active").expect("sid");
        let created_paused = VibexSessionId::parse("session_created_paused").expect("sid");
        let created_released = VibexSessionId::parse("session_created_released").expect("sid");
        let handed_active = VibexSessionId::parse("session_handed_active").expect("sid");
        let handed_paused = VibexSessionId::parse("session_handed_paused").expect("sid");
        let plain_user = VibexSessionId::parse("session_plain").expect("sid");
        let hidden = VibexSessionId::parse("session_hidden").expect("sid");

        let make_summary = |session_id: &VibexSessionId,
                            origin: BotManagedSessionOrigin,
                            custody_state: BotManagedSessionState| {
            BotManagedSessionSummary {
                bot_id: bot_id.clone(),
                bot_name: "FilterBot".to_string(),
                bot_avatar: BotAvatar::default(),
                session_id: session_id.clone(),
                project_id: proj.clone(),
                project_name: "vibex".to_string(),
                workspace_id: ws.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                branch_name: Some("main".to_string()),
                title: "Task".to_string(),
                session_state: AgentSessionState::Idle,
                origin,
                custody_state,
                keep_open: false,
                needs_attention: false,
                item_id: None,
                item_number: None,
                created_at_ms: 100,
                updated_at_ms: 200,
            }
        };

        let summaries = vec![
            make_summary(
                &created_active,
                BotManagedSessionOrigin::Created,
                BotManagedSessionState::Controlled,
            ),
            make_summary(
                &created_paused,
                BotManagedSessionOrigin::Created,
                BotManagedSessionState::PausedByHuman,
            ),
            make_summary(
                &created_released,
                BotManagedSessionOrigin::Created,
                BotManagedSessionState::Released,
            ),
            make_summary(
                &handed_active,
                BotManagedSessionOrigin::HandedOver,
                BotManagedSessionState::Controlled,
            ),
            make_summary(
                &handed_paused,
                BotManagedSessionOrigin::HandedOver,
                BotManagedSessionState::PausedByHuman,
            ),
            make_summary(
                &hidden,
                BotManagedSessionOrigin::Created,
                BotManagedSessionState::Controlled,
            ),
        ];

        let visible = BTreeSet::from([
            &created_active,
            &created_paused,
            &created_released,
            &handed_active,
            &handed_paused,
            &plain_user,
        ]);
        let managed = collect_bot_managed_session_mirrors(&summaries, &visible);
        let created = collect_bot_created_session_ids(&summaries, &visible);
        assert!(created.contains(&created_active));
        assert!(created.contains(&created_paused));
        assert!(created.contains(&created_released));
        assert!(!created.contains(&handed_active));
        assert!(!created.contains(&handed_paused));
        assert!(!created.contains(&hidden));

        let temp = tempfile::tempdir().expect("tempdir");
        let mut registry = SidebarMirrorRegistry::new(Some(temp.path()));
        let base = sample_mirror(
            "remote-filter",
            vec![
                sample_session("created_active", 500, false, false),
                sample_session("created_paused", 510, false, false),
                sample_session("created_released", 520, false, false),
                sample_session("handed_active", 530, false, false),
                sample_session("handed_paused", 540, false, false),
                sample_session("plain", 550, false, false),
            ],
        );
        let mut with_bot = base.clone();
        with_bot.bot_managed_sessions = managed;
        with_bot.bot_created_session_ids = created;
        assert!(with_bot.has_any_bot_linked_sessions());
        assert!(!base.visually_equivalent_to(&with_bot));

        assert_eq!(
            with_bot.bot_session_control_flags(&created_active),
            (true, true)
        );
        assert_eq!(
            with_bot.bot_session_control_flags(&created_paused),
            (true, false)
        );
        assert_eq!(
            with_bot.bot_session_control_flags(&created_released),
            (true, false)
        );
        assert_eq!(
            with_bot.bot_session_control_flags(&handed_active),
            (false, true)
        );
        assert_eq!(
            with_bot.bot_session_control_flags(&handed_paused),
            (false, false)
        );
        assert_eq!(
            with_bot.bot_session_control_flags(&plain_user),
            (false, false)
        );

        // Disk cache preserves both active custody and released Bot-created IDs.
        assert!(registry.upsert(with_bot));
        assert!(registry.has_any_bot_linked_sessions());
        registry.flush_now();

        let reloaded = SidebarMirrorRegistry::new(Some(temp.path()));
        let cached = reloaded.get("remote-filter").expect("cached mirror");
        assert_eq!(
            cached.bot_session_control_flags(&created_released),
            (true, false)
        );
        assert_eq!(
            cached.bot_session_control_flags(&handed_active),
            (false, true)
        );

        // Legacy cached mirror lacking `bot_created_session_ids` still infers
        // creation origin from active `bot_managed_sessions`.
        let mut legacy = cached.clone();
        legacy.bot_created_session_ids.clear();
        assert_eq!(
            legacy.bot_session_control_flags(&created_active),
            (true, true)
        );
        assert_eq!(
            legacy.bot_session_control_flags(&created_paused),
            (true, false)
        );
        assert_eq!(
            legacy.bot_session_control_flags(&handed_active),
            (false, true)
        );

        let mut mutable = cached.clone();
        assert!(mutable.remove_session_optimistic(&created_released));
        assert!(!mutable.bot_created_session_ids.contains(&created_released));
    }

    #[test]
    fn mirrored_state_precedence_and_error_cache_preservation() {
        // An active approval / user-input wait outranks a still-open running turn,
        // matching focal `sidebar_session_row_state`.
        assert_eq!(
            parse_mirrored_session_state("needs_input", true, true),
            AgentSessionState::NeedsInput
        );
        assert_eq!(
            parse_mirrored_session_state("running", true, true),
            AgentSessionState::NeedsInput
        );
        assert_eq!(
            parse_mirrored_session_state("running", true, false),
            AgentSessionState::Running
        );
        assert_eq!(
            parse_mirrored_session_state("error", false, true),
            AgentSessionState::Error
        );

        // Durable failed sessions remain `error` in offline cache while clearing
        // live `needs_attention` / `is_running` flags so they still match the
        // Failed filter without raising live attention alerts.
        let mut errored = sample_session("failed", 700, false, true);
        errored.state = "error".to_string();
        let mirror = sample_mirror("remote-offline", vec![errored]);
        let stripped = mirror.strip_transient_for_cache();
        assert_eq!(stripped.sessions[0].state, "error");
        assert!(!stripped.sessions[0].needs_attention);
        assert!(!stripped.sessions[0].is_running);
        assert!(stripped.attention_session_ids.is_empty());
        assert_eq!(
            parse_mirrored_session_state(
                &stripped.sessions[0].state,
                stripped.sessions[0].is_running,
                stripped.sessions[0].needs_attention,
            ),
            AgentSessionState::Error
        );
    }

    #[test]
    fn write_cache_atomic_uses_private_modes_handles_concurrency_and_cleans_up_on_error() {
        let temp = tempfile::tempdir().expect("tempdir");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755))
                .expect("chmod root 0755");
        }

        let cache_dir = temp.path().join(SIDEBAR_CACHE_SUBDIR);
        let cache_path = cache_dir.join(SIDEBAR_CACHE_FILE_NAME);
        write_cache_atomic(&cache_path, br#"{"schemaVersion":1,"mirrors":{}}"#)
            .expect("atomic cache write");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(temp.path())
                    .expect("root meta")
                    .permissions()
                    .mode()
                    & 0o777,
                0o755,
                "pre-existing ancestor directory permissions must not be tightened"
            );
            assert_eq!(
                fs::metadata(&cache_dir)
                    .expect("cache dir meta")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700,
                "newly created cache parent dir must have 0700 mode"
            );
            assert_eq!(
                fs::metadata(&cache_path)
                    .expect("cache file meta")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600,
                "sidebar cache file must have 0600 mode"
            );
        }

        // Concurrent atomic writes must never collide or leave temp files behind.
        let mut handles = Vec::new();
        for idx in 0..4 {
            let path_clone = cache_path.clone();
            handles.push(std::thread::spawn(move || {
                for step in 0..10 {
                    let payload =
                        format!(r#"{{"schemaVersion":1,"mirrors":{{}},"tag":"{idx}-{step}"}}"#);
                    write_cache_atomic(&path_clone, payload.as_bytes()).expect("concurrent write");
                }
            }));
        }
        for handle in handles {
            handle.join().expect("cache writer thread");
        }

        // Rename failure onto a non-empty directory returns Err and cleans up temp file.
        let blocking_dir = cache_dir.join("blocked-cache.json");
        fs::create_dir_all(&blocking_dir).expect("create blocking dir");
        fs::write(blocking_dir.join("child"), b"busy").expect("populate blocking dir");
        assert!(write_cache_atomic(&blocking_dir, b"{}").is_err());

        for entry in fs::read_dir(&cache_dir).expect("read cache dir").flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(
                !name.contains(".tmp"),
                "unexpected leftover temp file in cache dir: {name}"
            );
        }
    }

    #[test]
    fn load_from_disk_rejects_symlinks_and_oversized_cache_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let cache_dir = temp.path().join(SIDEBAR_CACHE_SUBDIR);
        fs::create_dir_all(&cache_dir).expect("create cache dir");
        let cache_path = cache_dir.join(SIDEBAR_CACHE_FILE_NAME);

        // Oversized cache file (> MAX_CACHE_FILE_BYTES) is rejected without unbounded read.
        let oversized = fs::File::create(&cache_path).expect("create oversized cache");
        oversized
            .set_len((MAX_CACHE_FILE_BYTES as u64) + 1)
            .expect("extend oversized cache");
        drop(oversized);
        let reg_oversized = SidebarMirrorRegistry::new(Some(temp.path()));
        assert!(reg_oversized.get("ssh-1").is_none());

        #[cfg(unix)]
        {
            fs::remove_file(&cache_path).expect("remove oversized cache");
            let real_cache = temp.path().join("external-cache.json");
            let mut seed = SidebarMirrorRegistry::new(None);
            seed.upsert(sample_mirror(
                "ssh-linked",
                vec![sample_session("s1", 100, false, false)],
            ));
            let mut mirrors = BTreeMap::new();
            mirrors.insert(
                "ssh-linked".to_string(),
                seed.get("ssh-linked")
                    .expect("seeded mirror")
                    .strip_transient_for_cache(),
            );
            let payload = serde_json::to_vec(&SidebarCacheFile {
                schema_version: SIDEBAR_CACHE_SCHEMA_VERSION,
                mirrors,
                live_activity_hints: BTreeMap::new(),
            })
            .expect("encode seed cache");
            fs::write(&real_cache, &payload).expect("write external cache");
            std::os::unix::fs::symlink(&real_cache, &cache_path).expect("symlink cache");

            let reg_symlink = SidebarMirrorRegistry::new(Some(temp.path()));
            assert!(
                reg_symlink.get("ssh-linked").is_none(),
                "symlinked sidebar cache file must be rejected"
            );
        }
    }

    #[test]
    fn live_activity_hints_survive_disk_reload_and_patch_session_live_updates_immediately() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut registry = SidebarMirrorRegistry::new(Some(temp.path()));
        let running = sample_session("run1", 500, true, false);
        let attention = sample_session("attn1", 400, false, true);
        let run_id = running.id.clone();
        let attn_id = attention.id.clone();
        registry.upsert(sample_mirror("ssh-live", vec![running, attention]));
        registry.flush_on_exit();

        // Fresh process reload restores recent live activity hints so the
        // sidebar does not briefly show running remote tasks as idle.
        let mut reloaded = SidebarMirrorRegistry::new(Some(temp.path()));
        let cached = reloaded.get("ssh-live").expect("reloaded mirror");
        assert!(!cached.is_live);
        assert_eq!(cached.running_session_count, 1);
        assert!(cached.attention_session_ids.contains(&attn_id));
        assert!(
            cached
                .sessions
                .iter()
                .find(|s| s.id == run_id)
                .is_some_and(|s| s.is_running)
        );
        // `strip_transient_for_cache()` itself remains pure and still strips
        // transient fields so streaming never causes disk-write storms.
        assert_eq!(cached.strip_transient_for_cache().running_session_count, 0);

        // Live WebSocket `SessionUpdated` patch flips running -> idle in place.
        let before_rev = reloaded.revision();
        let now_idle = AgentSession {
            id: run_id.clone(),
            title: "Session run1 updated".to_string(),
            project_id: ProjectId::parse("project_1").unwrap(),
            workspace_id: WorkspaceId::parse("workspace_1").unwrap(),
            workspace_root: "/home/dev/vibex".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 100,
            updated_at_ms: 900,
            last_message_at_ms: 900,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: SessionToolSettings::default(),
            transport: Default::default(),
            terminal: None,
        };
        assert!(reloaded.patch_session_live("ssh-live", &now_idle));
        assert_ne!(reloaded.revision(), before_rev);
        assert!(reloaded.is_dirty());
        let updated = reloaded.get("ssh-live").unwrap();
        assert_eq!(updated.running_session_count, 0);
        let row = updated.sessions.iter().find(|s| s.id == run_id).unwrap();
        assert!(!row.is_running);
        assert_eq!(row.title, "Session run1 updated");
    }
}
