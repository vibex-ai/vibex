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

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::Task;
use serde::{Deserialize, Serialize};
use vibex_backend::{BackendFacade, BackendResult};
use vibex_core::{
    AgentSession, AgentSessionState, ProjectId, RemoteSidebarOrganizationSnapshot, VibexSessionId,
    WorkspaceId, WorkspaceMode,
};

pub const SIDEBAR_CACHE_SCHEMA_VERSION: u32 = 1;
pub const SIDEBAR_CACHE_SUBDIR: &str = "desktop";
pub const SIDEBAR_CACHE_FILE_NAME: &str = "remote-sidebar-cache.json";
pub const MAX_CACHED_SESSIONS_PER_RUNTIME: usize = 200;
pub const MAX_CACHE_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const CACHE_FLUSH_DEBOUNCE: Duration = Duration::from_millis(2000);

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
            "closed" | "archived" => self.state.clone(),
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

impl RuntimeSidebarMirror {
    pub fn visible_session_count(&self) -> usize {
        self.sessions
            .iter()
            .filter(|session| session.is_visible_on_sidebar())
            .count()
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidebarCacheFile {
    schema_version: u32,
    mirrors: BTreeMap<String, RuntimeSidebarMirror>,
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
    let bots = facade.bot().list_bots(true).await.unwrap_or_default();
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

    let mut sessions = Vec::with_capacity(raw_sessions.len());
    let mut attention_session_ids = BTreeSet::new();
    let mut running_session_count = 0usize;
    for session in &raw_sessions {
        if bot_session_ids.contains(&session.id)
            || bot_home_workspace_ids.contains(&session.workspace_id)
            || vibex_core::is_bot_home_root_path(&session.workspace_root, None)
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
        let (visual_changed, cache_changed) = match self.mirrors.get(&mirror.runtime_id) {
            Some(prev) => (
                !prev.visually_equivalent_to(&mirror),
                !prev.cache_equivalent_to(&mirror),
            ),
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
        if mirror.organization.as_ref() == Some(&organization)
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
        let stripped: BTreeMap<String, RuntimeSidebarMirror> = self
            .mirrors
            .iter()
            .map(|(id, mirror)| (id.clone(), mirror.strip_transient_for_cache()))
            .collect();
        let file = SidebarCacheFile {
            schema_version: SIDEBAR_CACHE_SCHEMA_VERSION,
            mirrors: stripped,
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

    fn load_from_disk(&mut self) {
        let Some(path) = self.cache_path.as_deref() else {
            return;
        };
        let Ok(bytes) = fs::read(path) else {
            return;
        };
        if bytes.len() > MAX_CACHE_FILE_BYTES {
            return;
        }
        let Ok(parsed) = serde_json::from_slice::<SidebarCacheFile>(&bytes) else {
            return;
        };
        if parsed.schema_version != SIDEBAR_CACHE_SCHEMA_VERSION {
            return;
        }
        self.mirrors = parsed
            .mirrors
            .into_iter()
            .map(|(id, mirror)| {
                let mut cleaned = mirror.strip_transient_for_cache();
                cleaned.sanitize_bot_homes();
                (id, cleaned)
            })
            .collect();
    }
}

/// Atomically writes `bytes` to `path` using a sibling `.tmp` file + rename.
pub fn write_cache_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if bytes.len() > MAX_CACHE_FILE_BYTES {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut file = fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)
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
}
