//! Multi-instance aggregated sidebar projection, composite scoped identifiers,
//! cross-machine "Waiting for you" aggregation, and relative offline-age labels.
//!
//! Pure data/projection layer with zero GPUI rendering code so it stays fast,
//! deterministic, and unit-testable outside `app.rs`.

use std::collections::{BTreeMap, BTreeSet};

use gpui::SharedString;
use vibex_core::{ProjectId, VibexSessionId, WorkspaceId};
use vibex_desktop_model::{SidebarRuntimeScope, SidebarUiState};
use vibex_topbar_ui::RuntimeOsKind;

use crate::locale;
use crate::remote_client::LOCAL_RUNTIME_ID;
use crate::sidebar_mirror::{
    RuntimeSidebarMirror, SidebarMirrorRegistry, SidebarProjectMirror, SidebarSessionMirror,
};

/// Composite identifier scoped to a specific runtime instance.
///
/// Prevents ID collisions when two instances share cloned data directories,
/// restored backups, or a local + loopback SSH pair targeting the same host.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScopedId<T> {
    pub runtime_id: String,
    pub id: T,
}

impl<T> ScopedId<T> {
    pub fn new(runtime_id: impl Into<String>, id: T) -> Self {
        Self {
            runtime_id: runtime_id.into(),
            id,
        }
    }
}

pub type ScopedProjectId = ScopedId<ProjectId>;
pub type ScopedWorkspaceId = ScopedId<WorkspaceId>;
pub type ScopedSessionId = ScopedId<VibexSessionId>;

/// Builds a collision-free GPUI element ID prefixed by `runtime_id`.
pub fn scoped_element_id(prefix: &str, runtime_id: &str, id: &str) -> SharedString {
    SharedString::from(format!("{prefix}:{runtime_id}:{id}"))
}

/// Resolved target of `Cmd/Ctrl + 1..=9` in multi-instance mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeShortcutAction {
    Single(String),
    Online,
    All,
}

/// Maps `Cmd/Ctrl + 1..=9` to either a single instance (`1` = local, `2..=7` =
/// remotes in order) or aggregated scopes (`8` = Online, `9` = All).
pub fn resolve_runtime_shortcut<'a>(
    digit: usize,
    remote_ids: impl IntoIterator<Item = &'a str>,
) -> Option<RuntimeShortcutAction> {
    let remotes: Vec<&str> = remote_ids.into_iter().collect();
    if remotes.is_empty() {
        return None;
    }
    match digit {
        1 => Some(RuntimeShortcutAction::Single(LOCAL_RUNTIME_ID.to_string())),
        2..=7 => remotes
            .get(digit - 2)
            .map(|id| RuntimeShortcutAction::Single((*id).to_string())),
        8 => Some(RuntimeShortcutAction::Online),
        9 => Some(RuntimeShortcutAction::All),
        _ => None,
    }
}

/// Formats a concise localized relative age label for an offline runtime
/// (e.g. `"Offline · 12m ago"` / `"离线 · 12 分钟前"`).
pub fn format_offline_relative_age(last_seen_ms: i64, now_ms: i64) -> String {
    let elapsed_secs = now_ms.saturating_sub(last_seen_ms).max(0) / 1_000;
    if elapsed_secs < 60 {
        locale::text("Offline · just now", "离线 · 刚刚", "離線 · 剛剛").to_string()
    } else if elapsed_secs < 3_600 {
        let mins = elapsed_secs / 60;
        locale::text("Offline · {}m ago", "离线 · {} 分钟前", "離線 · {} 分鐘前")
            .replace("{}", &mins.to_string())
    } else if elapsed_secs < 86_400 {
        let hours = elapsed_secs / 3_600;
        locale::text("Offline · {}h ago", "离线 · {} 小时前", "離線 · {} 小時前")
            .replace("{}", &hours.to_string())
    } else {
        let days = elapsed_secs / 86_400;
        locale::text("Offline · {}d ago", "离线 · {} 天前", "離線 · {} 天前")
            .replace("{}", &days.to_string())
    }
}

/// Runtime metadata passed into [`build_aggregated_sidebar_model`].
#[derive(Debug, Clone)]
pub struct RuntimeDescriptor {
    pub runtime_id: String,
    pub authority_key: String,
    pub display_name: String,
    pub is_local: bool,
    pub os_kind: RuntimeOsKind,
    pub is_online: bool,
    pub is_connecting: bool,
    pub needs_attention_home_conflict: bool,
    pub route_badge: Option<String>,
    pub last_online_at_ms: Option<i64>,
}

/// One item in the cross-instance "Waiting for you" ("等你处理") summary band.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossInstanceAttentionItem {
    pub scoped_session_id: ScopedSessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub runtime_name: String,
    pub is_local: bool,
    pub title: String,
    pub agent_id: String,
    pub is_error: bool,
    pub updated_at_ms: i64,
    pub is_selected: bool,
}

impl CrossInstanceAttentionItem {
    /// Denoising rule: remote items carry a compact host pill; local items do
    /// not, because the local machine is the implicit baseline.
    pub fn show_host_pill(&self) -> bool {
        !self.is_local
    }
}

/// One session row inside an [`AggregatedProjectGroup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregatedSessionRow {
    pub scoped_session_id: ScopedSessionId,
    pub workspace_id: WorkspaceId,
    pub project_id: ProjectId,
    pub title: String,
    pub agent_id: String,
    pub is_running: bool,
    pub needs_attention: bool,
    pub is_error: bool,
    pub updated_at_ms: i64,
    pub is_selected: bool,
}

/// One project group inside an [`AggregatedRuntimeSection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregatedProjectGroup {
    pub scoped_project_id: ScopedProjectId,
    pub name: String,
    pub root_path: String,
    pub collapsed: bool,
    pub sessions: Vec<AggregatedSessionRow>,
    pub latest_activity_ms: i64,
}

/// One collapsible, draggable instance section in aggregated sidebar mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregatedRuntimeSection {
    pub runtime_id: String,
    pub authority_key: String,
    pub display_name: String,
    pub is_local: bool,
    pub os_kind: RuntimeOsKind,
    pub is_online: bool,
    pub is_connecting: bool,
    pub needs_attention_home_conflict: bool,
    pub route_badge: Option<String>,
    pub offline_relative_label: Option<String>,
    pub collapsed: bool,
    pub attention_count: usize,
    pub running_count: usize,
    pub total_session_count: usize,
    pub projects: Vec<AggregatedProjectGroup>,
}

/// Complete aggregated sidebar view model rendered when scope is `All` or `Online`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AggregatedSidebarModel {
    pub attention_items: Vec<CrossInstanceAttentionItem>,
    pub sections: Vec<AggregatedRuntimeSection>,
    pub online_count: usize,
    pub total_count: usize,
}

/// Pre-aggregated counts and attention items for the focal runtime, computed
/// directly from live workbench state without cloning its workspaces, projects,
/// or sessions into a throwaway [`RuntimeSidebarMirror`].
#[derive(Debug, Clone, Default)]
pub struct FocalSidebarSummary {
    pub attention_count: usize,
    pub running_count: usize,
    pub total_session_count: usize,
    pub attention_items: Vec<CrossInstanceAttentionItem>,
}

/// Projects all visible runtimes into an [`AggregatedSidebarModel`].
#[allow(clippy::too_many_arguments)]
pub fn build_aggregated_sidebar_model(
    scope: &SidebarRuntimeScope,
    descriptors: &[RuntimeDescriptor],
    active_authority_id: &str,
    selected_session_id: Option<&VibexSessionId>,
    focal_mirror: &RuntimeSidebarMirror,
    mirrors: &SidebarMirrorRegistry,
    sidebar_ui: &SidebarUiState,
    now_ms: i64,
) -> AggregatedSidebarModel {
    build_aggregated_sidebar_model_impl(
        scope,
        descriptors,
        active_authority_id,
        selected_session_id,
        Some(focal_mirror),
        None,
        mirrors,
        sidebar_ui,
        now_ms,
        true,
    )
}

/// Fast-path summary projection for sidebar render frames.
///
/// Populates every section's counts, badges, offline labels, and cross-instance
/// `attention_items` without allocating or sorting `section.projects`, and
/// accepts a pre-aggregated [`FocalSidebarSummary`] so the focal runtime never
/// deep-clones all of its workspaces and sessions on every render.
#[allow(clippy::too_many_arguments)]
pub fn build_aggregated_sidebar_summary_model(
    scope: &SidebarRuntimeScope,
    descriptors: &[RuntimeDescriptor],
    active_authority_id: &str,
    selected_session_id: Option<&VibexSessionId>,
    focal_summary: Option<&FocalSidebarSummary>,
    mirrors: &SidebarMirrorRegistry,
    sidebar_ui: &SidebarUiState,
    now_ms: i64,
) -> AggregatedSidebarModel {
    build_aggregated_sidebar_model_impl(
        scope,
        descriptors,
        active_authority_id,
        selected_session_id,
        None,
        focal_summary,
        mirrors,
        sidebar_ui,
        now_ms,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_aggregated_sidebar_model_impl(
    scope: &SidebarRuntimeScope,
    descriptors: &[RuntimeDescriptor],
    active_authority_id: &str,
    selected_session_id: Option<&VibexSessionId>,
    focal_mirror: Option<&RuntimeSidebarMirror>,
    focal_summary: Option<&FocalSidebarSummary>,
    mirrors: &SidebarMirrorRegistry,
    sidebar_ui: &SidebarUiState,
    now_ms: i64,
    include_projects: bool,
) -> AggregatedSidebarModel {
    let total_count = descriptors.len();
    let online_count = descriptors
        .iter()
        .filter(|d| d.is_local || d.is_online)
        .count();

    let by_id: BTreeMap<&str, &RuntimeDescriptor> = descriptors
        .iter()
        .map(|d| (d.runtime_id.as_str(), d))
        .collect();
    let available_ids: Vec<String> = descriptors.iter().map(|d| d.runtime_id.clone()).collect();
    let ordered_ids = sidebar_ui.ordered_runtime_ids(&available_ids);

    let mut attention_items = Vec::new();
    let mut sections = Vec::new();

    for runtime_id in ordered_ids {
        let Some(desc) = by_id.get(runtime_id.as_str()).copied() else {
            continue;
        };
        let is_effectively_online = desc.is_local || desc.is_online;

        match scope {
            SidebarRuntimeScope::Single {
                runtime_id: target_id,
            } if target_id != &desc.runtime_id => continue,
            SidebarRuntimeScope::Online if !is_effectively_online => continue,
            _ => {}
        }

        let mirror: Option<&RuntimeSidebarMirror> = if desc.runtime_id == active_authority_id {
            focal_mirror.or_else(|| mirrors.get(&desc.runtime_id))
        } else {
            mirrors.get(&desc.runtime_id)
        };

        let (projects, attention_count, running_count, total_session_count) = if !include_projects
            && desc.runtime_id == active_authority_id
            && let Some(summary) = focal_summary
        {
            if is_effectively_online {
                attention_items.extend(summary.attention_items.iter().cloned());
                (
                    Vec::new(),
                    summary.attention_count,
                    summary.running_count,
                    summary.total_session_count,
                )
            } else {
                (Vec::new(), 0, 0, summary.total_session_count)
            }
        } else if let Some(mirror) = mirror {
            if include_projects {
                let arrangement = sidebar_ui.arrangement_for(&desc.authority_key);
                project_mirror_groups(
                    desc,
                    mirror,
                    is_effectively_online,
                    active_authority_id,
                    selected_session_id,
                    &arrangement.collapsed_project_ids,
                    &mut attention_items,
                )
            } else {
                let (attention_count, running_count, total_session_count) = summarize_mirror_counts(
                    desc,
                    mirror,
                    is_effectively_online,
                    active_authority_id,
                    selected_session_id,
                    &mut attention_items,
                );
                (
                    Vec::new(),
                    attention_count,
                    running_count,
                    total_session_count,
                )
            }
        } else {
            (Vec::new(), 0, 0, 0)
        };

        let offline_relative_label = if !is_effectively_online {
            let last_seen = desc
                .last_online_at_ms
                .or_else(|| mirror.and_then(|m| m.synced_at_ms));
            last_seen.map(|ts| format_offline_relative_age(ts, now_ms))
        } else {
            None
        };

        sections.push(AggregatedRuntimeSection {
            runtime_id: desc.runtime_id.clone(),
            authority_key: desc.authority_key.clone(),
            display_name: desc.display_name.clone(),
            is_local: desc.is_local,
            os_kind: desc.os_kind,
            is_online: is_effectively_online,
            is_connecting: desc.is_connecting,
            needs_attention_home_conflict: desc.needs_attention_home_conflict,
            route_badge: desc.route_badge.clone(),
            offline_relative_label,
            collapsed: sidebar_ui.is_runtime_collapsed(&desc.runtime_id),
            attention_count,
            running_count,
            total_session_count,
            projects,
        });
    }

    attention_items.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.scoped_session_id.cmp(&b.scoped_session_id))
    });

    AggregatedSidebarModel {
        attention_items,
        sections,
        online_count,
        total_count,
    }
}

fn summarize_mirror_counts(
    desc: &RuntimeDescriptor,
    mirror: &RuntimeSidebarMirror,
    is_online: bool,
    active_authority_id: &str,
    selected_session_id: Option<&VibexSessionId>,
    attention_out: &mut Vec<CrossInstanceAttentionItem>,
) -> (usize, usize, usize) {
    let mut attention_count = 0usize;
    let mut running_count = 0usize;
    let mut total_session_count = 0usize;

    for session in &mirror.sessions {
        if !session.is_visible_on_sidebar() {
            continue;
        }
        total_session_count += 1;
        let is_selected =
            active_authority_id == desc.runtime_id && selected_session_id == Some(&session.id);
        let live_running = is_online && session.is_running;
        let live_attention = is_online
            && (session.needs_attention || mirror.attention_session_ids.contains(&session.id));
        let is_error = is_online && session.state == "error";

        if live_running {
            running_count += 1;
        }
        if live_attention {
            attention_count += 1;
            attention_out.push(CrossInstanceAttentionItem {
                scoped_session_id: ScopedId::new(desc.runtime_id.clone(), session.id.clone()),
                workspace_id: session.workspace_id.clone(),
                project_id: session.project_id.clone(),
                runtime_name: desc.display_name.clone(),
                is_local: desc.is_local,
                title: session.title.clone(),
                agent_id: session.agent_id.clone(),
                is_error,
                updated_at_ms: session.updated_at_ms,
                is_selected,
            });
        }
    }

    (attention_count, running_count, total_session_count)
}

fn project_mirror_groups(
    desc: &RuntimeDescriptor,
    mirror: &RuntimeSidebarMirror,
    is_online: bool,
    active_authority_id: &str,
    selected_session_id: Option<&VibexSessionId>,
    collapsed_projects: &BTreeSet<String>,
    attention_out: &mut Vec<CrossInstanceAttentionItem>,
) -> (Vec<AggregatedProjectGroup>, usize, usize, usize) {
    let project_index: BTreeMap<&str, &SidebarProjectMirror> =
        mirror.projects.iter().map(|p| (p.id.as_str(), p)).collect();

    let mut grouped: BTreeMap<String, Vec<&SidebarSessionMirror>> = BTreeMap::new();
    let mut attention_count = 0usize;
    let mut running_count = 0usize;
    let mut total_session_count = 0usize;

    for session in &mirror.sessions {
        if !session.is_visible_on_sidebar() {
            continue;
        }
        total_session_count += 1;
        let is_selected =
            active_authority_id == desc.runtime_id && selected_session_id == Some(&session.id);
        let live_running = is_online && session.is_running;
        let live_attention = is_online
            && (session.needs_attention || mirror.attention_session_ids.contains(&session.id));
        let is_error = is_online && session.state == "error";

        if live_running {
            running_count += 1;
        }
        if live_attention {
            attention_count += 1;
            attention_out.push(CrossInstanceAttentionItem {
                scoped_session_id: ScopedId::new(desc.runtime_id.clone(), session.id.clone()),
                workspace_id: session.workspace_id.clone(),
                project_id: session.project_id.clone(),
                runtime_name: desc.display_name.clone(),
                is_local: desc.is_local,
                title: session.title.clone(),
                agent_id: session.agent_id.clone(),
                is_error,
                updated_at_ms: session.updated_at_ms,
                is_selected,
            });
        }

        grouped
            .entry(session.project_id.as_str().to_string())
            .or_default()
            .push(session);
    }

    let mut projects = Vec::with_capacity(grouped.len());
    for (project_id_str, mut raw_sessions) in grouped {
        raw_sessions.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
        let latest_activity_ms = raw_sessions
            .first()
            .map(|s| s.updated_at_ms)
            .unwrap_or_default();
        let meta = project_index.get(project_id_str.as_str()).copied();
        let project_id = meta
            .map(|p| p.id.clone())
            .unwrap_or_else(|| raw_sessions[0].project_id.clone());
        let name = meta
            .map(|p| p.name.clone())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| project_id_str.clone());
        let root_path = meta.map(|p| p.root_path.clone()).unwrap_or_default();

        let sessions = raw_sessions
            .into_iter()
            .map(|s| {
                let is_selected =
                    active_authority_id == desc.runtime_id && selected_session_id == Some(&s.id);
                let live_attention = is_online
                    && (s.needs_attention || mirror.attention_session_ids.contains(&s.id));
                AggregatedSessionRow {
                    scoped_session_id: ScopedId::new(desc.runtime_id.clone(), s.id.clone()),
                    workspace_id: s.workspace_id.clone(),
                    project_id: s.project_id.clone(),
                    title: s.title.clone(),
                    agent_id: s.agent_id.clone(),
                    is_running: is_online && s.is_running,
                    needs_attention: live_attention,
                    is_error: is_online && s.state == "error",
                    updated_at_ms: s.updated_at_ms,
                    is_selected,
                }
            })
            .collect();

        projects.push(AggregatedProjectGroup {
            scoped_project_id: ScopedId::new(desc.runtime_id.clone(), project_id),
            name,
            root_path,
            collapsed: collapsed_projects.contains(project_id_str.as_str()),
            sessions,
            latest_activity_ms,
        });
    }

    projects.sort_by(|a, b| {
        b.latest_activity_ms
            .cmp(&a.latest_activity_ms)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    (
        projects,
        attention_count,
        running_count,
        total_session_count,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidebar_mirror::{SidebarProjectMirror, SidebarWorkspaceMirror};

    #[allow(clippy::too_many_arguments)]
    fn sample_mirror(
        runtime_id: &str,
        display_name: &str,
        project_id: &str,
        session_id: &str,
        title: &str,
        needs_attention: bool,
        is_running: bool,
        updated_at_ms: i64,
    ) -> RuntimeSidebarMirror {
        let pid = ProjectId::parse(project_id).unwrap();
        let wid = WorkspaceId::parse("workspace_shared").unwrap();
        let sid = VibexSessionId::parse(session_id).unwrap();
        let mut attention_session_ids = BTreeSet::new();
        if needs_attention {
            attention_session_ids.insert(sid.clone());
        }
        RuntimeSidebarMirror {
            runtime_id: runtime_id.to_string(),
            display_name: display_name.to_string(),
            is_live: true,
            synced_at_ms: Some(updated_at_ms),
            projects: vec![SidebarProjectMirror {
                id: pid.clone(),
                name: "vibex".to_string(),
                root_path: "/home/dev/vibex".to_string(),
            }],
            workspaces: vec![SidebarWorkspaceMirror {
                id: wid.clone(),
                project_id: pid.clone(),
                root_path: "/home/dev/vibex".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![SidebarSessionMirror {
                id: sid,
                workspace_id: wid,
                project_id: pid,
                title: title.to_string(),
                agent_id: "codex".to_string(),
                state: if needs_attention {
                    "needs_input".to_string()
                } else if is_running {
                    "running".to_string()
                } else {
                    "idle".to_string()
                },
                created_at_ms: 1_000,
                updated_at_ms,
                last_message_at_ms: Some(updated_at_ms),
                archived_at_ms: None,
                deleted_at_ms: None,
                needs_attention,
                is_running,
            }],
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids,
            running_session_count: usize::from(is_running),
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        }
    }

    #[test]
    fn online_and_all_scopes_filter_correctly_and_merge_attention_with_denoised_pills() {
        let local_mirror = sample_mirror(
            "local",
            "My Mac",
            "project_same",
            "session_same",
            "Local approval",
            true,
            false,
            2_000,
        );
        let mut registry = SidebarMirrorRegistry::new(None);
        registry.upsert(sample_mirror(
            "ssh-gpu",
            "gpu-server",
            "project_same",
            "session_same",
            "Remote CUDA compile",
            true,
            true,
            3_000,
        ));
        registry.upsert(sample_mirror(
            "ssh-offline",
            "prod-staging",
            "project_deploy",
            "session_deploy",
            "Cached deploy",
            true,
            false,
            1_000,
        ));
        registry.mark_offline("ssh-offline");

        let descriptors = vec![
            RuntimeDescriptor {
                runtime_id: "local".into(),
                authority_key: "local".into(),
                display_name: "My Mac".into(),
                is_local: true,
                os_kind: RuntimeOsKind::MacOs,
                is_online: true,
                is_connecting: false,
                needs_attention_home_conflict: false,
                route_badge: None,
                last_online_at_ms: None,
            },
            RuntimeDescriptor {
                runtime_id: "ssh-gpu".into(),
                authority_key: "remote:gpu".into(),
                display_name: "gpu-server".into(),
                is_local: false,
                os_kind: RuntimeOsKind::Linux,
                is_online: true,
                is_connecting: false,
                needs_attention_home_conflict: false,
                route_badge: Some("SSH".into()),
                last_online_at_ms: Some(3_000),
            },
            RuntimeDescriptor {
                runtime_id: "ssh-offline".into(),
                authority_key: "remote:offline".into(),
                display_name: "prod-staging".into(),
                is_local: false,
                os_kind: RuntimeOsKind::Linux,
                is_online: false,
                is_connecting: false,
                needs_attention_home_conflict: false,
                route_badge: Some("SSH".into()),
                last_online_at_ms: Some(1_000),
            },
        ];

        let mut sidebar_ui = SidebarUiState::default();
        sidebar_ui.toggle_runtime_collapsed("ssh-gpu");
        let selected = VibexSessionId::parse("session_same").unwrap();

        // Online scope hides ssh-offline and reports online_count = 2.
        let online_model = build_aggregated_sidebar_model(
            &SidebarRuntimeScope::Online,
            &descriptors,
            "local",
            Some(&selected),
            &local_mirror,
            &registry,
            &sidebar_ui,
            10 * 60 * 1_000,
        );
        assert_eq!(online_model.total_count, 3);
        assert_eq!(online_model.online_count, 2);
        assert_eq!(online_model.sections.len(), 2);
        assert_eq!(online_model.sections[0].runtime_id, "local");
        assert_eq!(online_model.sections[1].runtime_id, "ssh-gpu");
        assert!(online_model.sections[1].collapsed);
        assert_eq!(online_model.sections[1].attention_count, 1);
        assert_eq!(online_model.sections[1].running_count, 1);

        // Identical UUID across local & ssh-gpu must only mark focal local row selected.
        assert!(online_model.sections[0].projects[0].sessions[0].is_selected);
        assert!(!online_model.sections[1].projects[0].sessions[0].is_selected);
        assert_ne!(
            scoped_element_id("row", "local", "session_same"),
            scoped_element_id("row", "ssh-gpu", "session_same")
        );

        // Waiting-for-you merges both online items sorted newest first,
        // showing host pill ONLY for remote items.
        assert_eq!(online_model.attention_items.len(), 2);
        assert_eq!(
            online_model.attention_items[0].scoped_session_id.runtime_id,
            "ssh-gpu"
        );
        assert!(online_model.attention_items[0].show_host_pill());
        assert_eq!(
            online_model.attention_items[1].scoped_session_id.runtime_id,
            "local"
        );
        assert!(!online_model.attention_items[1].show_host_pill());

        // All scope includes offline cached runtime with relative offline age
        // and does not leak stale attention items from offline machines.
        let all_model = build_aggregated_sidebar_model(
            &SidebarRuntimeScope::All,
            &descriptors,
            "local",
            Some(&selected),
            &local_mirror,
            &registry,
            &sidebar_ui,
            10 * 60 * 1_000,
        );
        assert_eq!(all_model.sections.len(), 3);
        assert!(!all_model.sections[2].is_online);
        assert!(all_model.sections[2].offline_relative_label.is_some());
        assert_eq!(all_model.sections[2].total_session_count, 1);
        assert_eq!(all_model.attention_items.len(), 2);
    }

    #[test]
    fn runtime_shortcuts_map_digits_including_online_and_all() {
        let remotes = ["ssh-gpu", "wsl-ubuntu"];
        assert_eq!(
            resolve_runtime_shortcut(1, remotes.iter().copied()),
            Some(RuntimeShortcutAction::Single("local".to_string()))
        );
        assert_eq!(
            resolve_runtime_shortcut(2, remotes.iter().copied()),
            Some(RuntimeShortcutAction::Single("ssh-gpu".to_string()))
        );
        assert_eq!(
            resolve_runtime_shortcut(3, remotes.iter().copied()),
            Some(RuntimeShortcutAction::Single("wsl-ubuntu".to_string()))
        );
        assert_eq!(resolve_runtime_shortcut(4, remotes.iter().copied()), None);
        assert_eq!(
            resolve_runtime_shortcut(8, remotes.iter().copied()),
            Some(RuntimeShortcutAction::Online)
        );
        assert_eq!(
            resolve_runtime_shortcut(9, remotes.iter().copied()),
            Some(RuntimeShortcutAction::All)
        );
        // No remotes -> shortcuts inactive.
        let empty: [&str; 0] = [];
        assert_eq!(resolve_runtime_shortcut(8, empty.iter().copied()), None);
    }

    #[test]
    fn offline_relative_age_formats_all_time_buckets() {
        let now = 1_000_000_000_i64;
        assert!(format_offline_relative_age(now - 10_000, now).contains("just now"));
        assert!(format_offline_relative_age(now - 5 * 60_000, now).contains("5m"));
        assert!(format_offline_relative_age(now - 3 * 3_600_000, now).contains("3h"));
        assert!(format_offline_relative_age(now - 2 * 86_400_000, now).contains("2d"));
    }

    #[test]
    fn summary_model_matches_counts_and_attention_without_building_project_groups() {
        let local_mirror = sample_mirror(
            "local",
            "Local",
            "project_a",
            "session_a1",
            "Session s1",
            true,
            false,
            500,
        );
        let remote_mirror = sample_mirror(
            "ssh-gpu",
            "GPU Box",
            "project_a",
            "session_a1",
            "Remote s1",
            true,
            true,
            700,
        );
        let mut registry = SidebarMirrorRegistry::new(None);
        registry.upsert(remote_mirror);

        let descriptors = vec![
            RuntimeDescriptor {
                runtime_id: "local".into(),
                authority_key: "local".into(),
                display_name: "Local".into(),
                is_local: true,
                os_kind: RuntimeOsKind::Linux,
                is_online: true,
                is_connecting: false,
                needs_attention_home_conflict: false,
                route_badge: None,
                last_online_at_ms: None,
            },
            RuntimeDescriptor {
                runtime_id: "ssh-gpu".into(),
                authority_key: "remote:gpu".into(),
                display_name: "GPU Box".into(),
                is_local: false,
                os_kind: RuntimeOsKind::Linux,
                is_online: true,
                is_connecting: false,
                needs_attention_home_conflict: false,
                route_badge: Some("SSH".into()),
                last_online_at_ms: Some(700),
            },
        ];
        let sidebar_ui = SidebarUiState::default();
        let selected = VibexSessionId::parse("session_a1").unwrap();

        let full = build_aggregated_sidebar_model(
            &SidebarRuntimeScope::All,
            &descriptors,
            "local",
            Some(&selected),
            &local_mirror,
            &registry,
            &sidebar_ui,
            1_000,
        );
        let focal_summary = FocalSidebarSummary {
            attention_count: 1,
            running_count: 0,
            total_session_count: 1,
            attention_items: vec![CrossInstanceAttentionItem {
                scoped_session_id: ScopedId::new("local", selected.clone()),
                workspace_id: local_mirror.workspaces[0].id.clone(),
                project_id: ProjectId::parse("project_a").unwrap(),
                runtime_name: "Local".to_string(),
                is_local: true,
                title: "Session s1".to_string(),
                agent_id: "codex".to_string(),
                is_error: false,
                updated_at_ms: 500,
                is_selected: true,
            }],
        };
        let summary = build_aggregated_sidebar_summary_model(
            &SidebarRuntimeScope::All,
            &descriptors,
            "local",
            Some(&selected),
            Some(&focal_summary),
            &registry,
            &sidebar_ui,
            1_000,
        );

        assert_eq!(summary.online_count, full.online_count);
        assert_eq!(summary.total_count, full.total_count);
        assert_eq!(summary.attention_items, full.attention_items);
        assert_eq!(summary.sections.len(), full.sections.len());
        for (sum_sec, full_sec) in summary.sections.iter().zip(full.sections.iter()) {
            assert_eq!(sum_sec.runtime_id, full_sec.runtime_id);
            assert_eq!(sum_sec.attention_count, full_sec.attention_count);
            assert_eq!(sum_sec.running_count, full_sec.running_count);
            assert_eq!(sum_sec.total_session_count, full_sec.total_session_count);
            assert!(
                sum_sec.projects.is_empty(),
                "summary fast path should skip allocating unused project groups"
            );
        }
    }
}
