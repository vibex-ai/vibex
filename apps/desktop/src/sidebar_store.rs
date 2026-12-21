//! Per-runtime sidebar synchronization state, independent remote mutation
//! queues, and isolated projection caches keyed by `runtime_id`.
//!
//! Decouples sidebar mutation draining and projection invalidation from the
//! single-focal center workbench: switching the active workbench between
//! runtimes never discards queued or in-flight sidebar mutations for another
//! online runtime and never evicts other runtimes' cached projections.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use gpui::{SharedString, Task};
use vibex_core::RemoteSidebarOrganizationMutation;
use vibex_desktop_model::{SidebarOrganizationView, SidebarProjectProjection};

/// Per-runtime rendering context passed through the unified sidebar tree
/// (`render_sidebar_root_children` -> `render_sidebar_session`).
///
/// Every sidebar renderer reads runtime identity, editability, organization
/// layout, collapse/pin state, and scoped GPUI element IDs from this context
/// rather than hardcoding the single-focal workbench authority.
#[derive(Debug, Clone)]
pub struct SidebarRuntimeRenderContext {
    pub runtime_id: String,
    pub authority_key: String,
    pub is_focal: bool,
    pub editable: bool,
    pub org_view: SidebarOrganizationView,
}

impl SidebarRuntimeRenderContext {
    /// Returns a GPUI `ElementId` / hover-group key scoped by `runtime_id` so
    /// identical project/folder/group/session IDs across different instances
    /// never collide in GPUI element identity or hover state, and stay stable
    /// when focus switches between runtimes.
    pub fn scoped_id(&self, prefix: &str, item: &str) -> SharedString {
        format!("{prefix}-{}-{item}", self.runtime_id).into()
    }

    /// Scopes an already-formatted GPUI element ID string by `runtime_id`.
    pub fn scoped_raw_id(&self, id: impl AsRef<str>) -> SharedString {
        format!("{}:{}", self.runtime_id, id.as_ref()).into()
    }

    /// Returns a hover-animation key scoped by `runtime_id`.
    pub fn scoped_hover_target(&self, item: &str) -> String {
        format!("{}:{item}", self.runtime_id)
    }

    /// Returns a debug selector that preserves existing single-instance
    /// test selectors for the focal runtime while disambiguating non-focal
    /// runtimes by `runtime_id`.
    pub fn debug_selector(&self, prefix: &str, item: &str) -> String {
        if self.is_focal {
            format!("{prefix}-{item}")
        } else {
            format!("{prefix}-{}-{item}", self.runtime_id)
        }
    }

    pub fn project_auto_continue_enabled(&self, project_id: &str) -> bool {
        if self.org_view.auto_continue_project_ids.contains(project_id) {
            return true;
        }
        if self
            .org_view
            .auto_continue_disabled_project_ids
            .contains(project_id)
        {
            return false;
        }
        self.org_view.auto_continue_enabled_by_default
    }

    pub fn session_auto_continue_enabled(&self, session_id: &str, project_id: &str) -> bool {
        if self.org_view.auto_continue_session_ids.contains(session_id) {
            return true;
        }
        if let Some(&override_val) = self
            .org_view
            .auto_continue_session_overrides
            .get(session_id)
        {
            return override_val;
        }
        self.project_auto_continue_enabled(project_id)
    }

    pub fn session_auto_continue_paused(&self, session_id: &str) -> bool {
        self.org_view
            .auto_continue_paused_session_ids
            .contains(session_id)
    }

    pub fn next_scheduled_message_at(&self, session_id: &str) -> Option<i64> {
        self.org_view
            .scheduled_sends
            .iter()
            .filter(|send| send.session_id == session_id)
            .map(|send| send.scheduled_at_ms)
            .min()
    }

    pub fn group_ids_for_project(&self, project_id: &str) -> Vec<String> {
        self.org_view
            .organization
            .groups_for_project(project_id)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    pub fn group_ids_for_workspace(&self, project_id: &str, workspace_id: &str) -> Vec<String> {
        self.org_view
            .organization
            .groups_for_workspace(project_id, workspace_id)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }
}

/// One optimistically applied remote sidebar organization mutation waiting to
/// be sent serially to its target runtime.
#[derive(Debug, Clone)]
pub struct PendingRemoteSidebarMutation {
    pub mutation: RemoteSidebarOrganizationMutation,
    pub authority_key: String,
    pub local_created_folder_id: Option<String>,
    pub local_created_group_id: Option<String>,
    pub local_enqueued_message_id: Option<u64>,
}

/// Cached unfiltered sidebar projection for one runtime instance.
pub struct RuntimeSidebarProjectionCache {
    pub revision: u64,
    pub groups: Rc<Vec<SidebarProjectProjection>>,
}

/// Independent sidebar synchronization and projection state for a single
/// runtime (`local` or a paired remote runtime).
#[derive(Default)]
pub struct RuntimeSidebarSyncState {
    pub organization_revision: Option<u64>,
    pub queue_sync_disabled: bool,
    pub deferred_snapshot_refresh: bool,
    pub pending_mutations: VecDeque<PendingRemoteSidebarMutation>,
    pub mutation_task: Option<Task<()>>,
    pub sync_generation: u64,
    pub mutation_epoch: u64,
    pub projection_revision: u64,
    pub projection_cache: Option<RuntimeSidebarProjectionCache>,
}

impl RuntimeSidebarSyncState {
    /// Returns `true` while this runtime has queued or in-flight mutations,
    /// acting as an anti-rebound barrier against stale mirror snapshots.
    pub fn has_in_flight_mutations(&self) -> bool {
        !self.pending_mutations.is_empty() || self.mutation_task.is_some()
    }

    /// Invalidates only this runtime's cached projection.
    pub fn invalidate_projection(&mut self) -> u64 {
        self.projection_revision = self.projection_revision.wrapping_add(1);
        self.projection_cache = None;
        self.projection_revision
    }

    /// Returns the cached unfiltered projection when its revision is current.
    pub fn cached_projection(&self) -> Option<Rc<Vec<SidebarProjectProjection>>> {
        self.projection_cache
            .as_ref()
            .filter(|cache| cache.revision == self.projection_revision)
            .map(|cache| cache.groups.clone())
    }

    /// Stores the unfiltered projection for the current revision.
    pub fn store_projection(&mut self, groups: Rc<Vec<SidebarProjectProjection>>) {
        self.projection_cache = Some(RuntimeSidebarProjectionCache {
            revision: self.projection_revision,
            groups,
        });
    }

    /// Resets remote sync tasks and queued mutations for this runtime when its
    /// transport disconnects or is explicitly paused.
    pub fn reset_sync(&mut self) {
        self.sync_generation = self.sync_generation.wrapping_add(1);
        self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
        self.organization_revision = None;
        self.queue_sync_disabled = false;
        self.deferred_snapshot_refresh = false;
        self.pending_mutations.clear();
        self.mutation_task = None;
    }
}

/// Registry of per-runtime sidebar synchronization queues and isolated
/// projection caches.
#[derive(Default)]
pub struct RuntimeSidebarStore {
    entries: BTreeMap<String, RuntimeSidebarSyncState>,
}

impl RuntimeSidebarStore {
    pub fn get(&self, runtime_id: &str) -> Option<&RuntimeSidebarSyncState> {
        self.entries.get(runtime_id)
    }

    pub fn entry_mut(&mut self, runtime_id: &str) -> &mut RuntimeSidebarSyncState {
        self.entries.entry(runtime_id.to_string()).or_default()
    }

    pub fn enqueue_mutation(
        &mut self,
        runtime_id: &str,
        pending: PendingRemoteSidebarMutation,
    ) -> u64 {
        let entry = self.entry_mut(runtime_id);
        entry.mutation_epoch = entry.mutation_epoch.wrapping_add(1);
        entry.pending_mutations.push_back(pending);
        entry.mutation_epoch
    }

    pub fn pop_next_mutation(&mut self, runtime_id: &str) -> Option<PendingRemoteSidebarMutation> {
        self.entries
            .get_mut(runtime_id)
            .and_then(|entry| entry.pending_mutations.pop_front())
    }

    pub fn has_in_flight_mutations(&self, runtime_id: &str) -> bool {
        self.entries
            .get(runtime_id)
            .is_some_and(RuntimeSidebarSyncState::has_in_flight_mutations)
    }

    pub fn has_pending_mutations(&self, runtime_id: &str) -> bool {
        self.entries
            .get(runtime_id)
            .is_some_and(|entry| !entry.pending_mutations.is_empty())
    }

    pub fn mutation_task_active(&self, runtime_id: &str) -> bool {
        self.entries
            .get(runtime_id)
            .is_some_and(|entry| entry.mutation_task.is_some())
    }

    pub fn set_mutation_task(&mut self, runtime_id: &str, task: Option<Task<()>>) {
        if let Some(task) = task {
            self.entry_mut(runtime_id).mutation_task = Some(task);
        } else if let Some(entry) = self.entries.get_mut(runtime_id) {
            entry.mutation_task = None;
        }
    }

    pub fn sync_generation(&self, runtime_id: &str) -> u64 {
        self.entries
            .get(runtime_id)
            .map_or(0, |entry| entry.sync_generation)
    }

    pub fn mutation_epoch(&self, runtime_id: &str) -> u64 {
        self.entries
            .get(runtime_id)
            .map_or(0, |entry| entry.mutation_epoch)
    }

    pub fn organization_revision(&self, runtime_id: &str) -> Option<u64> {
        self.entries
            .get(runtime_id)
            .and_then(|entry| entry.organization_revision)
    }

    pub fn set_organization_revision(&mut self, runtime_id: &str, revision: Option<u64>) {
        self.entry_mut(runtime_id).organization_revision = revision;
    }

    pub fn queue_sync_disabled(&self, runtime_id: &str) -> bool {
        self.entries
            .get(runtime_id)
            .is_some_and(|entry| entry.queue_sync_disabled)
    }

    pub fn set_queue_sync_disabled(&mut self, runtime_id: &str, disabled: bool) {
        if disabled {
            self.entry_mut(runtime_id).queue_sync_disabled = true;
        } else if let Some(entry) = self.entries.get_mut(runtime_id) {
            entry.queue_sync_disabled = false;
        }
    }

    pub fn mark_deferred_snapshot_refresh(&mut self, runtime_id: &str) {
        self.entry_mut(runtime_id).deferred_snapshot_refresh = true;
    }

    pub fn take_deferred_snapshot_refresh(&mut self, runtime_id: &str) -> bool {
        self.entries
            .get_mut(runtime_id)
            .is_some_and(|entry| std::mem::take(&mut entry.deferred_snapshot_refresh))
    }

    pub fn clear_pending_mutations(&mut self, runtime_id: &str) {
        if let Some(entry) = self.entries.get_mut(runtime_id) {
            entry.pending_mutations.clear();
        }
    }

    pub fn retain_pending_mutations(
        &mut self,
        runtime_id: &str,
        keep: impl FnMut(&PendingRemoteSidebarMutation) -> bool,
    ) {
        if let Some(entry) = self.entries.get_mut(runtime_id) {
            entry.pending_mutations.retain(keep);
        }
    }

    pub fn for_each_pending_mutation_mut(
        &mut self,
        runtime_id: &str,
        mut f: impl FnMut(&mut PendingRemoteSidebarMutation),
    ) {
        if let Some(entry) = self.entries.get_mut(runtime_id) {
            for pending in &mut entry.pending_mutations {
                f(pending);
            }
        }
    }

    pub fn pending_enqueued_message_ids(&self, runtime_id: &str) -> BTreeSet<u64> {
        self.entries
            .get(runtime_id)
            .map(|entry| {
                entry
                    .pending_mutations
                    .iter()
                    .filter_map(|pending| pending.local_enqueued_message_id)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn invalidate_projection(&mut self, runtime_id: &str) -> u64 {
        self.entry_mut(runtime_id).invalidate_projection()
    }

    pub fn projection_revision(&self, runtime_id: &str) -> u64 {
        self.entries
            .get(runtime_id)
            .map_or(0, |entry| entry.projection_revision)
    }

    pub fn cached_projection(&self, runtime_id: &str) -> Option<Rc<Vec<SidebarProjectProjection>>> {
        self.entries
            .get(runtime_id)
            .and_then(RuntimeSidebarSyncState::cached_projection)
    }

    pub fn store_projection(
        &mut self,
        runtime_id: &str,
        groups: Rc<Vec<SidebarProjectProjection>>,
    ) {
        self.entry_mut(runtime_id).store_projection(groups);
    }

    /// Cancels and clears only `runtime_id`'s remote sync state when that
    /// runtime disconnects or pauses, leaving every other runtime untouched.
    pub fn disconnect_runtime(&mut self, runtime_id: &str) {
        if let Some(entry) = self.entries.get_mut(runtime_id) {
            entry.reset_sync();
        }
    }

    /// Drops all state for a permanently removed runtime.
    pub fn remove_runtime(&mut self, runtime_id: &str) {
        self.entries.remove(runtime_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rename_mutation(
        folder_id: &str,
        name: &str,
        authority: &str,
    ) -> PendingRemoteSidebarMutation {
        PendingRemoteSidebarMutation {
            mutation: RemoteSidebarOrganizationMutation::RenameFolder {
                folder_id: folder_id.to_string(),
                name: name.to_string(),
            },
            authority_key: authority.to_string(),
            local_created_folder_id: None,
            local_created_group_id: None,
            local_enqueued_message_id: None,
        }
    }

    #[test]
    fn per_runtime_mutation_queues_and_disconnects_stay_strictly_isolated() {
        let mut store = RuntimeSidebarStore::default();
        let epoch_a = store.enqueue_mutation("remote-a", rename_mutation("f1", "A1", "server:a"));
        let epoch_b1 = store.enqueue_mutation("remote-b", rename_mutation("f2", "B1", "server:b"));
        let epoch_b2 = store.enqueue_mutation("remote-b", rename_mutation("f2", "B2", "server:b"));
        assert_eq!(epoch_a, 1);
        assert_eq!(epoch_b1, 1);
        assert_eq!(epoch_b2, 2);
        assert!(store.has_in_flight_mutations("remote-a"));
        assert!(store.has_in_flight_mutations("remote-b"));

        // Disconnecting remote-b must not disturb remote-a's queue or generation.
        store.disconnect_runtime("remote-b");
        assert!(!store.has_in_flight_mutations("remote-b"));
        assert_eq!(store.sync_generation("remote-b"), 1);
        assert_eq!(store.sync_generation("remote-a"), 0);
        assert!(store.has_in_flight_mutations("remote-a"));

        let next_a = store
            .pop_next_mutation("remote-a")
            .expect("remote-a mutation must survive remote-b disconnect");
        assert_eq!(next_a.authority_key, "server:a");
        assert!(!store.has_in_flight_mutations("remote-a"));
    }

    #[test]
    fn invalidating_one_runtime_projection_never_evicts_other_runtimes() {
        let mut store = RuntimeSidebarStore::default();
        let groups_a = Rc::new(Vec::new());
        let groups_b = Rc::new(Vec::new());
        store.store_projection("remote-a", groups_a.clone());
        store.store_projection("remote-b", groups_b.clone());

        let rev_a_before = store.projection_revision("remote-a");
        let rev_b_after = store.invalidate_projection("remote-b");

        assert_eq!(rev_b_after, 1);
        assert!(store.cached_projection("remote-b").is_none());
        assert_eq!(
            store.projection_revision("remote-a"),
            rev_a_before,
            "invalidating remote-b must not bump remote-a's projection_revision"
        );
        let cached_a = store
            .cached_projection("remote-a")
            .expect("remote-a projection cache must remain warm");
        assert!(
            Rc::ptr_eq(&cached_a, &groups_a),
            "remote-a must hit the exact cached Rc without reallocation"
        );
    }

    #[test]
    fn sidebar_runtime_render_context_scopes_ids_and_reads_org_view() {
        let mut org_view = SidebarOrganizationView {
            auto_continue_enabled_by_default: false,
            ..Default::default()
        };
        org_view
            .auto_continue_project_ids
            .insert("proj-1".to_string());
        org_view
            .auto_continue_session_overrides
            .insert("sess-off".to_string(), false);
        org_view
            .auto_continue_session_ids
            .insert("sess-on".to_string());
        org_view
            .auto_continue_paused_session_ids
            .insert("sess-on".to_string());
        org_view
            .scheduled_sends
            .push(vibex_desktop_model::SidebarScheduledSend {
                session_id: "sess-on".to_string(),
                message_id: 1,
                text: "later".to_string(),
                attachments: Vec::new(),
                scheduled_at_ms: 5_000,
            });
        org_view
            .scheduled_sends
            .push(vibex_desktop_model::SidebarScheduledSend {
                session_id: "sess-on".to_string(),
                message_id: 2,
                text: "sooner".to_string(),
                attachments: Vec::new(),
                scheduled_at_ms: 3_000,
            });

        let focal = SidebarRuntimeRenderContext {
            runtime_id: "local".to_string(),
            authority_key: "local".to_string(),
            is_focal: true,
            editable: true,
            org_view: org_view.clone(),
        };
        let remote = SidebarRuntimeRenderContext {
            runtime_id: "remote-b".to_string(),
            authority_key: "server:remote-b".to_string(),
            is_focal: false,
            editable: true,
            org_view,
        };

        assert_ne!(
            focal.scoped_id("sidebar-session", "sess-1"),
            remote.scoped_id("sidebar-session", "sess-1")
        );
        assert_ne!(
            focal.scoped_raw_id("sidebar-folder-f1"),
            remote.scoped_raw_id("sidebar-folder-f1")
        );
        assert_ne!(
            focal.scoped_hover_target("sess-1"),
            remote.scoped_hover_target("sess-1")
        );
        assert_eq!(
            focal.debug_selector("sidebar-session", "sess-1"),
            "sidebar-session-sess-1"
        );
        assert_eq!(
            remote.debug_selector("sidebar-session", "sess-1"),
            "sidebar-session-remote-b-sess-1"
        );

        assert!(remote.project_auto_continue_enabled("proj-1"));
        assert!(!remote.project_auto_continue_enabled("proj-2"));
        assert!(remote.session_auto_continue_enabled("sess-on", "proj-2"));
        assert!(!remote.session_auto_continue_enabled("sess-off", "proj-1"));
        assert!(remote.session_auto_continue_enabled("sess-inherited", "proj-1"));
        assert!(remote.session_auto_continue_paused("sess-on"));
        assert!(!remote.session_auto_continue_paused("sess-off"));
        assert_eq!(remote.next_scheduled_message_at("sess-on"), Some(3_000));
        assert_eq!(remote.next_scheduled_message_at("sess-off"), None);
    }

    #[test]
    fn deferred_snapshot_refresh_is_scoped_per_runtime_and_cleared_on_disconnect() {
        let mut store = RuntimeSidebarStore::default();
        assert!(!store.take_deferred_snapshot_refresh("remote-a"));

        store.mark_deferred_snapshot_refresh("remote-a");
        store.mark_deferred_snapshot_refresh("remote-b");
        assert!(store.take_deferred_snapshot_refresh("remote-a"));
        assert!(!store.take_deferred_snapshot_refresh("remote-a"));

        store.disconnect_runtime("remote-b");
        assert!(!store.take_deferred_snapshot_refresh("remote-b"));
    }
}
