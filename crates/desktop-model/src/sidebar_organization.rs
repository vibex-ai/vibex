use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use vibex_core::AgentSession;

use crate::{SESSION_GROUP_NAME_MAX_CHARS, SessionGroupUiState};

const SIDEBAR_FOLDER_LIMIT: usize = 2_000;
const SIDEBAR_GROUP_LIMIT: usize = 500;
const SIDEBAR_ORGANIZATION_ITEM_LIMIT: usize = 5_000;
const SIDEBAR_FOLDER_DEPTH_LIMIT: usize = 32;
const SIDEBAR_ITEM_ID_MAX_CHARS: usize = 256;
const SIDEBAR_FOLDER_NAME_MAX_CHARS: usize = 160;
const MILLIS_PER_DAY: i64 = 24 * 60 * 60 * 1_000;

pub const SIDEBAR_AUTO_ARCHIVE_MAX_DAYS: u8 = 14;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum SidebarOrganizationItem {
    Folder(String),
    Project(String),
    Session(String),
    /// A session group row. Unlike a folder it carries a workspace of its own,
    /// so it is a leaf in the organization tree: it may sit inside a folder but
    /// nothing may sit inside it.
    Group(String),
}

impl SidebarOrganizationItem {
    pub fn id(&self) -> &str {
        match self {
            Self::Folder(id) | Self::Project(id) | Self::Session(id) | Self::Group(id) => id,
        }
    }

    pub fn is_group(&self) -> bool {
        matches!(self, Self::Group(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarFolderUiState {
    pub name: String,
    #[serde(default)]
    pub project_id: Option<String>,
    /// A detailed-hierarchy folder may be scoped to one workspace/worktree.
    /// `None` preserves the legacy project-level folder representation.
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_archive_after_days: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarOrganizationPlacement {
    pub item: SidebarOrganizationItem,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SidebarOrganizationScope {
    Root,
    Project(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedSidebarFolder {
    pub folder: SidebarFolderUiState,
    /// Parent folder id before archiving, used to restore into the original
    /// parent when that parent is still active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_parent_folder_id: Option<String>,
    /// Parent archived folder id when archived as part of an ancestor folder.
    /// `None` means this folder is a root entry in the archived tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_parent_folder_id: Option<String>,
    /// Sessions placed directly inside this folder (excluding child folders and
    /// child groups) at archive time, preserving order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct_session_ids: Vec<String>,
    pub archived_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedSessionGroup {
    pub group: SessionGroupUiState,
    /// Parent folder id before archiving, used to restore into the original
    /// parent when that parent is still active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_parent_folder_id: Option<String>,
    /// Parent archived folder id when archived as part of an ancestor folder.
    /// `None` means this group is a root entry in the archived tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_parent_folder_id: Option<String>,
    pub archived_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArchivedContainerResult {
    pub session_ids: Vec<String>,
    pub archived_folder_ids: Vec<String>,
    pub archived_group_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RestoredContainerResult {
    pub session_ids: Vec<String>,
    pub restored_folder_ids: Vec<String>,
    pub restored_group_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SidebarOrganizationState {
    #[serde(default)]
    pub folders: BTreeMap<String, SidebarFolderUiState>,
    /// Session groups, keyed by group id. A group is authoritative for its own
    /// membership and workspace layout, so it travels with the organization
    /// tree that also owns its placement.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, SessionGroupUiState>,
    #[serde(default)]
    pub placements: Vec<SidebarOrganizationPlacement>,
    #[serde(default)]
    pub collapsed_folder_ids: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub collapsed_group_ids: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub archived_folders: BTreeMap<String, ArchivedSidebarFolder>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub archived_groups: BTreeMap<String, ArchivedSessionGroup>,
    /// When `false` (the default), worktrees spawned by Bots stay folded out of
    /// the main Projects tree so Bot-delegated background branches do not clutter
    /// human workspaces.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub show_bot_created_worktrees: bool,
}

impl SidebarOrganizationState {
    pub fn hides_bot_created_worktrees(&self) -> bool {
        !self.show_bot_created_worktrees
    }

    pub fn set_hide_bot_created_worktrees(&mut self, hide: bool) {
        self.show_bot_created_worktrees = !hide;
    }

    pub fn normalize(&mut self) {
        let mut folders = BTreeMap::new();
        for (id, folder) in std::mem::take(&mut self.folders) {
            if folders.len() >= SIDEBAR_FOLDER_LIMIT {
                break;
            }
            let Some(id) = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
                continue;
            };
            let Some(name) = bounded_text(&folder.name, SIDEBAR_FOLDER_NAME_MAX_CHARS) else {
                continue;
            };
            let project_id = folder
                .project_id
                .and_then(|id| bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS));
            let workspace_id = folder
                .workspace_id
                .and_then(|id| bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS))
                .filter(|_| project_id.is_some());
            let auto_archive_after_days = folder.auto_archive_after_days.filter(|days| {
                project_id.is_some() && (1..=SIDEBAR_AUTO_ARCHIVE_MAX_DAYS).contains(days)
            });
            folders.entry(id).or_insert(SidebarFolderUiState {
                name,
                project_id,
                workspace_id,
                auto_archive_after_days,
            });
        }
        self.folders = folders;

        let mut groups = BTreeMap::new();
        for (id, mut group) in std::mem::take(&mut self.groups) {
            if groups.len() >= SIDEBAR_GROUP_LIMIT {
                break;
            }
            let Some(id) = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
                continue;
            };
            group.normalize();
            if group.project_id.is_empty() || group.workspace_id.is_empty() {
                continue;
            }
            groups.entry(id).or_insert(group);
        }
        self.groups = groups;

        let valid_folder_ids = self.folders.keys().cloned().collect::<BTreeSet<_>>();
        let valid_group_ids = self.groups.keys().cloned().collect::<BTreeSet<_>>();
        let mut seen = BTreeSet::new();
        self.placements = std::mem::take(&mut self.placements)
            .into_iter()
            .filter_map(|placement| {
                normalize_placement(placement, &valid_folder_ids, &valid_group_ids)
            })
            .filter(|placement| seen.insert(placement.item.clone()))
            .take(SIDEBAR_ORGANIZATION_ITEM_LIMIT)
            .collect();
        self.ensure_folder_placements();
        self.ensure_group_placements();
        self.enforce_placement_limit();
        self.repair_parents();
        self.enforce_one_auto_archive_folder_per_project();
        self.deduplicate_sibling_folder_names();
        self.deduplicate_sibling_group_names();
        self.collapsed_folder_ids
            .retain(|id| self.folders.contains_key(id));
        self.collapsed_group_ids
            .retain(|id| self.groups.contains_key(id));
        self.normalize_archived_containers();
    }

    pub fn reconcile(
        &mut self,
        ordered_project_ids: &[String],
        ordered_session_projects: &[(String, String)],
    ) {
        self.reconcile_with_group_members(
            ordered_project_ids,
            ordered_session_projects,
            &BTreeSet::new(),
        );
    }

    /// Keeps group membership independent of the loaded navigation roots.
    /// Owned sessions may be absent from a lazily loaded ownership tree.
    pub fn reconcile_with_group_members(
        &mut self,
        ordered_project_ids: &[String],
        ordered_session_projects: &[(String, String)],
        retained_member_ids: &BTreeSet<String>,
    ) {
        self.reconcile_with_group_members_and_pins(
            ordered_project_ids,
            ordered_session_projects,
            retained_member_ids,
            &BTreeSet::new(),
        );
    }

    /// Reconciles organization placements while keeping pinned sessions in
    /// their own slot band so a pinned row never steals a newly created
    /// session's position above folders and session groups.
    pub fn reconcile_with_group_members_and_pins(
        &mut self,
        ordered_project_ids: &[String],
        ordered_session_projects: &[(String, String)],
        retained_member_ids: &BTreeSet<String>,
        pinned_session_ids: &BTreeSet<String>,
    ) {
        self.normalize();
        let valid_project_ids = ordered_project_ids.iter().cloned().collect::<BTreeSet<_>>();
        let session_projects = ordered_session_projects
            .iter()
            .cloned()
            .collect::<BTreeMap<_, _>>();

        self.folders.retain(|_, folder| {
            folder
                .project_id
                .as_ref()
                .is_none_or(|project_id| valid_project_ids.contains(project_id))
        });

        // A group follows its project and its members. Losing the project drops
        // the group; losing every member drops the group too, because a group
        // with no sessions has no workspace to show. A deleted Worktree deletes
        // its sessions, so this same pass dissolves the groups anchored to it.
        self.groups
            .retain(|_, group| valid_project_ids.contains(&group.project_id));
        for group in self.groups.values_mut() {
            let before = group.member_session_ids.len();
            group.member_session_ids.retain(|session_id| {
                session_projects.contains_key(session_id)
                    || retained_member_ids.contains(session_id)
            });
            if group.member_session_ids.len() != before {
                group.normalize();
            }
        }
        self.groups.retain(|_, group| !group.is_empty());
        let valid_group_ids = self.groups.keys().cloned().collect::<BTreeSet<_>>();

        let valid_folder_ids = self.folders.keys().cloned().collect::<BTreeSet<_>>();
        self.placements.retain(|placement| match &placement.item {
            SidebarOrganizationItem::Folder(id) => valid_folder_ids.contains(id),
            SidebarOrganizationItem::Project(id) => valid_project_ids.contains(id),
            SidebarOrganizationItem::Session(id) => session_projects.contains_key(id),
            SidebarOrganizationItem::Group(id) => valid_group_ids.contains(id),
        });
        self.ensure_folder_placements();
        self.ensure_group_placements();
        self.repair_parents();

        for placement in &mut self.placements {
            let valid_parent = placement.parent_folder_id.as_ref().is_none_or(|parent_id| {
                let Some(parent) = self.folders.get(parent_id) else {
                    return false;
                };
                match &placement.item {
                    SidebarOrganizationItem::Folder(folder_id) => self
                        .folders
                        .get(folder_id)
                        .is_some_and(|folder| folder.project_id == parent.project_id),
                    SidebarOrganizationItem::Project(_) => parent.project_id.is_none(),
                    SidebarOrganizationItem::Session(session_id) => session_projects
                        .get(session_id)
                        .is_some_and(|project_id| parent.project_id.as_ref() == Some(project_id)),
                    SidebarOrganizationItem::Group(group_id) => self
                        .groups
                        .get(group_id)
                        .is_some_and(|group| parent.project_id.as_ref() == Some(&group.project_id)),
                }
            });
            if !valid_parent {
                placement.parent_folder_id = None;
            }
        }
        self.deduplicate_sibling_folder_names();
        self.deduplicate_sibling_group_names();

        let mut placed = self
            .placements
            .iter()
            .map(|placement| placement.item.clone())
            .collect::<BTreeSet<_>>();
        for project_id in ordered_project_ids {
            let item = SidebarOrganizationItem::Project(project_id.clone());
            if placed.insert(item.clone()) {
                self.placements.push(SidebarOrganizationPlacement {
                    item,
                    parent_folder_id: None,
                });
            }
        }
        let mut new_groups = Vec::new();
        for group_id in self.groups.keys() {
            let item = SidebarOrganizationItem::Group(group_id.clone());
            if placed.insert(item.clone()) {
                new_groups.push(item);
            }
        }
        for item in new_groups {
            // A newly discovered group lands directly above its project's first
            // root session, so a group the user just created is visible where
            // the sessions it was built from already are.
            let project_id = match &item {
                SidebarOrganizationItem::Group(group_id) => self
                    .groups
                    .get(group_id)
                    .map(|group| group.project_id.clone()),
                _ => None,
            };
            let insertion_index = project_id
                .as_ref()
                .and_then(|project_id| {
                    self.placements.iter().position(|placement| {
                        placement.parent_folder_id.is_none()
                            && matches!(
                                &placement.item,
                                SidebarOrganizationItem::Session(existing_id)
                                    if session_projects.get(existing_id) == Some(project_id)
                            )
                    })
                })
                .unwrap_or(self.placements.len());
            self.placements.insert(
                insertion_index,
                SidebarOrganizationPlacement {
                    item,
                    parent_folder_id: None,
                },
            );
        }
        let mut new_sessions = Vec::new();
        for (session_id, project_id) in ordered_session_projects {
            let item = SidebarOrganizationItem::Session(session_id.clone());
            if placed.insert(item.clone()) {
                new_sessions.push((item, project_id.clone()));
            }
        }
        // Newly discovered sessions default to landing above folders, session
        // groups, and existing sessions (and below pinned rows, which are
        // partitioned above this band when projected). Iterating in reverse
        // preserves their relative order from `ordered_session_projects`.
        for (item, project_id) in new_sessions.into_iter().rev() {
            let insertion_index = self
                .placements
                .iter()
                .position(|placement| {
                    placement.parent_folder_id.is_none()
                        && match &placement.item {
                            SidebarOrganizationItem::Folder(folder_id) => {
                                self.folders.get(folder_id).is_some_and(|folder| {
                                    folder.project_id.as_deref() == Some(project_id.as_str())
                                })
                            }
                            SidebarOrganizationItem::Group(group_id) => self
                                .groups
                                .get(group_id)
                                .is_some_and(|group| group.project_id == project_id),
                            SidebarOrganizationItem::Session(existing_id) => {
                                session_projects.get(existing_id) == Some(&project_id)
                            }
                            SidebarOrganizationItem::Project(_) => false,
                        }
                })
                .unwrap_or(self.placements.len());
            self.placements.insert(
                insertion_index,
                SidebarOrganizationPlacement {
                    item,
                    parent_folder_id: None,
                },
            );
        }
        self.enforce_placement_limit();
        self.align_root_session_order(ordered_session_projects, pinned_session_ids);
        self.collapsed_folder_ids
            .retain(|id| self.folders.contains_key(id));
        self.collapsed_group_ids
            .retain(|id| self.groups.contains_key(id));
    }

    pub fn cleanup_references(
        &mut self,
        project_ids: &BTreeSet<String>,
        session_ids: &BTreeSet<String>,
    ) {
        self.folders.retain(|_, folder| {
            folder
                .project_id
                .as_ref()
                .is_none_or(|project_id| project_ids.contains(project_id))
        });
        self.groups
            .retain(|_, group| project_ids.contains(&group.project_id));
        for group in self.groups.values_mut() {
            let before = group.member_session_ids.len();
            group
                .member_session_ids
                .retain(|session_id| session_ids.contains(session_id));
            if group.member_session_ids.len() != before {
                group.normalize();
            }
        }
        self.groups.retain(|_, group| !group.is_empty());
        let valid_group_ids = self.groups.keys().cloned().collect::<BTreeSet<_>>();

        let valid_folder_ids = self.folders.keys().cloned().collect::<BTreeSet<_>>();
        self.placements.retain(|placement| match &placement.item {
            SidebarOrganizationItem::Folder(id) => valid_folder_ids.contains(id),
            SidebarOrganizationItem::Project(id) => project_ids.contains(id),
            SidebarOrganizationItem::Session(id) => session_ids.contains(id),
            SidebarOrganizationItem::Group(id) => valid_group_ids.contains(id),
        });
        self.ensure_folder_placements();
        self.ensure_group_placements();
        self.enforce_placement_limit();
        self.repair_parents();
        self.deduplicate_sibling_folder_names();
        self.deduplicate_sibling_group_names();
        self.collapsed_folder_ids
            .retain(|id| self.folders.contains_key(id));
        self.collapsed_group_ids
            .retain(|id| self.groups.contains_key(id));
    }

    pub fn create_folder(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        project_id: Option<String>,
        parent_folder_id: Option<String>,
    ) -> bool {
        self.create_folder_with_workspace(id, name, project_id, None, parent_folder_id)
    }

    /// Creates a folder with an optional workspace/worktree owner. The legacy
    /// `create_folder` entry point remains project-scoped for older clients.
    pub fn create_folder_with_workspace(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        project_id: Option<String>,
        workspace_id: Option<String>,
        parent_folder_id: Option<String>,
    ) -> bool {
        let id = id.into();
        let name = name.into();
        let Some(id) = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
            return false;
        };
        let Some(name) = bounded_text(&name, SIDEBAR_FOLDER_NAME_MAX_CHARS) else {
            return false;
        };
        if self.folders.len() >= SIDEBAR_FOLDER_LIMIT || self.folders.contains_key(&id) {
            return false;
        }
        let project_id = match project_id {
            Some(id) => {
                let Some(id) = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
                    return false;
                };
                Some(id)
            }
            None => None,
        };
        let workspace_id = match workspace_id {
            Some(id) => {
                let Some(id) = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
                    return false;
                };
                project_id.is_some().then_some(id)
            }
            None => None,
        };
        let parent_folder_id = match parent_folder_id {
            Some(parent_id) => {
                let Some(parent_id) = bounded_text(&parent_id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
                    return false;
                };
                let Some(parent) = self.folders.get(&parent_id) else {
                    return false;
                };
                if parent.project_id != project_id
                    || parent.workspace_id != workspace_id
                    || self.folder_depth(&parent_id) >= SIDEBAR_FOLDER_DEPTH_LIMIT
                {
                    return false;
                }
                Some(parent_id)
            }
            None => None,
        };
        if !self.folder_name_is_available_at(
            None,
            &name,
            project_id.as_deref(),
            workspace_id.as_deref(),
            parent_folder_id.as_deref(),
        ) {
            return false;
        }
        self.folders.insert(
            id.clone(),
            SidebarFolderUiState {
                name,
                project_id,
                workspace_id,
                auto_archive_after_days: None,
            },
        );
        let insertion_index = parent_folder_id
            .as_ref()
            .and_then(|parent_id| {
                self.placements.iter().position(|placement| {
                    placement.item == SidebarOrganizationItem::Folder(parent_id.clone())
                })
            })
            .map_or(0, |index| index + 1);
        self.placements.insert(
            insertion_index,
            SidebarOrganizationPlacement {
                item: SidebarOrganizationItem::Folder(id),
                parent_folder_id,
            },
        );
        self.enforce_placement_limit();
        true
    }

    pub fn rename_folder(&mut self, folder_id: &str, name: &str) -> bool {
        let Some(name) = bounded_text(name, SIDEBAR_FOLDER_NAME_MAX_CHARS) else {
            return false;
        };
        let Some(folder) = self.folders.get(folder_id) else {
            return false;
        };
        if folder.name == name {
            return false;
        }
        let project_id = folder.project_id.clone();
        let parent_folder_id =
            self.parent_of(&SidebarOrganizationItem::Folder(folder_id.to_string()));
        if !self.folder_name_is_available_at(
            Some(folder_id),
            &name,
            project_id.as_deref(),
            folder.workspace_id.as_deref(),
            parent_folder_id.as_deref(),
        ) {
            return false;
        }
        let Some(folder) = self.folders.get_mut(folder_id) else {
            return false;
        };
        folder.name = name;
        true
    }

    /// Re-keys an existing folder from `from` to `to` across `folders`,
    /// `placements`, collapse state, and archived parent pointers.
    ///
    /// Used when a client creates a folder optimistically with a local ID and
    /// later receives the authoritative server-minted ID while follow-up edits
    /// (such as an active inline rename) are still pending.
    pub fn remap_folder_id(&mut self, from: &str, to: &str) -> bool {
        let Some(to) = bounded_text(to, SIDEBAR_ITEM_ID_MAX_CHARS) else {
            return false;
        };
        if from == to || self.folders.contains_key(&to) {
            return false;
        }
        let Some(folder) = self.folders.remove(from) else {
            return false;
        };
        self.folders.insert(to.clone(), folder);
        for placement in &mut self.placements {
            if matches!(&placement.item, SidebarOrganizationItem::Folder(id) if id == from) {
                placement.item = SidebarOrganizationItem::Folder(to.clone());
            }
            if placement.parent_folder_id.as_deref() == Some(from) {
                placement.parent_folder_id = Some(to.clone());
            }
        }
        if self.collapsed_folder_ids.remove(from) {
            self.collapsed_folder_ids.insert(to.clone());
        }
        for archived in self.archived_folders.values_mut() {
            if archived.original_parent_folder_id.as_deref() == Some(from) {
                archived.original_parent_folder_id = Some(to.clone());
            }
            if archived.archived_parent_folder_id.as_deref() == Some(from) {
                archived.archived_parent_folder_id = Some(to.clone());
            }
        }
        for archived in self.archived_groups.values_mut() {
            if archived.original_parent_folder_id.as_deref() == Some(from) {
                archived.original_parent_folder_id = Some(to.clone());
            }
        }
        true
    }

    /// Re-keys an existing session group from `from` to `to` across `groups`,
    /// `placements`, and collapse state.
    pub fn remap_group_id(&mut self, from: &str, to: &str) -> bool {
        let Some(to) = bounded_text(to, SIDEBAR_ITEM_ID_MAX_CHARS) else {
            return false;
        };
        if from == to || self.groups.contains_key(&to) {
            return false;
        }
        let Some(group) = self.groups.remove(from) else {
            return false;
        };
        self.groups.insert(to.clone(), group);
        for placement in &mut self.placements {
            if matches!(&placement.item, SidebarOrganizationItem::Group(id) if id == from) {
                placement.item = SidebarOrganizationItem::Group(to.clone());
            }
        }
        if self.collapsed_group_ids.remove(from) {
            self.collapsed_group_ids.insert(to);
        }
        true
    }

    pub fn folder_name_available(&self, folder_id: &str, name: &str) -> bool {
        let Some(name) = bounded_text(name, SIDEBAR_FOLDER_NAME_MAX_CHARS) else {
            return false;
        };
        let Some(folder) = self.folders.get(folder_id) else {
            return false;
        };
        let parent_folder_id =
            self.parent_of(&SidebarOrganizationItem::Folder(folder_id.to_string()));
        self.folder_name_is_available_at(
            Some(folder_id),
            &name,
            folder.project_id.as_deref(),
            folder.workspace_id.as_deref(),
            parent_folder_id.as_deref(),
        )
    }

    pub fn next_available_folder_name(
        &self,
        preferred_name: &str,
        project_id: Option<&str>,
        parent_folder_id: Option<&str>,
    ) -> Option<String> {
        self.next_available_folder_name_for_workspace(
            preferred_name,
            project_id,
            None,
            parent_folder_id,
        )
    }

    pub fn next_available_folder_name_for_workspace(
        &self,
        preferred_name: &str,
        project_id: Option<&str>,
        workspace_id: Option<&str>,
        parent_folder_id: Option<&str>,
    ) -> Option<String> {
        let preferred_name = bounded_text(preferred_name, SIDEBAR_FOLDER_NAME_MAX_CHARS)?;
        Some(next_unique_folder_name(&preferred_name, |candidate| {
            self.folder_name_is_available_at(
                None,
                candidate,
                project_id,
                workspace_id,
                parent_folder_id,
            )
        }))
    }

    pub fn delete_folder(&mut self, folder_id: &str) -> bool {
        if !self.folders.contains_key(folder_id) {
            return false;
        }

        // Folder deletion removes the complete local classification subtree. The
        // referenced Project/Session records remain authoritative and become
        // unplaced, so the next root projection can show them again safely.
        let mut deleted_folder_ids = BTreeSet::from([folder_id.to_string()]);
        loop {
            let descendants = self
                .placements
                .iter()
                .filter_map(|placement| {
                    let SidebarOrganizationItem::Folder(candidate_id) = &placement.item else {
                        return None;
                    };
                    placement
                        .parent_folder_id
                        .as_ref()
                        .filter(|parent_id| deleted_folder_ids.contains(*parent_id))
                        .and_then(|_| {
                            (!deleted_folder_ids.contains(candidate_id)).then_some(candidate_id)
                        })
                })
                .cloned()
                .collect::<Vec<_>>();
            if descendants.is_empty() {
                break;
            }
            deleted_folder_ids.extend(descendants);
        }

        self.folders
            .retain(|id, _| !deleted_folder_ids.contains(id));
        self.collapsed_folder_ids
            .retain(|id| !deleted_folder_ids.contains(id));
        self.placements.retain(|placement| {
            !matches!(
                &placement.item,
                SidebarOrganizationItem::Folder(id) if deleted_folder_ids.contains(id)
            ) && !placement
                .parent_folder_id
                .as_ref()
                .is_some_and(|parent_id| deleted_folder_ids.contains(parent_id))
        });
        true
    }

    pub fn folder(&self, folder_id: &str) -> Option<&SidebarFolderUiState> {
        self.folders.get(folder_id)
    }

    // -- Session groups ---------------------------------------------------

    pub fn group(&self, group_id: &str) -> Option<&SessionGroupUiState> {
        self.groups.get(group_id)
    }

    pub fn group_mut(&mut self, group_id: &str) -> Option<&mut SessionGroupUiState> {
        self.groups.get_mut(group_id)
    }

    /// The group that currently holds `session_id`. A session belongs to at
    /// most one group.
    pub fn group_of_session(&self, session_id: &str) -> Option<&str> {
        self.groups
            .iter()
            .find(|(_, group)| group.contains(session_id))
            .map(|(id, _)| id.as_str())
    }

    /// Every group of one project, in sidebar order. Compact clients list a
    /// project's sessions at project level, so they need the project's groups
    /// regardless of which Worktree each one is anchored to.
    pub fn groups_for_project(&self, project_id: &str) -> Vec<(String, &SessionGroupUiState)> {
        let order = self
            .placements
            .iter()
            .filter_map(|placement| match &placement.item {
                SidebarOrganizationItem::Group(id) => Some(id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let entries = self
            .groups
            .iter()
            .filter(|(_, group)| group.project_id == project_id);
        crate::ordered_groups(entries, &order)
    }

    /// Every folder one project owns, in the order the sidebar draws them.
    ///
    /// A folder belongs to a project and optionally to one of its Worktrees.
    /// Both scopes are listed here, because the new-session page files a draft
    /// by folder and the folder it offers has to be one the sidebar would
    /// actually show the session under. The walk is the placement tree's own
    /// depth-first order, so nested folders follow their parent instead of
    /// arriving in map-key order.
    pub fn folders_for_project(&self, project_id: &str) -> Vec<(String, &SidebarFolderUiState)> {
        let mut ordered = Vec::new();
        let mut seen = BTreeSet::new();
        self.walk_project_folders(project_id, None, 0, &mut seen, &mut ordered);
        // A folder whose placement is missing or unreachable still exists; it
        // belongs to the project, so it is offered at the end rather than lost.
        for (folder_id, folder) in &self.folders {
            if folder.project_id.as_deref() == Some(project_id) && seen.insert(folder_id.clone()) {
                ordered.push((folder_id.clone(), folder));
            }
        }
        ordered
    }

    fn walk_project_folders<'a>(
        &'a self,
        project_id: &str,
        parent: Option<&str>,
        depth: usize,
        seen: &mut BTreeSet<String>,
        ordered: &mut Vec<(String, &'a SidebarFolderUiState)>,
    ) {
        if depth > 32 {
            return;
        }
        for placement in &self.placements {
            if placement.parent_folder_id.as_deref() != parent {
                continue;
            }
            let SidebarOrganizationItem::Folder(folder_id) = &placement.item else {
                continue;
            };
            let Some(folder) = self.folders.get(folder_id) else {
                continue;
            };
            if folder.project_id.as_deref() != Some(project_id) {
                continue;
            }
            // A hand-edited document can describe a cycle; `seen` keeps the walk
            // finite and keeps a folder from being offered twice.
            if !seen.insert(folder_id.clone()) {
                continue;
            }
            ordered.push((folder_id.clone(), folder));
            self.walk_project_folders(project_id, Some(folder_id), depth + 1, seen, ordered);
        }
    }

    /// Groups anchored to one Worktree, in sidebar order.
    pub fn groups_for_workspace(
        &self,
        project_id: &str,
        workspace_id: &str,
    ) -> Vec<(String, &SessionGroupUiState)> {
        let order = self
            .placements
            .iter()
            .filter_map(|placement| match &placement.item {
                SidebarOrganizationItem::Group(id) => Some(id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let entries = self.groups.iter().filter(|(_, group)| {
            group.project_id == project_id && group.workspace_id == workspace_id
        });
        crate::ordered_groups(entries, &order)
    }

    /// The group scope, for placement and drop validation.
    pub fn group_scope(&self, group_id: &str) -> Option<SidebarOrganizationScope> {
        self.groups
            .get(group_id)
            .map(|group| SidebarOrganizationScope::Project(group.project_id.clone()))
    }

    /// Creates a group and places it. Members whose workspace does not match
    /// are dropped: a group is always single-Worktree.
    #[allow(clippy::too_many_arguments)]
    pub fn create_group(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        project_id: &str,
        workspace_id: &str,
        member_session_ids: &[String],
        session_workspaces: &BTreeMap<String, String>,
        parent_folder_id: Option<String>,
    ) -> bool {
        let id = id.into();
        let name = name.into();
        let Some(id) = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
            return false;
        };
        let Some(project_id) = bounded_text(project_id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
            return false;
        };
        let Some(workspace_id) = bounded_text(workspace_id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
            return false;
        };
        if self.groups.len() >= SIDEBAR_GROUP_LIMIT || self.groups.contains_key(&id) {
            return false;
        }
        let parent_folder_id = match parent_folder_id {
            Some(parent_id) => {
                let Some(parent_id) = bounded_text(&parent_id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
                    return false;
                };
                let Some(parent) = self.folders.get(&parent_id) else {
                    return false;
                };
                if parent.project_id.as_deref() != Some(project_id.as_str()) {
                    return false;
                }
                Some(parent_id)
            }
            None => None,
        };

        let members = member_session_ids
            .iter()
            .filter(|session_id| {
                session_workspaces
                    .get(session_id.as_str())
                    .is_some_and(|workspace| workspace == &workspace_id)
            })
            .cloned()
            .collect::<Vec<_>>();
        if members.is_empty() {
            return false;
        }

        let mut group = SessionGroupUiState::new(name, project_id, workspace_id, members);
        group.normalize();
        self.groups.insert(id.clone(), group);

        let insertion_index = parent_folder_id
            .as_ref()
            .and_then(|parent_id| {
                self.placements.iter().position(|placement| {
                    placement.item == SidebarOrganizationItem::Folder(parent_id.clone())
                })
            })
            .map_or(0, |index| index + 1);
        self.placements.insert(
            insertion_index,
            SidebarOrganizationPlacement {
                item: SidebarOrganizationItem::Group(id),
                parent_folder_id,
            },
        );
        self.enforce_placement_limit();
        true
    }

    /// Adds sessions to a group. Sessions from another Worktree are rejected.
    pub fn add_sessions_to_group(
        &mut self,
        group_id: &str,
        session_ids: &[String],
        session_workspaces: &BTreeMap<String, String>,
    ) -> bool {
        let Some(workspace_id) = self
            .groups
            .get(group_id)
            .map(|group| group.workspace_id.clone())
        else {
            return false;
        };
        let accepted = session_ids
            .iter()
            .filter(|session_id| {
                // A session already in this group is fine to repeat; a session
                // in another group is moved, because a session belongs to one
                // group. A session from another Worktree is refused.
                session_workspaces
                    .get(session_id.as_str())
                    .is_some_and(|workspace| workspace == &workspace_id)
            })
            .cloned()
            .collect::<Vec<_>>();
        if accepted.is_empty() {
            return false;
        }
        let source_memberships = accepted
            .iter()
            .filter_map(|session_id| {
                self.group_of_session(session_id)
                    .filter(|source| *source != group_id)
                    .map(|source| (source.to_string(), session_id.clone()))
            })
            .collect::<Vec<_>>();
        let Some(group) = self.groups.get_mut(group_id) else {
            return false;
        };
        if !group.add_members(&accepted) {
            return false;
        }
        // Admission enforces the member limit. Only a member that actually
        // joined the destination can leave its previous group.
        let moved = source_memberships
            .into_iter()
            .filter(|(_, session_id)| group.contains(session_id))
            .collect::<Vec<_>>();
        for (source, session_id) in moved {
            self.remove_sessions_from_group(&source, std::slice::from_ref(&session_id));
        }
        true
    }

    /// Removes sessions from a group. A group that loses every member is
    /// dissolved, because a group with no sessions has no workspace.
    pub fn remove_sessions_from_group(&mut self, group_id: &str, session_ids: &[String]) -> bool {
        let Some(group) = self.groups.get_mut(group_id) else {
            return false;
        };
        if !group.remove_members(session_ids) {
            return false;
        }
        if group.is_empty() {
            self.delete_group(group_id);
        }
        true
    }

    /// Reorders the members of one group.
    ///
    /// A group paints its members from its own order and nowhere else, so this
    /// is the whole answer for dragging a member row inside the group: the
    /// placement tree says where a session sits among the project's rows, this
    /// says where it sits among the sessions it shares a group with.
    pub fn reorder_group_members(
        &mut self,
        group_id: &str,
        moving_ids: &[String],
        target_id: &str,
        after: bool,
    ) -> bool {
        let Some(group) = self.groups.get_mut(group_id) else {
            return false;
        };
        if !group.reorder_members(moving_ids, target_id, after) {
            return false;
        }
        group.normalize();
        true
    }

    pub fn set_group_members(
        &mut self,
        group_id: &str,
        session_ids: Vec<String>,
        session_workspaces: &BTreeMap<String, String>,
    ) -> bool {
        let Some(workspace_id) = self
            .groups
            .get(group_id)
            .map(|group| group.workspace_id.clone())
        else {
            return false;
        };
        let accepted = session_ids
            .into_iter()
            .filter(|session_id| {
                session_workspaces
                    .get(session_id.as_str())
                    .is_some_and(|workspace| workspace == &workspace_id)
            })
            .collect::<Vec<_>>();
        if accepted.is_empty() {
            self.delete_group(group_id);
            return true;
        }
        let Some(group) = self.groups.get_mut(group_id) else {
            return false;
        };
        group.set_members(accepted)
    }

    pub fn rename_group(&mut self, group_id: &str, name: &str) -> bool {
        let Some(name) = bounded_text(name, SESSION_GROUP_NAME_MAX_CHARS) else {
            return false;
        };
        let Some(group) = self.groups.get(group_id) else {
            return false;
        };
        if group.name == name {
            return false;
        }
        let project_id = group.project_id.clone();
        let workspace_id = group.workspace_id.clone();
        let parent_folder_id =
            self.parent_of(&SidebarOrganizationItem::Group(group_id.to_string()));
        if !self.group_name_is_available_at(
            Some(group_id),
            &name,
            &project_id,
            &workspace_id,
            parent_folder_id.as_deref(),
        ) {
            return false;
        }
        let Some(group) = self.groups.get_mut(group_id) else {
            return false;
        };
        group.name = name;
        true
    }

    /// Removes a group. The member sessions stay authoritative and simply
    /// become ungrouped again.
    pub fn delete_group(&mut self, group_id: &str) -> bool {
        if self.groups.remove(group_id).is_none() {
            return false;
        }
        self.collapsed_group_ids.remove(group_id);
        self.placements.retain(|placement| {
            placement.item != SidebarOrganizationItem::Group(group_id.to_string())
        });
        true
    }

    pub fn set_group_pinned(&mut self, group_id: &str, pinned: bool) -> bool {
        let Some(group) = self.groups.get_mut(group_id) else {
            return false;
        };
        if group.pinned == pinned {
            return false;
        }
        group.pinned = pinned;
        true
    }

    pub fn set_group_auto_continue(&mut self, group_id: &str, enabled: Option<bool>) -> bool {
        let Some(group) = self.groups.get_mut(group_id) else {
            return false;
        };
        if group.auto_continue == enabled {
            return false;
        }
        group.auto_continue = enabled;
        true
    }

    pub fn toggle_group_collapsed(&mut self, group_id: &str) -> Option<bool> {
        if !self.groups.contains_key(group_id) {
            return None;
        }
        if self.collapsed_group_ids.remove(group_id) {
            Some(false)
        } else {
            self.collapsed_group_ids.insert(group_id.to_string());
            Some(true)
        }
    }

    pub fn group_is_collapsed(&self, group_id: &str) -> bool {
        self.collapsed_group_ids.contains(group_id)
    }

    /// Every session that a group already shows. These render under their group
    /// row, so a sibling list must not repeat them.
    pub fn grouped_session_ids(&self) -> BTreeSet<String> {
        self.groups
            .values()
            .flat_map(|group| group.member_session_ids.iter().cloned())
            .collect()
    }

    pub fn group_is_pinned(&self, group_id: &str) -> bool {
        self.groups.get(group_id).is_some_and(|group| group.pinned)
    }

    pub fn group_name_is_available_at(
        &self,
        excluded_group_id: Option<&str>,
        name: &str,
        project_id: &str,
        workspace_id: &str,
        parent_folder_id: Option<&str>,
    ) -> bool {
        let comparable_name = comparable_folder_name(name);
        !self.groups.iter().any(|(candidate_id, group)| {
            excluded_group_id != Some(candidate_id.as_str())
                && group.project_id == project_id
                && group.workspace_id == workspace_id
                && self
                    .parent_of(&SidebarOrganizationItem::Group(candidate_id.clone()))
                    .as_deref()
                    == parent_folder_id
                && comparable_folder_name(&group.name) == comparable_name
        })
    }

    /// The next free default name for a new group in one Worktree.
    pub fn next_available_group_name(
        &self,
        project_id: &str,
        workspace_id: &str,
        stem: &str,
    ) -> String {
        let existing = self
            .groups
            .values()
            .filter(|group| group.project_id == project_id && group.workspace_id == workspace_id)
            .map(|group| group.name.as_str());
        crate::next_available_group_name(existing, stem)
    }

    fn ensure_group_placements(&mut self) {
        let mut placed = self
            .placements
            .iter()
            .map(|placement| placement.item.clone())
            .collect::<BTreeSet<_>>();
        for group_id in self.groups.keys() {
            let item = SidebarOrganizationItem::Group(group_id.clone());
            if placed.insert(item.clone()) {
                self.placements.push(SidebarOrganizationPlacement {
                    item,
                    parent_folder_id: None,
                });
            }
        }
    }

    fn deduplicate_sibling_group_names(&mut self) {
        let mut seen_ids = BTreeSet::new();
        let mut group_ids = self
            .placements
            .iter()
            .filter_map(|placement| match &placement.item {
                SidebarOrganizationItem::Group(id) if seen_ids.insert(id.clone()) => {
                    Some(id.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        group_ids.extend(
            self.groups
                .keys()
                .filter(|id| seen_ids.insert((*id).clone()))
                .cloned(),
        );

        let mut used_names = BTreeMap::<(String, String, Option<String>), BTreeSet<String>>::new();
        for group_id in group_ids {
            let Some(group) = self.groups.get(&group_id) else {
                continue;
            };
            let name = group.name.clone();
            let scope = (group.project_id.clone(), group.workspace_id.clone());
            let parent = self.parent_of(&SidebarOrganizationItem::Group(group_id.clone()));
            let names = used_names.entry((scope.0, scope.1, parent)).or_default();
            let unique_name = next_unique_folder_name(&name, |candidate| {
                !names.contains(&comparable_folder_name(candidate))
            });
            names.insert(comparable_folder_name(&unique_name));
            if unique_name != name
                && let Some(group) = self.groups.get_mut(&group_id)
            {
                group.name = unique_name;
            }
        }
    }

    pub fn set_folder_auto_archive_after_days(
        &mut self,
        folder_id: &str,
        days: Option<u8>,
    ) -> bool {
        if days.is_some_and(|days| !(1..=SIDEBAR_AUTO_ARCHIVE_MAX_DAYS).contains(&days)) {
            return false;
        }
        let Some(project_id) = self
            .folders
            .get(folder_id)
            .and_then(|folder| folder.project_id.clone())
        else {
            return false;
        };

        let mut changed = false;
        if days.is_some() {
            for (candidate_id, folder) in &mut self.folders {
                if candidate_id != folder_id
                    && folder.project_id.as_deref() == Some(project_id.as_str())
                    && folder.auto_archive_after_days.take().is_some()
                {
                    changed = true;
                }
            }
        }
        let Some(folder) = self.folders.get_mut(folder_id) else {
            return changed;
        };
        if folder.auto_archive_after_days != days {
            folder.auto_archive_after_days = days;
            changed = true;
        }
        changed
    }

    pub fn apply_scheduled_archives(
        &mut self,
        sessions: &[AgentSession],
        pinned_session_ids: &BTreeSet<String>,
        now_ms: i64,
    ) -> bool {
        let targets = self
            .placements
            .iter()
            .filter_map(|placement| {
                let SidebarOrganizationItem::Folder(folder_id) = &placement.item else {
                    return None;
                };
                let folder = self.folders.get(folder_id)?;
                Some((
                    folder_id.clone(),
                    folder.project_id.clone()?,
                    folder.auto_archive_after_days?,
                ))
            })
            .collect::<Vec<_>>();
        if targets.is_empty() {
            return false;
        }

        let session_projects = sessions
            .iter()
            .map(|session| {
                (
                    session.id.as_str().to_string(),
                    session.project_id.as_str().to_string(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let activity_by_session = sessions
            .iter()
            .map(|session| {
                (
                    session.id.as_str().to_string(),
                    session.last_message_at_ms.max(session.created_at_ms),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let original = self.placements.clone();

        for (folder_id, project_id, days) in targets {
            let cutoff_ms = now_ms.saturating_sub(i64::from(days) * MILLIS_PER_DAY);
            let mut moving = sessions
                .iter()
                .filter(|session| {
                    session.project_id.as_str() == project_id
                        && session.archived_at_ms.is_none()
                        && session.deleted_at_ms.is_none()
                        && !pinned_session_ids.contains(session.id.as_str())
                        && self
                            .parent_of(&SidebarOrganizationItem::Session(
                                session.id.as_str().to_string(),
                            ))
                            .is_none()
                        && session.last_message_at_ms.max(session.created_at_ms) <= cutoff_ms
                })
                .map(|session| SidebarOrganizationItem::Session(session.id.as_str().to_string()))
                .collect::<Vec<_>>();
            moving.sort_by_key(|item| {
                (
                    std::cmp::Reverse(
                        activity_by_session
                            .get(item.id())
                            .copied()
                            .unwrap_or_default(),
                    ),
                    item.id().to_string(),
                )
            });
            if !moving.is_empty() {
                self.move_many_into(&moving, &folder_id, &session_projects);
            }
            self.sort_folder_sessions_by_activity(&folder_id, &activity_by_session);
        }

        self.placements != original
    }

    pub fn folder_contains_items(&self, folder_id: &str) -> bool {
        self.folders.contains_key(folder_id)
            && self.placements.iter().any(|placement| {
                matches!(
                    placement.item,
                    SidebarOrganizationItem::Project(_)
                        | SidebarOrganizationItem::Session(_)
                        | SidebarOrganizationItem::Group(_)
                ) && placement
                    .parent_folder_id
                    .as_deref()
                    .is_some_and(|parent_id| {
                        parent_id == folder_id || self.folder_is_descendant_of(parent_id, folder_id)
                    })
            })
    }

    pub fn folder_scope(&self, folder_id: &str) -> Option<SidebarOrganizationScope> {
        self.folders.get(folder_id).map(|folder| {
            folder.project_id.clone().map_or(
                SidebarOrganizationScope::Root,
                SidebarOrganizationScope::Project,
            )
        })
    }

    pub fn item_scope(
        &self,
        item: &SidebarOrganizationItem,
        session_projects: &BTreeMap<String, String>,
    ) -> Option<SidebarOrganizationScope> {
        match item {
            SidebarOrganizationItem::Folder(id) => self.folder_scope(id),
            SidebarOrganizationItem::Project(_) => Some(SidebarOrganizationScope::Root),
            SidebarOrganizationItem::Session(id) => session_projects
                .get(id)
                .cloned()
                .map(SidebarOrganizationScope::Project),
            SidebarOrganizationItem::Group(id) => self.group_scope(id),
        }
    }

    pub fn parent_of(&self, item: &SidebarOrganizationItem) -> Option<String> {
        self.placements
            .iter()
            .find(|placement| &placement.item == item)
            .and_then(|placement| placement.parent_folder_id.clone())
    }

    /// The one folder that holds every item in `items`.
    ///
    /// A group built from sessions the reader filed together has to stay where
    /// those sessions were: the group takes their shared folder instead of
    /// reappearing at the project root. Items filed in different folders, or not
    /// filed at all, have no shared parent and answer `None`.
    pub fn common_parent_folder(&self, items: &[SidebarOrganizationItem]) -> Option<String> {
        let mut parent: Option<String> = None;
        for item in items {
            let item_parent = self.parent_of(item)?;
            match parent.as_deref() {
                Some(expected) if expected == item_parent => {}
                Some(_) => return None,
                None => parent = Some(item_parent),
            }
        }
        parent
    }

    pub fn ordered_children(
        &self,
        parent_folder_id: Option<&str>,
        available_items: &[SidebarOrganizationItem],
    ) -> Vec<SidebarOrganizationItem> {
        let available = available_items.iter().cloned().collect::<BTreeSet<_>>();
        let mut seen = BTreeSet::new();
        let mut children = self
            .placements
            .iter()
            .filter(|placement| placement.parent_folder_id.as_deref() == parent_folder_id)
            .filter_map(|placement| {
                (available.contains(&placement.item) && seen.insert(placement.item.clone()))
                    .then_some(placement.item.clone())
            })
            .collect::<Vec<_>>();
        if parent_folder_id.is_none() {
            // Newly discovered items without a placement fall back to the scope
            // root; placed items must appear only below their recorded parent.
            // Unplaced sessions default above folders, groups, and older
            // sessions (below pinned items once projected), while other
            // unplaced items stay at the tail.
            let placed = self
                .placements
                .iter()
                .map(|placement| placement.item.clone())
                .collect::<BTreeSet<_>>();
            let mut unplaced_sessions = Vec::new();
            let mut unplaced_other = Vec::new();
            for item in available_items {
                if !placed.contains(item) && seen.insert(item.clone()) {
                    if matches!(item, SidebarOrganizationItem::Session(_)) {
                        unplaced_sessions.push(item.clone());
                    } else {
                        unplaced_other.push(item.clone());
                    }
                }
            }
            if !unplaced_sessions.is_empty() {
                children.splice(0..0, unplaced_sessions);
            }
            children.extend(unplaced_other);
        }
        children
    }

    pub fn can_move_relative(
        &self,
        moving: &SidebarOrganizationItem,
        target: &SidebarOrganizationItem,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        let moving_scope = self.item_scope(moving, session_projects);
        if moving == target
            || moving_scope.is_none()
            || moving_scope != self.item_scope(target, session_projects)
        {
            return false;
        }
        let target_parent = self.parent_of(target);
        !matches!(moving, SidebarOrganizationItem::Folder(folder_id) if target_parent.as_deref() == Some(folder_id) || target_parent.as_deref().is_some_and(|parent_id| self.folder_is_descendant_of(parent_id, folder_id)))
            && !matches!(moving, SidebarOrganizationItem::Folder(folder_id) if !self.folder_move_fits(folder_id, target_parent.as_deref()))
            && !matches!(moving, SidebarOrganizationItem::Folder(folder_id) if !self.folder_name_available_at_parent(folder_id, target_parent.as_deref()))
    }

    pub fn can_move_into(
        &self,
        moving: &SidebarOrganizationItem,
        target_folder_id: &str,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        let target = SidebarOrganizationItem::Folder(target_folder_id.to_string());
        let moving_scope = self.item_scope(moving, session_projects);
        if moving_scope.is_none() || moving_scope != self.item_scope(&target, session_projects) {
            return false;
        }
        !matches!(moving, SidebarOrganizationItem::Folder(folder_id) if folder_id == target_folder_id || self.folder_is_descendant_of(target_folder_id, folder_id))
            && !matches!(moving, SidebarOrganizationItem::Folder(folder_id) if !self.folder_move_fits(folder_id, Some(target_folder_id)))
            && !matches!(moving, SidebarOrganizationItem::Folder(folder_id) if !self.folder_name_available_at_parent(folder_id, Some(target_folder_id)))
    }

    pub fn move_relative(
        &mut self,
        moving: &SidebarOrganizationItem,
        target: &SidebarOrganizationItem,
        after: bool,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        self.move_many_relative(
            std::slice::from_ref(moving),
            target,
            after,
            session_projects,
        )
    }

    pub fn can_move_many_relative(
        &self,
        moving: &[SidebarOrganizationItem],
        target: &SidebarOrganizationItem,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        self.valid_moving_items(moving)
            && !moving.contains(target)
            && moving
                .iter()
                .all(|item| self.can_move_relative(item, target, session_projects))
    }

    pub fn move_many_relative(
        &mut self,
        moving: &[SidebarOrganizationItem],
        target: &SidebarOrganizationItem,
        after: bool,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        if !self.can_move_many_relative(moving, target, session_projects) {
            return false;
        }
        let Some(target_parent) = self
            .placements
            .iter()
            .find(|placement| &placement.item == target)
            .map(|placement| placement.parent_folder_id.clone())
        else {
            return false;
        };
        let moving_placements = moving
            .iter()
            .map(|item| {
                self.placements
                    .iter()
                    .find(|placement| &placement.item == item)
                    .cloned()
            })
            .collect::<Option<Vec<_>>>();
        let Some(mut moving_placements) = moving_placements else {
            return false;
        };
        let original = self.placements.clone();
        let moving_set = moving.iter().cloned().collect::<BTreeSet<_>>();
        self.placements
            .retain(|placement| !moving_set.contains(&placement.item));
        let Some(target_index) = self
            .placements
            .iter()
            .position(|placement| &placement.item == target)
        else {
            self.placements = original;
            return false;
        };
        for placement in &mut moving_placements {
            placement.parent_folder_id.clone_from(&target_parent);
        }
        let insertion_index = target_index + usize::from(after);
        self.placements
            .splice(insertion_index..insertion_index, moving_placements);
        self.placements != original
    }

    pub fn move_into(
        &mut self,
        moving: &SidebarOrganizationItem,
        target_folder_id: &str,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        self.move_many_into(
            std::slice::from_ref(moving),
            target_folder_id,
            session_projects,
        )
    }

    pub fn can_move_many_into(
        &self,
        moving: &[SidebarOrganizationItem],
        target_folder_id: &str,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        self.valid_moving_items(moving)
            && moving
                .iter()
                .all(|item| self.can_move_into(item, target_folder_id, session_projects))
    }

    pub fn move_many_into(
        &mut self,
        moving: &[SidebarOrganizationItem],
        target_folder_id: &str,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        if !self.can_move_many_into(moving, target_folder_id, session_projects) {
            return false;
        }
        let moving_placements = moving
            .iter()
            .map(|item| {
                self.placements
                    .iter()
                    .find(|placement| &placement.item == item)
                    .cloned()
            })
            .collect::<Option<Vec<_>>>();
        let Some(mut moving_placements) = moving_placements else {
            return false;
        };
        let original = self.placements.clone();
        let moving_set = moving.iter().cloned().collect::<BTreeSet<_>>();
        self.placements
            .retain(|placement| !moving_set.contains(&placement.item));
        for placement in &mut moving_placements {
            placement.parent_folder_id = Some(target_folder_id.to_string());
        }
        let insertion_index = self.folder_child_insertion_index(target_folder_id);
        self.placements
            .splice(insertion_index..insertion_index, moving_placements);
        self.placements != original
    }

    /// Files an item under `folder_id`, inserting the placement when the tree
    /// has never seen the item before.
    ///
    /// [`Self::move_into`] only re-parents items that already carry a placement.
    /// A Session created moments ago has none yet, so the new-session flow needs
    /// an insert that honors the same scope rule: an item only lands in a folder
    /// that shares its scope. A newly created session is inserted ahead of the
    /// folder's existing children (subfolders, session groups, and older
    /// sessions) so it sits right below pinned rows; other items append at the
    /// end, matching a drop into that folder.
    pub fn place_into_folder(
        &mut self,
        item: &SidebarOrganizationItem,
        target_folder_id: &str,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        if !self.can_move_into(item, target_folder_id, session_projects) {
            return false;
        }
        if self
            .placements
            .iter()
            .any(|placement| &placement.item == item)
        {
            return self.move_into(item, target_folder_id, session_projects);
        }
        let insertion_index = if matches!(item, SidebarOrganizationItem::Session(_)) {
            self.folder_first_child_insertion_index(target_folder_id)
        } else {
            self.folder_child_insertion_index(target_folder_id)
        };
        self.placements.insert(
            insertion_index,
            SidebarOrganizationPlacement {
                item: item.clone(),
                parent_folder_id: Some(target_folder_id.to_string()),
            },
        );
        true
    }

    /// Where a newly created session filed directly into `target_folder_id`
    /// belongs: ahead of the folder's existing children, or directly below the
    /// folder row when it has none.
    fn folder_first_child_insertion_index(&self, target_folder_id: &str) -> usize {
        self.placements
            .iter()
            .position(|placement| placement.parent_folder_id.as_deref() == Some(target_folder_id))
            .unwrap_or_else(|| {
                self.placements
                    .iter()
                    .position(|placement| {
                        placement.item
                            == SidebarOrganizationItem::Folder(target_folder_id.to_string())
                    })
                    .map_or(self.placements.len(), |index| index + 1)
            })
    }

    /// Where a new child of `target_folder_id` belongs: after the folder's last
    /// existing child, or directly below the folder row when it has none.
    fn folder_child_insertion_index(&self, target_folder_id: &str) -> usize {
        self.placements
            .iter()
            .rposition(|placement| placement.parent_folder_id.as_deref() == Some(target_folder_id))
            .map_or_else(
                || {
                    self.placements
                        .iter()
                        .position(|placement| {
                            placement.item
                                == SidebarOrganizationItem::Folder(target_folder_id.to_string())
                        })
                        .map_or(self.placements.len(), |index| index + 1)
                },
                |index| index + 1,
            )
    }

    pub fn move_to_scope_root_end(
        &mut self,
        moving: &SidebarOrganizationItem,
        scope: &SidebarOrganizationScope,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        self.move_many_to_scope_root_end(std::slice::from_ref(moving), scope, session_projects)
    }

    pub fn can_move_many_to_scope_root(
        &self,
        moving: &[SidebarOrganizationItem],
        scope: &SidebarOrganizationScope,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        self.valid_moving_items(moving)
            && moving
                .iter()
                .all(|item| self.can_move_to_scope_root(item, scope, session_projects))
    }

    pub fn move_many_to_scope_root_end(
        &mut self,
        moving: &[SidebarOrganizationItem],
        scope: &SidebarOrganizationScope,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        if !self.can_move_many_to_scope_root(moving, scope, session_projects) {
            return false;
        }
        let moving_placements = moving
            .iter()
            .map(|item| {
                self.placements
                    .iter()
                    .find(|placement| &placement.item == item)
                    .cloned()
            })
            .collect::<Option<Vec<_>>>();
        let Some(mut moving_placements) = moving_placements else {
            return false;
        };
        let original = self.placements.clone();
        let moving_set = moving.iter().cloned().collect::<BTreeSet<_>>();
        self.placements
            .retain(|placement| !moving_set.contains(&placement.item));
        for placement in &mut moving_placements {
            placement.parent_folder_id = None;
        }
        let insertion_index = self
            .placements
            .iter()
            .enumerate()
            .filter(|(_, placement)| placement.parent_folder_id.is_none())
            .filter(|(_, placement)| {
                self.item_scope(&placement.item, session_projects).as_ref() == Some(scope)
            })
            .map(|(index, _)| index + 1)
            .next_back()
            .unwrap_or(self.placements.len());
        self.placements
            .splice(insertion_index..insertion_index, moving_placements);
        self.placements != original
    }

    pub fn can_move_to_scope_root(
        &self,
        moving: &SidebarOrganizationItem,
        scope: &SidebarOrganizationScope,
        session_projects: &BTreeMap<String, String>,
    ) -> bool {
        self.item_scope(moving, session_projects).as_ref() == Some(scope)
            && !matches!(moving, SidebarOrganizationItem::Folder(folder_id) if !self.folder_name_available_at_parent(folder_id, None))
    }

    fn valid_moving_items(&self, moving: &[SidebarOrganizationItem]) -> bool {
        !moving.is_empty()
            && moving.iter().cloned().collect::<BTreeSet<_>>().len() == moving.len()
            && (moving.len() == 1
                || moving
                    .iter()
                    .all(|item| !matches!(item, SidebarOrganizationItem::Folder(_))))
    }

    fn sort_folder_sessions_by_activity(
        &mut self,
        folder_id: &str,
        activity_by_session: &BTreeMap<String, i64>,
    ) {
        let mut sessions = self
            .placements
            .iter()
            .filter(|placement| placement.parent_folder_id.as_deref() == Some(folder_id))
            .filter(|placement| {
                matches!(
                    &placement.item,
                    SidebarOrganizationItem::Session(session_id)
                        if activity_by_session.contains_key(session_id)
                )
            })
            .cloned()
            .collect::<Vec<_>>();
        sessions.sort_by_key(|placement| {
            (
                std::cmp::Reverse(
                    activity_by_session
                        .get(placement.item.id())
                        .copied()
                        .unwrap_or_default(),
                ),
                placement.item.id().to_string(),
            )
        });
        let mut sessions = sessions.into_iter();
        for placement in &mut self.placements {
            if placement.parent_folder_id.as_deref() == Some(folder_id)
                && matches!(
                    &placement.item,
                    SidebarOrganizationItem::Session(session_id)
                        if activity_by_session.contains_key(session_id)
                )
                && let Some(next) = sessions.next()
            {
                *placement = next;
            }
        }
    }

    pub fn toggle_collapsed(&mut self, folder_id: &str) -> Option<bool> {
        if !self.folders.contains_key(folder_id) {
            return None;
        }
        if self.collapsed_folder_ids.remove(folder_id) {
            Some(false)
        } else {
            self.collapsed_folder_ids.insert(folder_id.to_string());
            Some(true)
        }
    }

    pub fn folder_is_descendant_of(&self, folder_id: &str, ancestor_id: &str) -> bool {
        let mut current = Some(folder_id.to_string());
        let mut seen = BTreeSet::new();
        while let Some(id) = current {
            if !seen.insert(id.clone()) {
                return false;
            }
            let Some(parent) = self.parent_of(&SidebarOrganizationItem::Folder(id)) else {
                return false;
            };
            if parent == ancestor_id {
                return true;
            }
            current = Some(parent);
        }
        false
    }

    fn align_root_session_order(
        &mut self,
        ordered_session_projects: &[(String, String)],
        pinned_session_ids: &BTreeSet<String>,
    ) {
        let desired_positions = ordered_session_projects
            .iter()
            .enumerate()
            .map(|(index, (session_id, _))| (session_id.clone(), index))
            .collect::<BTreeMap<_, _>>();
        let session_projects = ordered_session_projects
            .iter()
            .cloned()
            .collect::<BTreeMap<_, _>>();
        let mut slots_by_band = BTreeMap::<(String, bool), Vec<usize>>::new();
        for (index, placement) in self.placements.iter().enumerate() {
            let SidebarOrganizationItem::Session(session_id) = &placement.item else {
                continue;
            };
            if placement.parent_folder_id.is_some() {
                continue;
            }
            if let Some(project_id) = session_projects.get(session_id) {
                let pinned = pinned_session_ids.contains(session_id);
                slots_by_band
                    .entry((project_id.clone(), pinned))
                    .or_default()
                    .push(index);
            }
        }

        for slots in slots_by_band.into_values() {
            let mut sessions = slots
                .iter()
                .map(|index| self.placements[*index].item.clone())
                .collect::<Vec<_>>();
            sessions.sort_by_key(|item| {
                desired_positions
                    .get(item.id())
                    .copied()
                    .unwrap_or(usize::MAX)
            });
            for (index, item) in slots.into_iter().zip(sessions) {
                self.placements[index].item = item;
            }
        }
    }

    fn folder_depth(&self, folder_id: &str) -> usize {
        let mut depth = 0;
        let mut current = Some(folder_id.to_string());
        let mut seen = BTreeSet::new();
        while let Some(id) = current {
            if !seen.insert(id.clone()) {
                return SIDEBAR_FOLDER_DEPTH_LIMIT;
            }
            current = self.parent_of(&SidebarOrganizationItem::Folder(id));
            depth += 1;
            if depth >= SIDEBAR_FOLDER_DEPTH_LIMIT {
                break;
            }
        }
        depth
    }

    fn folder_move_fits(&self, folder_id: &str, parent_folder_id: Option<&str>) -> bool {
        let parent_depth = match parent_folder_id {
            Some(parent_id) if self.folders.contains_key(parent_id) => self.folder_depth(parent_id),
            Some(_) => return false,
            None => 0,
        };
        parent_depth.saturating_add(self.folder_subtree_height(folder_id))
            <= SIDEBAR_FOLDER_DEPTH_LIMIT
    }

    fn folder_subtree_height(&self, folder_id: &str) -> usize {
        self.folders
            .keys()
            .filter_map(|candidate_id| self.folder_distance_from(candidate_id, folder_id))
            .max()
            .unwrap_or(1)
    }

    fn folder_name_available_at_parent(
        &self,
        folder_id: &str,
        parent_folder_id: Option<&str>,
    ) -> bool {
        let Some(folder) = self.folders.get(folder_id) else {
            return false;
        };
        self.folder_name_is_available_at(
            Some(folder_id),
            &folder.name,
            folder.project_id.as_deref(),
            folder.workspace_id.as_deref(),
            parent_folder_id,
        )
    }

    fn folder_name_is_available_at(
        &self,
        excluded_folder_id: Option<&str>,
        name: &str,
        project_id: Option<&str>,
        workspace_id: Option<&str>,
        parent_folder_id: Option<&str>,
    ) -> bool {
        let comparable_name = comparable_folder_name(name);
        !self.folders.iter().any(|(candidate_id, folder)| {
            excluded_folder_id != Some(candidate_id.as_str())
                && folder.project_id.as_deref() == project_id
                && folder.workspace_id.as_deref() == workspace_id
                && self
                    .parent_of(&SidebarOrganizationItem::Folder(candidate_id.clone()))
                    .as_deref()
                    == parent_folder_id
                && comparable_folder_name(&folder.name) == comparable_name
        })
    }

    fn folder_distance_from(&self, folder_id: &str, ancestor_id: &str) -> Option<usize> {
        let mut current = folder_id.to_string();
        let mut distance = 1_usize;
        let mut seen = BTreeSet::new();
        loop {
            if current == ancestor_id {
                return Some(distance);
            }
            if !seen.insert(current.clone()) {
                return None;
            }
            current = self.parent_of(&SidebarOrganizationItem::Folder(current))?;
            distance = distance.saturating_add(1);
        }
    }

    fn ensure_folder_placements(&mut self) {
        let mut placed = self
            .placements
            .iter()
            .map(|placement| placement.item.clone())
            .collect::<BTreeSet<_>>();
        for folder_id in self.folders.keys() {
            let item = SidebarOrganizationItem::Folder(folder_id.clone());
            if placed.insert(item.clone()) {
                self.placements.push(SidebarOrganizationPlacement {
                    item,
                    parent_folder_id: None,
                });
            }
        }
    }

    fn enforce_placement_limit(&mut self) {
        let folder_count = self
            .placements
            .iter()
            .filter(|placement| matches!(placement.item, SidebarOrganizationItem::Folder(_)))
            .count();
        let mut remaining_non_folders =
            SIDEBAR_ORGANIZATION_ITEM_LIMIT.saturating_sub(folder_count);
        self.placements.retain(|placement| {
            if matches!(placement.item, SidebarOrganizationItem::Folder(_)) {
                return true;
            }
            let retain = remaining_non_folders > 0;
            remaining_non_folders = remaining_non_folders.saturating_sub(1);
            retain
        });
    }

    fn repair_parents(&mut self) {
        let folder_scopes = self
            .folders
            .iter()
            .map(|(id, folder)| {
                (
                    id.clone(),
                    (folder.project_id.clone(), folder.workspace_id.clone()),
                )
            })
            .collect::<BTreeMap<_, _>>();
        for placement in &mut self.placements {
            let Some(parent_id) = placement.parent_folder_id.as_ref() else {
                continue;
            };
            let valid =
                folder_scopes
                    .get(parent_id)
                    .is_some_and(|parent_scope| match &placement.item {
                        SidebarOrganizationItem::Folder(folder_id) => {
                            folder_id != parent_id
                                && folder_scopes
                                    .get(folder_id)
                                    .is_some_and(|scope| scope.0 == parent_scope.0)
                        }
                        SidebarOrganizationItem::Project(_) => {
                            parent_scope.0.is_none() && parent_scope.1.is_none()
                        }
                        SidebarOrganizationItem::Session(_) => parent_scope.0.is_some(),
                        SidebarOrganizationItem::Group(_) => parent_scope.0.is_some(),
                    });
            if !valid {
                placement.parent_folder_id = None;
            }
        }

        let folder_ids = self.folders.keys().cloned().collect::<Vec<_>>();
        for folder_id in folder_ids {
            let mut current = Some(folder_id.clone());
            let mut seen = BTreeSet::new();
            let mut invalid = false;
            for _ in 0..SIDEBAR_FOLDER_DEPTH_LIMIT {
                let Some(id) = current.as_ref() else {
                    break;
                };
                if !seen.insert(id.clone()) {
                    invalid = true;
                    break;
                }
                current = self.parent_of(&SidebarOrganizationItem::Folder(id.clone()));
            }
            if current.is_some() {
                invalid = true;
            }
            if invalid
                && let Some(placement) = self.placements.iter_mut().find(|placement| {
                    placement.item == SidebarOrganizationItem::Folder(folder_id.clone())
                })
            {
                placement.parent_folder_id = None;
            }
        }
    }

    fn deduplicate_sibling_folder_names(&mut self) {
        let mut seen_ids = BTreeSet::new();
        let mut folder_ids = self
            .placements
            .iter()
            .filter_map(|placement| match &placement.item {
                SidebarOrganizationItem::Folder(id) if seen_ids.insert(id.clone()) => {
                    Some(id.clone())
                }
                SidebarOrganizationItem::Folder(_)
                | SidebarOrganizationItem::Project(_)
                | SidebarOrganizationItem::Session(_)
                | SidebarOrganizationItem::Group(_) => None,
            })
            .collect::<Vec<_>>();
        folder_ids.extend(
            self.folders
                .keys()
                .filter(|id| seen_ids.insert((*id).clone()))
                .cloned(),
        );

        let mut used_names =
            BTreeMap::<(Option<String>, Option<String>, Option<String>), BTreeSet<String>>::new();
        for folder_id in folder_ids {
            let Some(folder) = self.folders.get(&folder_id) else {
                continue;
            };
            let name = folder.name.clone();
            let scope = folder.project_id.clone();
            let workspace = folder.workspace_id.clone();
            let parent = self.parent_of(&SidebarOrganizationItem::Folder(folder_id.clone()));
            let names = used_names.entry((scope, workspace, parent)).or_default();
            let unique_name = next_unique_folder_name(&name, |candidate| {
                !names.contains(&comparable_folder_name(candidate))
            });
            names.insert(comparable_folder_name(&unique_name));
            if unique_name != name
                && let Some(folder) = self.folders.get_mut(&folder_id)
            {
                folder.name = unique_name;
            }
        }
    }

    fn enforce_one_auto_archive_folder_per_project(&mut self) {
        let mut claimed_projects = BTreeSet::new();
        for placement in &self.placements {
            let SidebarOrganizationItem::Folder(folder_id) = &placement.item else {
                continue;
            };
            let Some(folder) = self.folders.get_mut(folder_id) else {
                continue;
            };
            let Some(project_id) = folder.project_id.as_ref() else {
                folder.auto_archive_after_days = None;
                continue;
            };
            if folder.auto_archive_after_days.is_some()
                && !claimed_projects.insert(project_id.clone())
            {
                folder.auto_archive_after_days = None;
            }
        }
    }

    /// Archives a project-scoped folder together with every nested folder,
    /// session group, and session inside its subtree.
    ///
    /// Root-level folders (those without `project_id`, which hold projects) are
    /// not archived by this operation and return `None`.
    pub fn archive_folder(
        &mut self,
        folder_id: &str,
        archived_at_ms: i64,
    ) -> Option<ArchivedContainerResult> {
        let root_folder = self.folders.get(folder_id)?;
        root_folder.project_id.as_ref()?;

        let mut subtree_folder_ids = Vec::new();
        let mut subtree_folder_set = BTreeSet::new();
        let mut queue = std::collections::VecDeque::from([folder_id.to_string()]);
        subtree_folder_set.insert(folder_id.to_string());
        while let Some(current_id) = queue.pop_front() {
            subtree_folder_ids.push(current_id.clone());
            for placement in &self.placements {
                let SidebarOrganizationItem::Folder(child_id) = &placement.item else {
                    continue;
                };
                if placement.parent_folder_id.as_deref() == Some(current_id.as_str())
                    && self.folders.contains_key(child_id)
                    && subtree_folder_set.insert(child_id.clone())
                {
                    queue.push_back(child_id.clone());
                }
            }
        }

        let mut parent_by_folder = BTreeMap::<String, Option<String>>::new();
        let mut direct_sessions_by_folder = BTreeMap::<String, Vec<String>>::new();
        let mut subtree_group_entries = Vec::<(String, String)>::new();
        for placement in &self.placements {
            match &placement.item {
                SidebarOrganizationItem::Folder(fid) if subtree_folder_set.contains(fid) => {
                    parent_by_folder.insert(fid.clone(), placement.parent_folder_id.clone());
                }
                SidebarOrganizationItem::Session(sid) => {
                    if let Some(parent_id) = placement.parent_folder_id.as_ref()
                        && subtree_folder_set.contains(parent_id)
                    {
                        let entry = direct_sessions_by_folder
                            .entry(parent_id.clone())
                            .or_default();
                        if !entry.contains(sid) {
                            entry.push(sid.clone());
                        }
                    }
                }
                SidebarOrganizationItem::Group(gid) => {
                    if let Some(parent_id) = placement.parent_folder_id.as_ref()
                        && subtree_folder_set.contains(parent_id)
                        && self.groups.contains_key(gid)
                    {
                        subtree_group_entries.push((gid.clone(), parent_id.clone()));
                    }
                }
                _ => {}
            }
        }

        let mut all_session_ids = Vec::new();
        let mut seen_sessions = BTreeSet::new();
        let mut archived_folder_ids = Vec::new();
        for fid in &subtree_folder_ids {
            let Some(folder) = self.folders.remove(fid) else {
                continue;
            };
            self.collapsed_folder_ids.remove(fid);
            let original_parent = parent_by_folder.get(fid).cloned().flatten();
            let archived_parent = if fid == folder_id {
                None
            } else {
                original_parent
                    .clone()
                    .filter(|pid| subtree_folder_set.contains(pid))
            };
            let direct_session_ids = direct_sessions_by_folder.remove(fid).unwrap_or_default();
            for sid in &direct_session_ids {
                if seen_sessions.insert(sid.clone()) {
                    all_session_ids.push(sid.clone());
                }
            }
            self.archived_folders.insert(
                fid.clone(),
                ArchivedSidebarFolder {
                    folder,
                    original_parent_folder_id: original_parent,
                    archived_parent_folder_id: archived_parent,
                    direct_session_ids,
                    archived_at_ms,
                },
            );
            archived_folder_ids.push(fid.clone());
        }

        let mut archived_group_ids = Vec::new();
        let mut archived_group_set = BTreeSet::new();
        for (gid, parent_id) in subtree_group_entries {
            if !archived_group_set.insert(gid.clone()) {
                continue;
            }
            let Some(group) = self.groups.remove(&gid) else {
                continue;
            };
            self.collapsed_group_ids.remove(&gid);
            for sid in &group.member_session_ids {
                if seen_sessions.insert(sid.clone()) {
                    all_session_ids.push(sid.clone());
                }
            }
            self.archived_groups.insert(
                gid.clone(),
                ArchivedSessionGroup {
                    group,
                    original_parent_folder_id: Some(parent_id.clone()),
                    archived_parent_folder_id: Some(parent_id),
                    archived_at_ms,
                },
            );
            archived_group_ids.push(gid);
        }

        self.placements.retain(|placement| match &placement.item {
            SidebarOrganizationItem::Folder(fid) => !subtree_folder_set.contains(fid),
            SidebarOrganizationItem::Group(gid) => !archived_group_set.contains(gid),
            SidebarOrganizationItem::Session(sid) => !seen_sessions.contains(sid),
            SidebarOrganizationItem::Project(_) => true,
        });

        Some(ArchivedContainerResult {
            session_ids: all_session_ids,
            archived_folder_ids,
            archived_group_ids,
        })
    }

    /// Archives a session group together with all of its member sessions.
    pub fn archive_group(
        &mut self,
        group_id: &str,
        archived_at_ms: i64,
    ) -> Option<ArchivedContainerResult> {
        let group = self.groups.remove(group_id)?;
        let original_parent_folder_id =
            self.parent_of(&SidebarOrganizationItem::Group(group_id.to_string()));
        self.collapsed_group_ids.remove(group_id);
        let session_ids = group.member_session_ids.clone();
        let session_set = session_ids.iter().cloned().collect::<BTreeSet<_>>();
        self.placements.retain(|placement| match &placement.item {
            SidebarOrganizationItem::Group(gid) => gid != group_id,
            SidebarOrganizationItem::Session(sid) => !session_set.contains(sid),
            _ => true,
        });
        self.archived_groups.insert(
            group_id.to_string(),
            ArchivedSessionGroup {
                group,
                original_parent_folder_id,
                archived_parent_folder_id: None,
                archived_at_ms,
            },
        );
        Some(ArchivedContainerResult {
            session_ids,
            archived_folder_ids: Vec::new(),
            archived_group_ids: vec![group_id.to_string()],
        })
    }

    /// Restores an archived folder subtree (including nested folders, nested
    /// groups, and direct session placements) back into the active organization.
    pub fn restore_archived_folder(&mut self, folder_id: &str) -> Option<RestoredContainerResult> {
        if !self.archived_folders.contains_key(folder_id) {
            return None;
        }
        let subtree_folder_ids = self.archived_folder_descendant_folder_ids(folder_id);
        let subtree_folder_set = subtree_folder_ids.iter().cloned().collect::<BTreeSet<_>>();
        let subtree_group_ids = self.archived_folder_descendant_group_ids(folder_id);

        let mut all_session_ids = Vec::new();
        let mut seen_sessions = BTreeSet::new();
        let mut restored_folder_ids = Vec::new();

        for fid in &subtree_folder_ids {
            let Some(archived) = self.archived_folders.remove(fid) else {
                continue;
            };
            let parent_folder_id = if fid == folder_id {
                archived.original_parent_folder_id.filter(|pid| {
                    self.folders
                        .get(pid)
                        .is_some_and(|parent| parent.project_id == archived.folder.project_id)
                })
            } else {
                archived
                    .archived_parent_folder_id
                    .filter(|pid| subtree_folder_set.contains(pid))
            };
            self.folders.insert(fid.clone(), archived.folder);
            self.placements
                .retain(|p| p.item != SidebarOrganizationItem::Folder(fid.clone()));
            self.placements.push(SidebarOrganizationPlacement {
                item: SidebarOrganizationItem::Folder(fid.clone()),
                parent_folder_id,
            });
            for sid in archived.direct_session_ids {
                if seen_sessions.insert(sid.clone()) {
                    all_session_ids.push(sid.clone());
                }
                self.placements
                    .retain(|p| p.item != SidebarOrganizationItem::Session(sid.clone()));
                self.placements.push(SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Session(sid),
                    parent_folder_id: Some(fid.clone()),
                });
            }
            restored_folder_ids.push(fid.clone());
        }

        let mut restored_group_ids = Vec::new();
        for gid in subtree_group_ids {
            let Some(archived) = self.archived_groups.remove(&gid) else {
                continue;
            };
            let parent_folder_id = archived
                .archived_parent_folder_id
                .filter(|pid| self.folders.contains_key(pid));
            for sid in &archived.group.member_session_ids {
                if seen_sessions.insert(sid.clone()) {
                    all_session_ids.push(sid.clone());
                }
                self.placements
                    .retain(|p| p.item != SidebarOrganizationItem::Session(sid.clone()));
            }
            self.groups.insert(gid.clone(), archived.group);
            self.placements
                .retain(|p| p.item != SidebarOrganizationItem::Group(gid.clone()));
            self.placements.push(SidebarOrganizationPlacement {
                item: SidebarOrganizationItem::Group(gid.clone()),
                parent_folder_id,
            });
            restored_group_ids.push(gid);
        }

        self.repair_parents();
        self.enforce_one_auto_archive_folder_per_project();
        self.deduplicate_sibling_folder_names();
        self.deduplicate_sibling_group_names();

        Some(RestoredContainerResult {
            session_ids: all_session_ids,
            restored_folder_ids,
            restored_group_ids,
        })
    }

    /// Restores an archived session group back into the active organization.
    pub fn restore_archived_group(&mut self, group_id: &str) -> Option<RestoredContainerResult> {
        let archived = self.archived_groups.remove(group_id)?;
        let parent_folder_id = archived.original_parent_folder_id.filter(|pid| {
            self.folders.get(pid).is_some_and(|parent| {
                parent.project_id.as_deref() == Some(&archived.group.project_id)
            })
        });
        let session_ids = archived.group.member_session_ids.clone();
        for sid in &session_ids {
            self.placements
                .retain(|p| p.item != SidebarOrganizationItem::Session(sid.clone()));
        }
        self.groups.insert(group_id.to_string(), archived.group);
        self.placements
            .retain(|p| p.item != SidebarOrganizationItem::Group(group_id.to_string()));
        self.placements.push(SidebarOrganizationPlacement {
            item: SidebarOrganizationItem::Group(group_id.to_string()),
            parent_folder_id,
        });
        self.repair_parents();
        self.deduplicate_sibling_group_names();
        Some(RestoredContainerResult {
            session_ids,
            restored_folder_ids: Vec::new(),
            restored_group_ids: vec![group_id.to_string()],
        })
    }

    /// Permanently removes an archived folder subtree and returns all session
    /// ids that belonged to it so the caller can delete them from storage.
    pub fn delete_archived_folder(&mut self, folder_id: &str) -> Option<Vec<String>> {
        if !self.archived_folders.contains_key(folder_id) {
            return None;
        }
        let session_ids = self.archived_folder_descendant_session_ids(folder_id);
        let folder_ids = self.archived_folder_descendant_folder_ids(folder_id);
        let group_ids = self.archived_folder_descendant_group_ids(folder_id);
        for fid in folder_ids {
            self.archived_folders.remove(&fid);
        }
        for gid in group_ids {
            self.archived_groups.remove(&gid);
        }
        Some(session_ids)
    }

    /// Permanently removes an archived session group and returns its member
    /// session ids so the caller can delete them from storage.
    pub fn delete_archived_group(&mut self, group_id: &str) -> Option<Vec<String>> {
        let archived = self.archived_groups.remove(group_id)?;
        Some(archived.group.member_session_ids)
    }

    /// Detaches a single session id from any archived folder or archived group
    /// (e.g. when that session is restored or deleted individually). Empty
    /// archived groups are removed automatically.
    pub fn detach_archived_session(&mut self, session_id: &str) -> bool {
        let mut changed = false;
        for archived in self.archived_folders.values_mut() {
            let before = archived.direct_session_ids.len();
            archived.direct_session_ids.retain(|id| id != session_id);
            if archived.direct_session_ids.len() != before {
                changed = true;
            }
        }
        let mut empty_groups = Vec::new();
        for (group_id, archived) in &mut self.archived_groups {
            let before = archived.group.member_session_ids.len();
            archived
                .group
                .member_session_ids
                .retain(|id| id != session_id);
            if archived.group.member_session_ids.len() != before {
                changed = true;
                archived.group.normalize();
                if archived.group.is_empty() {
                    empty_groups.push(group_id.clone());
                }
            }
        }
        for group_id in empty_groups {
            self.archived_groups.remove(&group_id);
        }
        changed
    }

    /// Returns `folder_id` followed by all descendant archived folder ids in
    /// breadth-first order.
    pub fn archived_folder_descendant_folder_ids(&self, folder_id: &str) -> Vec<String> {
        if !self.archived_folders.contains_key(folder_id) {
            return Vec::new();
        }
        let mut ordered = Vec::new();
        let mut seen = BTreeSet::from([folder_id.to_string()]);
        let mut queue = std::collections::VecDeque::from([folder_id.to_string()]);
        while let Some(current) = queue.pop_front() {
            ordered.push(current.clone());
            for (candidate_id, archived) in &self.archived_folders {
                if archived.archived_parent_folder_id.as_deref() == Some(current.as_str())
                    && seen.insert(candidate_id.clone())
                {
                    queue.push_back(candidate_id.clone());
                }
            }
        }
        ordered
    }

    /// Returns all archived group ids nested inside `folder_id` or any of its
    /// descendant archived folders.
    pub fn archived_folder_descendant_group_ids(&self, folder_id: &str) -> Vec<String> {
        let folder_ids = self
            .archived_folder_descendant_folder_ids(folder_id)
            .into_iter()
            .collect::<BTreeSet<_>>();
        if folder_ids.is_empty() {
            return Vec::new();
        }
        self.archived_groups
            .iter()
            .filter_map(|(gid, archived)| {
                archived
                    .archived_parent_folder_id
                    .as_ref()
                    .filter(|pid| folder_ids.contains(*pid))
                    .map(|_| gid.clone())
            })
            .collect()
    }

    /// Returns all session ids belonging to `folder_id` (direct sessions,
    /// sessions in descendant archived folders, and members of archived groups
    /// inside the subtree).
    pub fn archived_folder_descendant_session_ids(&self, folder_id: &str) -> Vec<String> {
        let folder_ids = self.archived_folder_descendant_folder_ids(folder_id);
        let group_ids = self.archived_folder_descendant_group_ids(folder_id);
        let mut sessions = Vec::new();
        let mut seen = BTreeSet::new();
        for fid in &folder_ids {
            if let Some(archived) = self.archived_folders.get(fid) {
                for sid in &archived.direct_session_ids {
                    if seen.insert(sid.clone()) {
                        sessions.push(sid.clone());
                    }
                }
            }
        }
        for gid in &group_ids {
            if let Some(archived) = self.archived_groups.get(gid) {
                for sid in &archived.group.member_session_ids {
                    if seen.insert(sid.clone()) {
                        sessions.push(sid.clone());
                    }
                }
            }
        }
        sessions
    }

    /// All session ids currently owned by any archived folder or archived group.
    pub fn archived_container_session_ids(&self) -> BTreeSet<String> {
        let mut ids = BTreeSet::new();
        for archived in self.archived_folders.values() {
            ids.extend(archived.direct_session_ids.iter().cloned());
        }
        for archived in self.archived_groups.values() {
            ids.extend(archived.group.member_session_ids.iter().cloned());
        }
        ids
    }

    /// Root-level archived folder ids (not nested under another archived folder).
    pub fn archived_root_folder_ids(&self) -> Vec<String> {
        self.archived_folders
            .iter()
            .filter(|(_, archived)| archived.archived_parent_folder_id.is_none())
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Root-level archived group ids (not nested under an archived folder).
    pub fn archived_root_group_ids(&self) -> Vec<String> {
        self.archived_groups
            .iter()
            .filter(|(_, archived)| archived.archived_parent_folder_id.is_none())
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Direct child archived folder ids under `parent_folder_id`.
    pub fn archived_child_folder_ids(&self, parent_folder_id: &str) -> Vec<String> {
        self.archived_folders
            .iter()
            .filter(|(_, archived)| {
                archived.archived_parent_folder_id.as_deref() == Some(parent_folder_id)
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Direct child archived group ids under `parent_folder_id`.
    pub fn archived_child_group_ids(&self, parent_folder_id: &str) -> Vec<String> {
        self.archived_groups
            .iter()
            .filter(|(_, archived)| {
                archived.archived_parent_folder_id.as_deref() == Some(parent_folder_id)
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Returns `(descendant_subfolder_count, descendant_group_count, total_session_count)`
    /// for an archived folder.
    pub fn archived_folder_counts(&self, folder_id: &str) -> (usize, usize, usize) {
        let subfolders = self
            .archived_folder_descendant_folder_ids(folder_id)
            .len()
            .saturating_sub(1);
        let groups = self.archived_folder_descendant_group_ids(folder_id).len();
        let sessions = self.archived_folder_descendant_session_ids(folder_id).len();
        (subfolders, groups, sessions)
    }

    fn normalize_archived_containers(&mut self) {
        let mut archived_folders = BTreeMap::new();
        for (id, mut entry) in std::mem::take(&mut self.archived_folders) {
            if archived_folders.len() >= SIDEBAR_FOLDER_LIMIT {
                break;
            }
            let Some(id) = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
                continue;
            };
            if self.folders.contains_key(&id) {
                continue;
            }
            let Some(name) = bounded_text(&entry.folder.name, SIDEBAR_FOLDER_NAME_MAX_CHARS) else {
                continue;
            };
            let Some(project_id) = entry
                .folder
                .project_id
                .and_then(|pid| bounded_text(&pid, SIDEBAR_ITEM_ID_MAX_CHARS))
            else {
                continue;
            };
            let workspace_id = entry
                .folder
                .workspace_id
                .and_then(|wid| bounded_text(&wid, SIDEBAR_ITEM_ID_MAX_CHARS));
            let auto_archive_after_days = entry
                .folder
                .auto_archive_after_days
                .filter(|days| (1..=SIDEBAR_AUTO_ARCHIVE_MAX_DAYS).contains(days));
            let mut seen_sessions = BTreeSet::new();
            let direct_session_ids = std::mem::take(&mut entry.direct_session_ids)
                .into_iter()
                .filter_map(|sid| bounded_text(&sid, SIDEBAR_ITEM_ID_MAX_CHARS))
                .filter(|sid| seen_sessions.insert(sid.clone()))
                .collect();
            let original_parent_folder_id = entry
                .original_parent_folder_id
                .and_then(|pid| bounded_text(&pid, SIDEBAR_ITEM_ID_MAX_CHARS));
            let archived_parent_folder_id = entry
                .archived_parent_folder_id
                .and_then(|pid| bounded_text(&pid, SIDEBAR_ITEM_ID_MAX_CHARS));
            archived_folders.entry(id).or_insert(ArchivedSidebarFolder {
                folder: SidebarFolderUiState {
                    name,
                    project_id: Some(project_id),
                    workspace_id,
                    auto_archive_after_days,
                },
                original_parent_folder_id,
                archived_parent_folder_id,
                direct_session_ids,
                archived_at_ms: entry.archived_at_ms,
            });
        }

        // Repair dangling or cyclic archived parent folder links.
        let valid_archived_folder_ids = archived_folders.keys().cloned().collect::<BTreeSet<_>>();
        let parent_snapshot = archived_folders
            .iter()
            .map(|(id, entry)| (id.clone(), entry.archived_parent_folder_id.clone()))
            .collect::<BTreeMap<_, _>>();
        for (id, entry) in &mut archived_folders {
            let mut valid = true;
            if let Some(parent_id) = entry.archived_parent_folder_id.as_ref() {
                if !valid_archived_folder_ids.contains(parent_id) || parent_id == id {
                    valid = false;
                } else {
                    let mut cursor = Some(parent_id.clone());
                    let mut visited = BTreeSet::from([id.clone()]);
                    let mut depth = 0usize;
                    while let Some(next_id) = cursor {
                        depth += 1;
                        if depth > SIDEBAR_FOLDER_DEPTH_LIMIT || !visited.insert(next_id.clone()) {
                            valid = false;
                            break;
                        }
                        cursor = parent_snapshot.get(&next_id).cloned().flatten();
                    }
                }
            }
            if !valid {
                entry.archived_parent_folder_id = None;
            }
        }
        self.archived_folders = archived_folders;

        let mut archived_groups = BTreeMap::new();
        for (id, mut entry) in std::mem::take(&mut self.archived_groups) {
            if archived_groups.len() >= SIDEBAR_GROUP_LIMIT {
                break;
            }
            let Some(id) = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS) else {
                continue;
            };
            if self.groups.contains_key(&id) {
                continue;
            }
            entry.group.normalize();
            if entry.group.project_id.is_empty()
                || entry.group.workspace_id.is_empty()
                || entry.group.is_empty()
            {
                continue;
            }
            let original_parent_folder_id = entry
                .original_parent_folder_id
                .and_then(|pid| bounded_text(&pid, SIDEBAR_ITEM_ID_MAX_CHARS));
            let archived_parent_folder_id = entry
                .archived_parent_folder_id
                .and_then(|pid| bounded_text(&pid, SIDEBAR_ITEM_ID_MAX_CHARS))
                .filter(|pid| self.archived_folders.contains_key(pid));
            archived_groups.entry(id).or_insert(ArchivedSessionGroup {
                group: entry.group,
                original_parent_folder_id,
                archived_parent_folder_id,
                archived_at_ms: entry.archived_at_ms,
            });
        }
        self.archived_groups = archived_groups;
    }
}

fn normalize_placement(
    placement: SidebarOrganizationPlacement,
    valid_folder_ids: &BTreeSet<String>,
    valid_group_ids: &BTreeSet<String>,
) -> Option<SidebarOrganizationPlacement> {
    let item = match placement.item {
        SidebarOrganizationItem::Folder(id) => {
            let id = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS)?;
            valid_folder_ids
                .contains(&id)
                .then_some(SidebarOrganizationItem::Folder(id))?
        }
        SidebarOrganizationItem::Project(id) => {
            SidebarOrganizationItem::Project(bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS)?)
        }
        SidebarOrganizationItem::Session(id) => {
            SidebarOrganizationItem::Session(bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS)?)
        }
        SidebarOrganizationItem::Group(id) => {
            let id = bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS)?;
            valid_group_ids
                .contains(&id)
                .then_some(SidebarOrganizationItem::Group(id))?
        }
    };
    let parent_folder_id = placement
        .parent_folder_id
        .and_then(|id| bounded_text(&id, SIDEBAR_ITEM_ID_MAX_CHARS))
        .filter(|id| valid_folder_ids.contains(id));
    Some(SidebarOrganizationPlacement {
        item,
        parent_folder_id,
    })
}

fn bounded_text(value: &str, max_chars: usize) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.chars().take(max_chars).collect())
}

fn comparable_folder_name(name: &str) -> String {
    name.trim().to_lowercase()
}

fn next_unique_folder_name(
    preferred_name: &str,
    mut available: impl FnMut(&str) -> bool,
) -> String {
    if available(preferred_name) {
        return preferred_name.to_string();
    }
    for index in 2..=SIDEBAR_FOLDER_LIMIT + 1 {
        let suffix = format!(" {index}");
        let stem_chars = SIDEBAR_FOLDER_NAME_MAX_CHARS.saturating_sub(suffix.chars().count());
        let stem = preferred_name
            .chars()
            .take(stem_chars)
            .collect::<String>()
            .trim_end()
            .to_string();
        let candidate = format!("{stem}{suffix}");
        if available(&candidate) {
            return candidate;
        }
    }
    unreachable!("the folder limit guarantees an available numbered name")
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentId, AgentSessionSafety, AgentSessionState, ProjectId, WorkspaceId, WorkspaceMode,
    };

    fn agent_session(project_id: &ProjectId, last_message_at_ms: i64) -> AgentSession {
        AgentSession {
            id: vibex_core::VibexSessionId::new(),
            title: format!("Session {last_message_at_ms}"),
            project_id: project_id.clone(),
            workspace_id: WorkspaceId::new(),
            workspace_root: "/repo".into(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: last_message_at_ms.saturating_sub(1),
            updated_at_ms: last_message_at_ms,
            last_message_at_ms,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        }
    }

    fn session_projects() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("session-a".to_string(), "project-a".to_string()),
            ("session-b".to_string(), "project-b".to_string()),
        ])
    }

    #[test]
    fn sibling_folder_names_are_unique_within_each_scope_and_parent() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("alpha", "Alpha", None, None));
        assert!(!state.create_folder("duplicate", " alpha ", None, None));
        assert_eq!(
            state.next_available_folder_name("Alpha", None, None),
            Some("Alpha 2".into())
        );

        assert!(state.create_folder("container", "Container", None, None));
        assert!(state.create_folder("nested-alpha", "Alpha", None, Some("container".into()),));
        assert!(state.create_folder("project-alpha", "Alpha", Some("project-a".into()), None,));
        assert!(state.create_folder("beta", "Beta", None, None));
        assert!(!state.folder_name_available("beta", "ALPHA"));
        assert!(!state.rename_folder("beta", "ALPHA"));
        assert_eq!(
            state.folder("beta").map(|folder| folder.name.as_str()),
            Some("Beta")
        );
    }

    /// The folders one project offers, in the order the sidebar draws them.
    ///
    /// The new-session page files a draft by folder, so the list it offers has
    /// to be the project's own folders — including the ones nested under another
    /// folder, which follow their parent rather than arriving in key order.
    #[test]
    fn folders_for_project_lists_only_that_project_in_tree_order() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("alpha", "Alpha", Some("project-a".into()), None));
        assert!(state.create_folder(
            "alpha-child",
            "Alpha child",
            Some("project-a".into()),
            Some("alpha".into()),
        ));
        assert!(state.create_folder(
            "alpha-grandchild",
            "Alpha grandchild",
            Some("project-a".into()),
            Some("alpha-child".into()),
        ));
        assert!(state.create_folder("beta", "Beta", Some("project-a".into()), None));
        assert!(state.create_folder("other", "Other", Some("project-b".into()), None));
        // A root-scoped folder belongs to no project, so no project offers it.
        assert!(state.create_folder("root", "Root", None, None));

        let ids = state
            .folders_for_project("project-a")
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        // The order is the sidebar's own: a new root folder is placed first, and
        // a nested folder follows the parent it was created under.
        assert_eq!(
            ids,
            vec![
                "beta".to_string(),
                "alpha".to_string(),
                "alpha-child".to_string(),
                "alpha-grandchild".to_string(),
            ]
        );
        // Every folder of the project is listed once, at every depth.
        assert_eq!(ids.len(), 4);
        assert!(!ids.contains(&"other".to_string()));
        assert!(!ids.contains(&"root".to_string()));
        assert_eq!(
            state
                .folders_for_project("project-b")
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            vec!["other".to_string()]
        );
        assert!(state.folders_for_project("project-c").is_empty());
    }

    #[test]
    fn workspace_folder_children_must_share_the_workspace_scope() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder_with_workspace(
            "parent",
            "Parent",
            Some("project-a".into()),
            Some("workspace-a".into()),
            None,
        ));
        assert!(!state.create_folder_with_workspace(
            "wrong-child",
            "Child",
            Some("project-a".into()),
            Some("workspace-b".into()),
            Some("parent".into()),
        ));
        assert!(state.create_folder_with_workspace(
            "child",
            "Child",
            Some("project-a".into()),
            Some("workspace-a".into()),
            Some("parent".into()),
        ));
    }

    #[test]
    fn folder_moves_can_cross_workspace_scopes() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder_with_workspace(
            "worktree-a",
            "Worktree A",
            Some("project-a".into()),
            Some("workspace-a".into()),
            None,
        ));
        assert!(state.create_folder_with_workspace(
            "host-a",
            "Host A",
            Some("project-a".into()),
            Some("workspace-a".into()),
            None,
        ));
        assert!(state.create_folder_with_workspace(
            "worktree-b",
            "Worktree B",
            Some("project-a".into()),
            Some("workspace-b".into()),
            None,
        ));
        assert!(state.create_folder_with_workspace(
            "child-b",
            "Child B",
            Some("project-a".into()),
            Some("workspace-b".into()),
            Some("worktree-b".into()),
        ));
        assert!(state.create_folder(
            "project-folder",
            "Project Folder",
            Some("project-a".into()),
            None,
        ));
        let sessions = BTreeMap::new();
        let moving = SidebarOrganizationItem::Folder("worktree-a".into());

        // Compact mode keeps every project folder in one tree, so a folder may
        // be filed under a folder from another Worktree.
        assert!(state.can_move_into(&moving, "worktree-b", &sessions));
        assert!(state.move_into(&moving, "worktree-b", &sessions));
        assert_eq!(state.parent_of(&moving).as_deref(), Some("worktree-b"));

        // A project-level folder can be filed under a Worktree folder too.
        let project_folder = SidebarOrganizationItem::Folder("project-folder".into());
        assert!(state.can_move_relative(
            &project_folder,
            &SidebarOrganizationItem::Folder("child-b".into()),
            &sessions,
        ));
        assert!(state.move_relative(
            &project_folder,
            &SidebarOrganizationItem::Folder("child-b".into()),
            false,
            &sessions,
        ));
        assert_eq!(
            state.parent_of(&project_folder).as_deref(),
            Some("worktree-b")
        );

        // The next reconcile must not detach a cross-scope nesting; detailed
        // mode flattens it for display instead of rewriting the arrangement.
        state.reconcile(&["project-a".into()], &[]);
        assert_eq!(state.parent_of(&moving).as_deref(), Some("worktree-b"));
        assert_eq!(
            state.parent_of(&project_folder).as_deref(),
            Some("worktree-b")
        );

        // Moving back inside one Worktree still works.
        assert!(state.can_move_into(&moving, "host-a", &sessions));
        assert!(state.move_into(&moving, "host-a", &sessions));
        assert_eq!(state.parent_of(&moving).as_deref(), Some("host-a"));
    }

    #[test]
    fn a_folder_move_inside_one_workspace_survives_reconcile() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder_with_workspace(
            "parent",
            "Parent",
            Some("project-a".into()),
            Some("workspace-a".into()),
            None,
        ));
        assert!(state.create_folder_with_workspace(
            "child",
            "Child",
            Some("project-a".into()),
            Some("workspace-a".into()),
            None,
        ));
        let child = SidebarOrganizationItem::Folder("child".into());
        assert!(state.move_into(&child, "parent", &BTreeMap::new()));

        state.reconcile(&["project-a".into()], &[]);

        assert_eq!(state.parent_of(&child).as_deref(), Some("parent"));
    }

    #[test]
    fn new_folders_are_inserted_before_existing_siblings() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("older", "Older", None, None));
        assert!(state.create_folder("newer", "Newer", None, None));
        assert!(state.create_folder("child-older", "Child Older", None, Some("older".into())));
        assert!(state.create_folder("child-newer", "Child Newer", None, Some("older".into())));

        let available = state
            .folders
            .keys()
            .cloned()
            .map(SidebarOrganizationItem::Folder)
            .collect::<Vec<_>>();
        assert_eq!(
            state.ordered_children(None, &available),
            [
                SidebarOrganizationItem::Folder("newer".into()),
                SidebarOrganizationItem::Folder("older".into()),
            ]
        );
        assert_eq!(
            state.ordered_children(Some("older"), &available),
            [
                SidebarOrganizationItem::Folder("child-newer".into()),
                SidebarOrganizationItem::Folder("child-older".into()),
            ]
        );
    }

    #[test]
    fn folder_moves_reject_a_name_collision_at_the_destination() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("left", "Left", None, None));
        assert!(state.create_folder("right", "Right", None, None));
        assert!(state.create_folder("left-child", "Shared", None, Some("left".into())));
        assert!(state.create_folder("right-child", "shared", None, Some("right".into())));
        let moving = SidebarOrganizationItem::Folder("left-child".into());

        assert!(!state.can_move_into(&moving, "right", &BTreeMap::new()));
        assert!(!state.move_into(&moving, "right", &BTreeMap::new()));
        assert_eq!(state.parent_of(&moving).as_deref(), Some("left"));

        assert!(state.rename_folder("right-child", "Other"));
        assert!(state.move_into(&moving, "right", &BTreeMap::new()));
        assert_eq!(state.parent_of(&moving).as_deref(), Some("right"));

        assert!(state.create_folder("root-shared", "Shared", None, None));
        assert!(!state.can_move_to_scope_root(
            &moving,
            &SidebarOrganizationScope::Root,
            &BTreeMap::new(),
        ));
        assert!(!state.move_to_scope_root_end(
            &moving,
            &SidebarOrganizationScope::Root,
            &BTreeMap::new(),
        ));
        assert_eq!(state.parent_of(&moving).as_deref(), Some("right"));
    }

    #[test]
    fn normalization_repairs_names_and_delete_removes_nested_subtree() {
        let mut state = SidebarOrganizationState {
            folders: BTreeMap::from([
                (
                    "first".into(),
                    SidebarFolderUiState {
                        name: "Duplicate".into(),
                        project_id: None,
                        workspace_id: None,
                        auto_archive_after_days: None,
                    },
                ),
                (
                    "second".into(),
                    SidebarFolderUiState {
                        name: "duplicate".into(),
                        project_id: None,
                        workspace_id: None,
                        auto_archive_after_days: None,
                    },
                ),
            ]),
            placements: vec![
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Folder("first".into()),
                    parent_folder_id: None,
                },
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Folder("second".into()),
                    parent_folder_id: None,
                },
            ],
            groups: BTreeMap::new(),
            collapsed_folder_ids: BTreeSet::new(),
            collapsed_group_ids: BTreeSet::new(),
            archived_folders: BTreeMap::new(),
            archived_groups: BTreeMap::new(),
            show_bot_created_worktrees: false,
        };

        state.normalize();
        assert_eq!(state.folder("first").unwrap().name, "Duplicate");
        assert_eq!(state.folder("second").unwrap().name, "duplicate 2");

        assert!(state.create_folder("parent", "Parent", None, None));
        assert!(state.create_folder("nested", "Promoted", None, Some("parent".into())));
        assert!(state.create_folder("root", "Promoted", None, None));
        assert!(state.delete_folder("parent"));
        assert!(!state.folders.contains_key("parent"));
        assert!(!state.folders.contains_key("nested"));
        assert!(state.folders.contains_key("root"));
    }

    #[test]
    fn organization_rejects_cross_project_and_cyclic_moves() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("a", "A", Some("project-a".into()), None));
        assert!(state.create_folder(
            "a-child",
            "Child",
            Some("project-a".into()),
            Some("a".into())
        ));
        assert!(state.create_folder("b", "B", Some("project-b".into()), None));
        state.reconcile(
            &["project-a".into(), "project-b".into()],
            &[
                ("session-a".into(), "project-a".into()),
                ("session-b".into(), "project-b".into()),
            ],
        );
        let sessions = session_projects();

        assert!(state.can_move_into(
            &SidebarOrganizationItem::Session("session-a".into()),
            "a",
            &sessions,
        ));
        assert!(!state.can_move_into(
            &SidebarOrganizationItem::Session("session-a".into()),
            "b",
            &sessions,
        ));
        assert!(!state.can_move_into(
            &SidebarOrganizationItem::Folder("a".into()),
            "a-child",
            &sessions,
        ));
    }

    #[test]
    fn deleting_a_folder_removes_nested_classification_and_unplaces_contents() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("parent", "Parent", None, None));
        assert!(state.create_folder("child", "Child", None, Some("parent".into())));
        state.reconcile(&["project-a".into()], &[]);
        assert!(state.move_into(
            &SidebarOrganizationItem::Project("project-a".into()),
            "parent",
            &BTreeMap::new(),
        ));
        assert!(state.folder_contains_items("parent"));
        assert!(!state.folder_contains_items("child"));

        assert!(state.delete_folder("parent"));
        assert!(!state.folders.contains_key("parent"));
        assert!(!state.folders.contains_key("child"));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Project("project-a".into())),
            None
        );
        assert_eq!(
            state.ordered_children(
                None,
                &[SidebarOrganizationItem::Project("project-a".into())],
            ),
            [SidebarOrganizationItem::Project("project-a".into())]
        );
    }

    #[test]
    fn deleting_a_project_folder_removes_nested_session_classification() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("parent", "Parent", Some("project-a".into()), None,));
        assert!(state.create_folder(
            "child",
            "Child",
            Some("project-a".into()),
            Some("parent".into()),
        ));
        state.reconcile(
            &["project-a".into()],
            &[("session-a".into(), "project-a".into())],
        );
        let sessions = BTreeMap::from([("session-a".to_string(), "project-a".to_string())]);
        assert!(state.move_into(
            &SidebarOrganizationItem::Session("session-a".into()),
            "child",
            &sessions,
        ));

        assert!(state.delete_folder("parent"));
        assert!(!state.folders.contains_key("parent"));
        assert!(!state.folders.contains_key("child"));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Session("session-a".into())),
            None
        );
        assert_eq!(
            state.ordered_children(
                None,
                &[SidebarOrganizationItem::Session("session-a".into())],
            ),
            [SidebarOrganizationItem::Session("session-a".into())]
        );
    }

    #[test]
    fn nested_items_can_move_back_to_their_scope_root() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("root", "Root", None, None));
        assert!(state.create_folder("project", "Project", Some("project-a".into()), None));
        state.reconcile(
            &["project-a".into()],
            &[("session-a".into(), "project-a".into())],
        );
        let sessions = BTreeMap::from([("session-a".to_string(), "project-a".to_string())]);
        assert!(state.move_into(
            &SidebarOrganizationItem::Project("project-a".into()),
            "root",
            &sessions,
        ));
        assert!(state.move_into(
            &SidebarOrganizationItem::Session("session-a".into()),
            "project",
            &sessions,
        ));

        assert!(state.move_to_scope_root_end(
            &SidebarOrganizationItem::Project("project-a".into()),
            &SidebarOrganizationScope::Root,
            &sessions,
        ));
        assert!(state.move_to_scope_root_end(
            &SidebarOrganizationItem::Session("session-a".into()),
            &SidebarOrganizationScope::Project("project-a".into()),
            &sessions,
        ));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Project("project-a".into())),
            None
        );
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Session("session-a".into())),
            None
        );
    }

    #[test]
    fn multiple_items_move_as_one_ordered_block() {
        let mut state = SidebarOrganizationState::default();
        state.reconcile(
            &[
                "project-a".into(),
                "project-b".into(),
                "project-c".into(),
                "project-d".into(),
            ],
            &[],
        );
        let moving = [
            SidebarOrganizationItem::Project("project-b".into()),
            SidebarOrganizationItem::Project("project-d".into()),
        ];
        assert!(state.move_many_relative(
            &moving,
            &SidebarOrganizationItem::Project("project-a".into()),
            false,
            &BTreeMap::new(),
        ));
        assert_eq!(
            state.ordered_children(
                None,
                &[
                    SidebarOrganizationItem::Project("project-a".into()),
                    SidebarOrganizationItem::Project("project-b".into()),
                    SidebarOrganizationItem::Project("project-c".into()),
                    SidebarOrganizationItem::Project("project-d".into()),
                ],
            ),
            [
                SidebarOrganizationItem::Project("project-b".into()),
                SidebarOrganizationItem::Project("project-d".into()),
                SidebarOrganizationItem::Project("project-a".into()),
                SidebarOrganizationItem::Project("project-c".into()),
            ]
        );
    }

    #[test]
    fn place_into_folder_files_a_session_the_tree_has_not_seen_yet() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("sessions", "Sessions", Some("project-a".into()), None,));
        state.reconcile(
            &["project-a".into()],
            &[
                ("session-a".into(), "project-a".into()),
                ("session-b".into(), "project-a".into()),
            ],
        );
        let sessions = BTreeMap::from([
            ("session-a".to_string(), "project-a".to_string()),
            ("session-b".to_string(), "project-a".to_string()),
            ("session-fresh".to_string(), "project-a".to_string()),
        ]);
        let fresh = SidebarOrganizationItem::Session("session-fresh".into());

        // A session created a moment ago has no placement yet, so `move_into`
        // has nothing to re-parent and the new-session flow needs an insert.
        assert!(state.can_move_into(&fresh, "sessions", &sessions));
        assert!(!state.move_into(&fresh, "sessions", &sessions));
        assert!(state.place_into_folder(&fresh, "sessions", &sessions));
        assert_eq!(state.parent_of(&fresh).as_deref(), Some("sessions"));
        assert_eq!(
            state.ordered_children(Some("sessions"), std::slice::from_ref(&fresh)),
            [SidebarOrganizationItem::Session("session-fresh".into())]
        );

        // Filing it again is a no-op, and re-aiming an item the tree already
        // knows about still goes through the ordinary move rules.
        assert!(!state.place_into_folder(&fresh, "sessions", &sessions));
        assert!(state.place_into_folder(
            &SidebarOrganizationItem::Session("session-a".into()),
            "sessions",
            &sessions,
        ));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Session("session-a".into())),
            Some("sessions".to_string())
        );

        // A root folder shares the scope of no session, so it can never own one.
        assert!(state.create_folder("root", "Root", None, None));
        assert!(!state.place_into_folder(&fresh, "root", &sessions));
        assert_eq!(state.parent_of(&fresh).as_deref(), Some("sessions"));

        // The placement survives the reconcile that follows session creation.
        state.reconcile(
            &["project-a".into()],
            &[
                ("session-a".into(), "project-a".into()),
                ("session-b".into(), "project-a".into()),
                ("session-fresh".into(), "project-a".into()),
            ],
        );
        assert_eq!(state.parent_of(&fresh).as_deref(), Some("sessions"));
    }

    #[test]
    fn multiple_sessions_move_into_a_folder_together() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("sessions", "Sessions", Some("project-a".into()), None,));
        state.reconcile(
            &["project-a".into()],
            &[
                ("session-a".into(), "project-a".into()),
                ("session-b".into(), "project-a".into()),
                ("session-c".into(), "project-a".into()),
            ],
        );
        let sessions = BTreeMap::from([
            ("session-a".to_string(), "project-a".to_string()),
            ("session-b".to_string(), "project-a".to_string()),
            ("session-c".to_string(), "project-a".to_string()),
        ]);
        let moving = [
            SidebarOrganizationItem::Session("session-c".into()),
            SidebarOrganizationItem::Session("session-a".into()),
        ];
        assert!(state.move_many_into(&moving, "sessions", &sessions));
        assert_eq!(state.ordered_children(Some("sessions"), &moving), moving);
        assert!(state.folder_contains_items("sessions"));
    }

    #[test]
    fn nested_projects_sessions_and_folders_can_transfer_between_folders() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("root-a", "Root A", None, None));
        assert!(state.create_folder("root-b", "Root B", None, None));
        assert!(state.create_folder("nested", "Nested", None, Some("root-a".into())));
        assert!(state.create_folder("project-a", "Project A", Some("project-a".into()), None,));
        assert!(state.create_folder("project-b", "Project B", Some("project-a".into()), None,));
        state.reconcile(
            &["project-a".into()],
            &[("session-a".into(), "project-a".into())],
        );
        let sessions = BTreeMap::from([("session-a".to_string(), "project-a".to_string())]);
        let project = SidebarOrganizationItem::Project("project-a".into());
        let session = SidebarOrganizationItem::Session("session-a".into());
        let folder = SidebarOrganizationItem::Folder("nested".into());

        assert!(state.move_into(&project, "root-a", &sessions));
        assert!(state.move_into(&project, "root-b", &sessions));
        assert_eq!(state.parent_of(&project).as_deref(), Some("root-b"));

        assert!(state.move_into(&session, "project-a", &sessions));
        assert!(state.move_into(&session, "project-b", &sessions));
        assert_eq!(state.parent_of(&session).as_deref(), Some("project-b"));

        assert!(state.move_into(&folder, "root-b", &sessions));
        assert_eq!(state.parent_of(&folder).as_deref(), Some("root-b"));
        assert!(state.move_to_scope_root_end(&folder, &SidebarOrganizationScope::Root, &sessions,));
        assert_eq!(state.parent_of(&folder), None);
    }

    #[test]
    fn moving_folders_preserves_the_depth_limit_for_the_whole_subtree() {
        let mut state = SidebarOrganizationState::default();
        let mut parent = None;
        for depth in 0..SIDEBAR_FOLDER_DEPTH_LIMIT {
            let folder_id = format!("deep-{depth}");
            assert!(state.create_folder(
                folder_id.clone(),
                folder_id.clone(),
                None,
                parent.clone(),
            ));
            parent = Some(folder_id);
        }
        assert!(state.create_folder("moving", "Moving", None, None));
        assert!(state.create_folder("moving-child", "Moving Child", None, Some("moving".into()),));

        let sessions = BTreeMap::new();
        let moving = SidebarOrganizationItem::Folder("moving".into());
        assert!(!state.can_move_into(&moving, "deep-30", &sessions));
        assert!(!state.can_move_relative(
            &moving,
            &SidebarOrganizationItem::Folder("deep-31".into()),
            &sessions,
        ));

        let moving_child = SidebarOrganizationItem::Folder("moving-child".into());
        assert!(state.move_into(&moving_child, "deep-30", &sessions));
        assert_eq!(state.parent_of(&moving_child).as_deref(), Some("deep-30"));
    }

    #[test]
    fn relative_moves_change_parent_and_keep_the_requested_sibling_order() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("folder-a", "A", None, None));
        assert!(state.create_folder("folder-a-child", "A Child", None, Some("folder-a".into()),));
        assert!(state.create_folder("folder-b", "B", None, None));

        let moving = SidebarOrganizationItem::Folder("folder-a-child".into());
        let target = SidebarOrganizationItem::Folder("folder-b".into());
        assert!(state.move_relative(&moving, &target, false, &BTreeMap::new()));
        assert_eq!(state.parent_of(&moving), None);
        assert_eq!(
            state.ordered_children(
                None,
                &[
                    SidebarOrganizationItem::Folder("folder-a".into()),
                    moving.clone(),
                    target.clone(),
                ],
            ),
            [
                moving,
                target,
                SidebarOrganizationItem::Folder("folder-a".into()),
            ]
        );
    }

    #[test]
    fn ordered_children_projects_each_item_only_below_its_direct_parent() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("root", "Root", None, None));
        assert!(state.create_folder("child", "Child", None, Some("root".into())));
        assert!(state.create_folder("sibling", "Sibling", None, None));
        let available = [
            SidebarOrganizationItem::Folder("root".into()),
            SidebarOrganizationItem::Folder("child".into()),
            SidebarOrganizationItem::Folder("sibling".into()),
            SidebarOrganizationItem::Project("unplaced".into()),
        ];

        assert_eq!(
            state.ordered_children(None, &available),
            [
                SidebarOrganizationItem::Folder("sibling".into()),
                SidebarOrganizationItem::Folder("root".into()),
                SidebarOrganizationItem::Project("unplaced".into()),
            ]
        );
        assert_eq!(
            state.ordered_children(Some("root"), &available),
            [SidebarOrganizationItem::Folder("child".into())]
        );
        assert!(state.ordered_children(Some("child"), &available).is_empty());
    }

    #[test]
    fn reconcile_preserves_manual_session_order_and_inserts_new_sessions_first() {
        let mut state = SidebarOrganizationState::default();
        let sessions = BTreeMap::from([
            ("first".to_string(), "project".to_string()),
            ("second".to_string(), "project".to_string()),
        ]);
        state.reconcile(
            &["project".into()],
            &[
                ("first".into(), "project".into()),
                ("second".into(), "project".into()),
            ],
        );
        assert!(state.move_relative(
            &SidebarOrganizationItem::Session("second".into()),
            &SidebarOrganizationItem::Session("first".into()),
            false,
            &sessions,
        ));

        state.reconcile(
            &["project".into()],
            &[
                ("new".into(), "project".into()),
                ("second".into(), "project".into()),
                ("first".into(), "project".into()),
            ],
        );
        let available = [
            SidebarOrganizationItem::Session("first".into()),
            SidebarOrganizationItem::Session("second".into()),
            SidebarOrganizationItem::Session("new".into()),
        ];

        assert_eq!(
            state.ordered_children(None, &available),
            [
                SidebarOrganizationItem::Session("new".into()),
                SidebarOrganizationItem::Session("second".into()),
                SidebarOrganizationItem::Session("first".into()),
            ]
        );
    }

    #[test]
    fn reconcile_inserts_new_session_without_shifting_sessions_across_folder() {
        let mut state = SidebarOrganizationState::default();
        let sessions = BTreeMap::from([
            ("first".to_string(), "project".to_string()),
            ("second".to_string(), "project".to_string()),
        ]);
        state.reconcile(
            &["project".into()],
            &[
                ("first".into(), "project".into()),
                ("second".into(), "project".into()),
            ],
        );
        assert!(state.create_folder("folder", "Folder", Some("project".into()), None,));
        assert!(state.move_relative(
            &SidebarOrganizationItem::Folder("folder".into()),
            &SidebarOrganizationItem::Session("first".into()),
            true,
            &sessions,
        ));

        state.reconcile(
            &["project".into()],
            &[
                ("new".into(), "project".into()),
                ("first".into(), "project".into()),
                ("second".into(), "project".into()),
            ],
        );

        assert_eq!(
            state.placements,
            [
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Project("project".into()),
                    parent_folder_id: None,
                },
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Session("new".into()),
                    parent_folder_id: None,
                },
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Session("first".into()),
                    parent_folder_id: None,
                },
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Folder("folder".into()),
                    parent_folder_id: None,
                },
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Session("second".into()),
                    parent_folder_id: None,
                },
            ]
        );
    }

    #[test]
    fn normalization_reserves_placements_for_folders_at_the_item_limit() {
        let mut state = SidebarOrganizationState {
            folders: BTreeMap::from([(
                "folder".into(),
                SidebarFolderUiState {
                    name: "Folder".into(),
                    project_id: None,
                    workspace_id: None,
                    auto_archive_after_days: None,
                },
            )]),
            placements: (0..SIDEBAR_ORGANIZATION_ITEM_LIMIT)
                .map(|index| SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Project(format!("project-{index}")),
                    parent_folder_id: None,
                })
                .collect(),
            groups: BTreeMap::new(),
            collapsed_folder_ids: BTreeSet::new(),
            collapsed_group_ids: BTreeSet::new(),
            archived_folders: BTreeMap::new(),
            archived_groups: BTreeMap::new(),
            show_bot_created_worktrees: false,
        };

        state.normalize();

        assert_eq!(state.placements.len(), SIDEBAR_ORGANIZATION_ITEM_LIMIT);
        assert!(state.placements.iter().any(|placement| {
            placement.item == SidebarOrganizationItem::Folder("folder".into())
        }));
    }

    #[test]
    fn normalize_breaks_folder_cycles_and_deduplicates_items() {
        let mut state = SidebarOrganizationState {
            folders: BTreeMap::from([
                (
                    "a".into(),
                    SidebarFolderUiState {
                        name: "A".into(),
                        project_id: None,
                        workspace_id: None,
                        auto_archive_after_days: None,
                    },
                ),
                (
                    "b".into(),
                    SidebarFolderUiState {
                        name: "B".into(),
                        project_id: None,
                        workspace_id: None,
                        auto_archive_after_days: None,
                    },
                ),
            ]),
            placements: vec![
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Folder("a".into()),
                    parent_folder_id: Some("b".into()),
                },
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Folder("b".into()),
                    parent_folder_id: Some("a".into()),
                },
                SidebarOrganizationPlacement {
                    item: SidebarOrganizationItem::Folder("a".into()),
                    parent_folder_id: None,
                },
            ],
            collapsed_folder_ids: BTreeSet::from(["a".into(), "missing".into()]),
            groups: BTreeMap::new(),
            collapsed_group_ids: BTreeSet::new(),
            archived_folders: BTreeMap::new(),
            archived_groups: BTreeMap::new(),
            show_bot_created_worktrees: false,
        };

        state.normalize();

        assert_eq!(
            state
                .placements
                .iter()
                .filter(|placement| placement.item == SidebarOrganizationItem::Folder("a".into()))
                .count(),
            1
        );
        assert!(!state.folder_is_descendant_of("a", "a"));
        assert_eq!(state.collapsed_folder_ids, BTreeSet::from(["a".into()]));
    }

    #[test]
    fn scheduled_archive_settings_are_project_scoped_bounded_and_unique() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("root", "Root", None, None));
        assert!(state.create_folder("first", "First", Some("project-a".into()), None));
        assert!(state.create_folder("second", "Second", Some("project-a".into()), None));

        assert!(!state.set_folder_auto_archive_after_days("root", Some(3)));
        assert!(!state.set_folder_auto_archive_after_days("first", Some(0)));
        assert!(
            !state.set_folder_auto_archive_after_days(
                "first",
                Some(SIDEBAR_AUTO_ARCHIVE_MAX_DAYS + 1),
            )
        );
        assert!(state.set_folder_auto_archive_after_days("first", Some(3)));
        assert!(state.set_folder_auto_archive_after_days("second", Some(7)));
        assert_eq!(state.folder("first").unwrap().auto_archive_after_days, None);
        assert_eq!(
            state.folder("second").unwrap().auto_archive_after_days,
            Some(7),
        );
        assert!(state.set_folder_auto_archive_after_days("second", None));
    }

    #[test]
    fn scheduled_archives_move_only_unfiled_unpinned_inactive_sessions_in_time_order() {
        let project = ProjectId::new();
        let other_project = ProjectId::new();
        let now_ms = 20 * MILLIS_PER_DAY;
        let recent = agent_session(&project, now_ms - 2 * MILLIS_PER_DAY);
        let older = agent_session(&project, now_ms - 6 * MILLIS_PER_DAY);
        let old = agent_session(&project, now_ms - 4 * MILLIS_PER_DAY);
        let pinned = agent_session(&project, now_ms - 8 * MILLIS_PER_DAY);
        let organized = agent_session(&project, now_ms - 9 * MILLIS_PER_DAY);
        let other = agent_session(&other_project, now_ms - 10 * MILLIS_PER_DAY);
        let sessions = vec![
            recent.clone(),
            older.clone(),
            old.clone(),
            pinned.clone(),
            organized.clone(),
            other.clone(),
        ];

        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder(
            "archive",
            "Archive",
            Some(project.as_str().to_string()),
            None,
        ));
        assert!(state.create_folder("manual", "Manual", Some(project.as_str().to_string()), None,));
        state.reconcile(
            &[
                project.as_str().to_string(),
                other_project.as_str().to_string(),
            ],
            &sessions
                .iter()
                .map(|session| {
                    (
                        session.id.as_str().to_string(),
                        session.project_id.as_str().to_string(),
                    )
                })
                .collect::<Vec<_>>(),
        );
        let session_projects = sessions
            .iter()
            .map(|session| {
                (
                    session.id.as_str().to_string(),
                    session.project_id.as_str().to_string(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert!(state.move_into(
            &SidebarOrganizationItem::Session(organized.id.as_str().to_string()),
            "manual",
            &session_projects,
        ));
        assert!(state.set_folder_auto_archive_after_days("archive", Some(3)));

        assert!(state.apply_scheduled_archives(
            &sessions,
            &BTreeSet::from([pinned.id.as_str().to_string()]),
            now_ms,
        ));
        for session in [&old, &older] {
            assert_eq!(
                state
                    .parent_of(&SidebarOrganizationItem::Session(
                        session.id.as_str().to_string(),
                    ))
                    .as_deref(),
                Some("archive"),
            );
        }
        for session in [&recent, &pinned, &other] {
            assert_eq!(
                state.parent_of(&SidebarOrganizationItem::Session(
                    session.id.as_str().to_string(),
                )),
                None,
            );
        }
        assert_eq!(
            state
                .parent_of(&SidebarOrganizationItem::Session(
                    organized.id.as_str().to_string(),
                ))
                .as_deref(),
            Some("manual"),
        );
        let archived = [
            SidebarOrganizationItem::Session(older.id.as_str().to_string()),
            SidebarOrganizationItem::Session(old.id.as_str().to_string()),
        ];
        assert_eq!(
            state.ordered_children(Some("archive"), &archived),
            [
                SidebarOrganizationItem::Session(old.id.as_str().to_string()),
                SidebarOrganizationItem::Session(older.id.as_str().to_string()),
            ],
        );
    }

    fn group_workspaces() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("session-a".to_string(), "workspace-a".to_string()),
            ("session-b".to_string(), "workspace-a".to_string()),
            ("session-c".to_string(), "workspace-b".to_string()),
        ])
    }

    fn group_members(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_string()).collect()
    }

    #[test]
    fn a_group_is_created_with_a_placement_and_its_members() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        let group = state.group("group-1").expect("group should exist");
        assert_eq!(
            group.member_session_ids,
            group_members(&["session-a", "session-b"])
        );
        assert_eq!(group.workspace_id, "workspace-a");
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Group("group-1".into())),
            None
        );
        assert_eq!(state.group_of_session("session-a"), Some("group-1"));
        assert_eq!(state.group_of_session("session-c"), None);
    }

    #[test]
    fn a_group_refuses_members_from_another_worktree() {
        let mut state = SidebarOrganizationState::default();
        assert!(!state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-c"]),
            &group_workspaces(),
            None,
        ));
        assert!(state.group("group-1").is_none());
    }

    #[test]
    fn adding_a_session_that_already_belongs_to_a_group_moves_it() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a"]),
            &group_workspaces(),
            None,
        ));
        assert!(state.create_group(
            "group-2",
            "会话组 2",
            "project-a",
            "workspace-a",
            &group_members(&["session-b"]),
            &group_workspaces(),
            None,
        ));
        assert!(state.add_sessions_to_group(
            "group-2",
            &group_members(&["session-a"]),
            &group_workspaces()
        ));
        // A session belongs to exactly one group, so the move vacates group-1.
        assert_eq!(state.group_of_session("session-a"), Some("group-2"));
        assert!(state.group("group-1").is_none());
        assert_eq!(
            state
                .group("group-2")
                .expect("group-2 should remain")
                .member_session_ids,
            group_members(&["session-b", "session-a"])
        );
    }

    #[test]
    fn group_transfers_only_admitted_members_and_preserves_sources_at_capacity() {
        for available in [0, 1] {
            let destination_members = (0..crate::SESSION_GROUP_MEMBER_LIMIT - available)
                .map(|index| format!("session-destination-{index}"))
                .collect::<Vec<_>>();
            let incoming = group_members(&["session-first", "session-second"]);
            let workspaces = destination_members
                .iter()
                .chain(&incoming)
                .map(|id| (id.clone(), "workspace-a".to_string()))
                .collect::<BTreeMap<_, _>>();
            let mut state = SidebarOrganizationState::default();
            assert!(state.create_group(
                "destination",
                "Destination",
                "project-a",
                "workspace-a",
                &destination_members,
                &workspaces,
                None,
            ));
            for (group_id, member) in [
                ("source-first", &incoming[0]),
                ("source-second", &incoming[1]),
            ] {
                assert!(state.create_group(
                    group_id,
                    group_id,
                    "project-a",
                    "workspace-a",
                    std::slice::from_ref(member),
                    &workspaces,
                    None,
                ));
            }
            let before = state.clone();
            let requested = vec![
                destination_members[0].clone(),
                incoming[0].clone(),
                incoming[1].clone(),
            ];
            assert_eq!(
                state.add_sessions_to_group("destination", &requested, &workspaces),
                available > 0,
            );
            if available == 0 {
                assert_eq!(state, before);
            } else {
                let mut expected = destination_members;
                expected.push(incoming[0].clone());
                assert_eq!(
                    state.group("destination").unwrap().member_session_ids,
                    expected
                );
                assert!(state.group("source-first").is_none());
                assert_eq!(state.group_of_session(&incoming[0]), Some("destination"));
                assert_eq!(state.group("source-second"), before.group("source-second"));
                assert_eq!(state.group_of_session(&incoming[1]), Some("source-second"));
            }
            let after = state.clone();
            assert!(!state.add_sessions_to_group("destination", &requested, &workspaces));
            assert_eq!(state, after, "retrying a full destination must be a no-op");
        }
    }

    #[test]
    fn removing_the_last_member_dissolves_the_group_and_keeps_the_sessions() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        assert!(state.remove_sessions_from_group("group-1", &group_members(&["session-a"])));
        assert!(state.group("group-1").is_some());
        assert!(state.remove_sessions_from_group("group-1", &group_members(&["session-b"])));
        // The group goes; the sessions stay authoritative and simply ungrouped.
        assert!(state.group("group-1").is_none());
        assert_eq!(state.group_of_session("session-a"), None);
        assert!(!state
            .placements
            .iter()
            .any(|placement| placement.item == SidebarOrganizationItem::Group("group-1".into())));
    }

    #[test]
    fn deleting_a_group_keeps_its_sessions_placements() {
        let mut state = SidebarOrganizationState::default();
        state.placements.push(SidebarOrganizationPlacement {
            item: SidebarOrganizationItem::Session("session-a".into()),
            parent_folder_id: None,
        });
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a"]),
            &group_workspaces(),
            None,
        ));
        assert!(state.delete_group("group-1"));
        assert!(state.group("group-1").is_none());
        assert!(state.placements.iter().any(
            |placement| placement.item == SidebarOrganizationItem::Session("session-a".into())
        ));
    }

    #[test]
    fn reconcile_dissolves_a_group_whose_sessions_are_gone() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        // Both members disappeared — a deleted Worktree deletes its sessions.
        state.reconcile(&["project-a".to_string()], &[]);
        assert!(state.group("group-1").is_none());
    }

    #[test]
    fn reconcile_prunes_missing_members_without_dropping_the_group() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        state.reconcile(
            &["project-a".to_string()],
            &[("session-b".to_string(), "project-a".to_string())],
        );
        let group = state.group("group-1").expect("group should survive");
        assert_eq!(group.member_session_ids, group_members(&["session-b"]));
    }

    #[test]
    fn reconcile_retains_owned_group_members_without_creating_root_rows() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "Team",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        state.reconcile_with_group_members(
            &["project-a".into()],
            &[("session-a".into(), "project-a".into())],
            &BTreeSet::from(["session-b".into()]),
        );
        assert_eq!(
            state.group("group-1").unwrap().member_session_ids,
            group_members(&["session-a", "session-b"])
        );
        assert!(!state.placements.iter().any(|placement| {
            placement.item == SidebarOrganizationItem::Session("session-b".into())
        }));
    }

    #[test]
    fn cleanup_references_drops_groups_and_members_that_are_gone() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        state.cleanup_references(
            &BTreeSet::from(["project-a".to_string()]),
            &BTreeSet::from(["session-a".to_string()]),
        );
        let group = state.group("group-1").expect("group should survive");
        assert_eq!(group.member_session_ids, group_members(&["session-a"]));
        state.cleanup_references(&BTreeSet::new(), &BTreeSet::new());
        assert!(state.group("group-1").is_none());
    }

    /// The folder a group inherits from the rows it was built out of.
    ///
    /// Creating a group from sessions the reader filed together has to leave the
    /// group where those sessions were. A group is placed by its own record, so
    /// without this it fell back to the project root and the reader watched the
    /// rows leave the folder they had just been filed in.
    #[test]
    fn a_group_inherits_the_folder_its_members_were_filed_in() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("folder-1", "Archive", Some("project-a".to_string()), None));
        // Both sessions belong to project-a, so both can be filed under the
        // folder that project owns.
        let projects = BTreeMap::from([
            ("session-a".to_string(), "project-a".to_string()),
            ("session-b".to_string(), "project-a".to_string()),
        ]);
        for session_id in ["session-a", "session-b"] {
            assert!(state.place_into_folder(
                &SidebarOrganizationItem::Session(session_id.to_string()),
                "folder-1",
                &projects,
            ));
        }

        let members = group_members(&["session-a", "session-b"]);
        let items = members
            .iter()
            .cloned()
            .map(SidebarOrganizationItem::Session)
            .collect::<Vec<_>>();
        assert_eq!(
            state.common_parent_folder(&items),
            Some("folder-1".to_string())
        );
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &members,
            &group_workspaces(),
            state.common_parent_folder(&items),
        ));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Group("group-1".into())),
            Some("folder-1".to_string()),
            "the group stays in the folder its members were filed in"
        );
    }

    /// Members filed apart have no folder in common, so the group goes to the
    /// project root rather than picking one member's folder.
    #[test]
    fn a_group_of_members_filed_apart_stays_at_the_project_root() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("folder-1", "Archive", Some("project-a".to_string()), None));
        assert!(state.create_folder("folder-2", "Later", Some("project-a".to_string()), None));
        let projects = BTreeMap::from([
            ("session-a".to_string(), "project-a".to_string()),
            ("session-b".to_string(), "project-a".to_string()),
            ("session-c".to_string(), "project-a".to_string()),
        ]);
        assert!(state.place_into_folder(
            &SidebarOrganizationItem::Session("session-a".to_string()),
            "folder-1",
            &projects,
        ));
        assert!(state.place_into_folder(
            &SidebarOrganizationItem::Session("session-b".to_string()),
            "folder-2",
            &projects,
        ));

        let items = ["session-a", "session-b"]
            .iter()
            .map(|id| SidebarOrganizationItem::Session((*id).to_string()))
            .collect::<Vec<_>>();
        assert_eq!(state.common_parent_folder(&items), None);

        // An unplaced member is the same answer: the group cannot inherit a
        // folder one of its rows does not live in.
        let mixed = [
            SidebarOrganizationItem::Session("session-a".to_string()),
            SidebarOrganizationItem::Session("session-c".to_string()),
        ];
        assert_eq!(state.common_parent_folder(&mixed), None);
    }

    /// The folder a group inherits is always one that can hold it.
    ///
    /// `common_parent_folder` reports whatever parent the members share, and a
    /// root-scoped folder is a legitimate parent for a session. It can never be
    /// the answer here, because a project session cannot be filed under a
    /// root-scoped folder in the first place — the placement is refused. That is
    /// what lets `create_group` take the inherited folder on trust: the only
    /// folders it can name are the ones that already hold these sessions.
    #[test]
    fn an_inherited_folder_is_always_one_that_can_hold_the_group() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("root-folder", "Loose", None, None));
        let projects = BTreeMap::from([
            ("session-a".to_string(), "project-a".to_string()),
            ("session-b".to_string(), "project-a".to_string()),
        ]);
        // A project session cannot be filed into a root-scoped folder, so no
        // shared parent of project sessions can ever be root-scoped.
        assert!(!state.place_into_folder(
            &SidebarOrganizationItem::Session("session-a".to_string()),
            "root-folder",
            &projects,
        ));

        // With a project folder as the shared parent, creation succeeds.
        assert!(state.create_folder("folder-1", "Archive", Some("project-a".to_string()), None));
        for session_id in ["session-a", "session-b"] {
            assert!(state.place_into_folder(
                &SidebarOrganizationItem::Session(session_id.to_string()),
                "folder-1",
                &projects,
            ));
        }
        let items = ["session-a", "session-b"]
            .iter()
            .map(|id| SidebarOrganizationItem::Session((*id).to_string()))
            .collect::<Vec<_>>();
        let inherited = state.common_parent_folder(&items);
        assert_eq!(inherited, Some("folder-1".to_string()));
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            inherited,
        ));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Group("group-1".into())),
            Some("folder-1".to_string())
        );
    }

    #[test]
    fn a_group_can_sit_inside_a_folder_and_survives_deleting_the_folder() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("folder-1", "Archive", Some("project-a".to_string()), None,));
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a"]),
            &group_workspaces(),
            Some("folder-1".to_string()),
        ));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Group("group-1".into())),
            Some("folder-1".to_string())
        );
        assert!(state.delete_folder("folder-1"));
        // The folder's classification goes, but the group is not a folder child
        // record: it becomes unplaced and is restored by the next projection.
        assert!(state.group("group-1").is_some());
    }

    /// A group is a leaf the user can file, exactly like a session: the folder
    /// row is the target, and the group's own Worktree travels with it.
    #[test]
    fn dragging_a_group_into_a_folder_files_it_there() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("folder-1", "Archive", Some("project-a".to_string()), None));
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a"]),
            &group_workspaces(),
            None,
        ));
        let moving = [SidebarOrganizationItem::Group("group-1".to_string())];
        // A root folder is another column's target, so the drop is refused
        // before anything moves.
        assert!(state.create_folder("root-folder", "Root", None, None));
        assert!(!state.can_move_many_into(&moving, "root-folder", &session_projects()));
        assert!(!state.move_many_into(&moving, "root-folder", &session_projects()));

        assert!(state.can_move_many_into(&moving, "folder-1", &session_projects()));
        assert!(state.move_many_into(&moving, "folder-1", &session_projects()));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Group("group-1".into())),
            Some("folder-1".to_string())
        );
        assert_eq!(
            state.group("group-1").map(|group| group.name.as_str()),
            Some("会话组 1")
        );

        // Dropping it on the project row takes it back out to the project root.
        assert!(state.move_many_to_scope_root_end(
            &moving,
            &SidebarOrganizationScope::Project("project-a".to_string()),
            &session_projects(),
        ));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Group("group-1".into())),
            None
        );
    }

    /// Dragging a member row inside its group reorders the group, not the
    /// project: the placement tree is where a session sits when it leaves.
    #[test]
    fn reordering_group_members_changes_only_the_group_order() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        let placements = state.placements.clone();

        assert!(state.reorder_group_members(
            "group-1",
            &group_members(&["session-a"]),
            "session-b",
            true,
        ));
        assert_eq!(
            state
                .group("group-1")
                .map(|group| group.member_session_ids.clone()),
            Some(group_members(&["session-b", "session-a"]))
        );
        assert_eq!(state.placements, placements);
        // The same order is a no-op, and so is moving a session the group does
        // not hold: membership is not a side effect of ordering.
        assert!(!state.reorder_group_members(
            "group-1",
            &group_members(&["session-a"]),
            "session-b",
            true,
        ));
        assert!(!state.reorder_group_members(
            "group-1",
            &group_members(&["session-c"]),
            "session-a",
            true,
        ));
        assert!(!state.reorder_group_members(
            "missing",
            &group_members(&["session-a"]),
            "session-b",
            true
        ));
        assert_eq!(state.group_of_session("session-c"), None);
    }

    #[test]
    fn group_names_are_unique_within_one_worktree() {
        let mut state = SidebarOrganizationState::default();
        assert_eq!(
            state.next_available_group_name("project-a", "workspace-a", "会话组"),
            "会话组 1"
        );
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a"]),
            &group_workspaces(),
            None,
        ));
        assert_eq!(
            state.next_available_group_name("project-a", "workspace-a", "会话组"),
            "会话组 2"
        );
        // Another Worktree has its own ordinals.
        assert_eq!(
            state.next_available_group_name("project-a", "workspace-b", "会话组"),
            "会话组 1"
        );
        assert!(!state.rename_group("group-1", "  "));
        assert!(state.rename_group("group-1", "重构"));
        assert_eq!(
            state.group("group-1").map(|group| group.name.as_str()),
            Some("重构")
        );
    }

    #[test]
    fn pinning_and_collapsing_a_group_are_independent_of_sessions() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a"]),
            &group_workspaces(),
            None,
        ));
        assert!(!state.group_is_pinned("group-1"));
        assert!(state.set_group_pinned("group-1", true));
        assert!(state.group_is_pinned("group-1"));
        assert_eq!(state.toggle_group_collapsed("group-1"), Some(true));
        assert!(state.group_is_collapsed("group-1"));
        assert_eq!(state.toggle_group_collapsed("group-1"), Some(false));
        assert_eq!(state.toggle_group_collapsed("missing"), None);
    }

    #[test]
    fn a_group_carries_a_group_level_auto_continue() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a"]),
            &group_workspaces(),
            None,
        ));
        assert_eq!(
            state.group("group-1").and_then(|group| group.auto_continue),
            None
        );
        assert!(state.set_group_auto_continue("group-1", Some(true)));
        assert_eq!(
            state.group("group-1").and_then(|group| group.auto_continue),
            Some(true)
        );
        assert!(!state.set_group_auto_continue("group-1", Some(true)));
    }

    #[test]
    fn grouped_sessions_are_listed_once_under_their_group() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        let grouped = state.grouped_session_ids();
        assert!(grouped.contains("session-a"));
        assert!(grouped.contains("session-b"));
        assert!(!grouped.contains("session-c"));
    }

    #[test]
    fn deleting_a_group_makes_its_sessions_siblings_again() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        let project_id = "project-a".to_string();
        let workspace_id = "workspace-a".to_string();
        let group_ids = state
            .groups_for_workspace(&project_id, &workspace_id)
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        let items = crate::sidebar_project_items_for_workspace(
            &state,
            &project_id,
            Some(&workspace_id),
            false,
            false,
            &group_members(&["session-a", "session-b"]),
            &group_ids,
            &BTreeSet::new(),
            None,
        );
        // While the group is listed, its members are not also siblings.
        assert!(items.contains(&SidebarOrganizationItem::Group("group-1".into())));
        assert!(!items.contains(&SidebarOrganizationItem::Session("session-a".into())));

        assert!(state.delete_group("group-1"));
        let items = crate::sidebar_project_items_for_workspace(
            &state,
            &project_id,
            Some(&workspace_id),
            false,
            false,
            &group_members(&["session-a", "session-b"]),
            &[],
            &BTreeSet::new(),
            None,
        );
        assert!(items.contains(&SidebarOrganizationItem::Session("session-a".into())));
    }

    #[test]
    fn a_group_round_trips_through_serde() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_group(
            "group-1",
            "会话组 1",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            None,
        ));
        assert!(state.set_group_pinned("group-1", true));
        let encoded = serde_json::to_string(&state).expect("state should serialize");
        let decoded: SidebarOrganizationState =
            serde_json::from_str(&encoded).expect("state should deserialize");
        assert_eq!(decoded.groups, state.groups);
        assert_eq!(decoded.placements, state.placements);
    }

    #[test]
    fn archiving_project_folder_archives_nested_folders_groups_and_sessions_and_restores_cleanly() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("root-only", "Root Only", None, None));
        assert!(state.create_folder("outer", "Outer", Some("project-a".into()), None));
        assert!(state.create_folder(
            "inner",
            "Inner",
            Some("project-a".into()),
            Some("outer".into()),
        ));
        state.placements.push(SidebarOrganizationPlacement {
            item: SidebarOrganizationItem::Session("s-direct".into()),
            parent_folder_id: Some("outer".into()),
        });
        state.placements.push(SidebarOrganizationPlacement {
            item: SidebarOrganizationItem::Session("s-inner".into()),
            parent_folder_id: Some("inner".into()),
        });
        assert!(state.create_group(
            "group-1",
            "Team",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            Some("inner".into()),
        ));

        // Root folders (containing projects) are not archived.
        assert!(state.archive_folder("root-only", 1000).is_none());
        assert!(state.folders.contains_key("root-only"));

        let archived = state
            .archive_folder("outer", 2000)
            .expect("project folder should archive");
        assert_eq!(archived.archived_folder_ids, vec!["outer", "inner"]);
        assert_eq!(archived.archived_group_ids, vec!["group-1"]);
        assert_eq!(
            archived.session_ids,
            vec!["s-direct", "s-inner", "session-a", "session-b"]
        );
        assert!(!state.folders.contains_key("outer"));
        assert!(!state.folders.contains_key("inner"));
        assert!(!state.groups.contains_key("group-1"));
        assert_eq!(state.archived_root_folder_ids(), vec!["outer"]);
        assert_eq!(state.archived_child_folder_ids("outer"), vec!["inner"]);
        assert_eq!(state.archived_child_group_ids("inner"), vec!["group-1"]);
        assert_eq!(state.archived_folder_counts("outer"), (1, 1, 4));

        // Reconciling with empty active sessions must preserve archived containers.
        state.reconcile(&["project-a".into()], &[]);
        assert!(state.archived_folders.contains_key("outer"));
        assert!(state.archived_folders.contains_key("inner"));
        assert!(state.archived_groups.contains_key("group-1"));

        // Round-trip through serde.
        let encoded = serde_json::to_string(&state).unwrap();
        let mut decoded: SidebarOrganizationState = serde_json::from_str(&encoded).unwrap();
        decoded.normalize();
        assert_eq!(decoded.archived_folders, state.archived_folders);
        assert_eq!(decoded.archived_groups, state.archived_groups);

        // Restoring puts folders, groups, and session placements back.
        let restored = decoded
            .restore_archived_folder("outer")
            .expect("archived folder should restore");
        assert_eq!(restored.restored_folder_ids, vec!["outer", "inner"]);
        assert_eq!(restored.restored_group_ids, vec!["group-1"]);
        assert_eq!(
            restored.session_ids,
            vec!["s-direct", "s-inner", "session-a", "session-b"]
        );
        assert!(decoded.archived_folders.is_empty());
        assert!(decoded.archived_groups.is_empty());
        assert_eq!(
            decoded.parent_of(&SidebarOrganizationItem::Folder("inner".into())),
            Some("outer".into())
        );
        assert_eq!(
            decoded.parent_of(&SidebarOrganizationItem::Group("group-1".into())),
            Some("inner".into())
        );
        assert_eq!(
            decoded.parent_of(&SidebarOrganizationItem::Session("s-direct".into())),
            Some("outer".into())
        );
        assert_eq!(
            decoded.parent_of(&SidebarOrganizationItem::Session("s-inner".into())),
            Some("inner".into())
        );
    }

    #[test]
    fn archiving_session_group_and_detaching_single_member_handles_cleanup_and_restore() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("holder", "Holder", Some("project-a".into()), None));
        assert!(state.create_group(
            "group-1",
            "Review",
            "project-a",
            "workspace-a",
            &group_members(&["session-a", "session-b"]),
            &group_workspaces(),
            Some("holder".into()),
        ));

        let archived = state
            .archive_group("group-1", 3000)
            .expect("group should archive");
        assert_eq!(archived.session_ids, vec!["session-a", "session-b"]);
        assert!(state.groups.is_empty());
        assert_eq!(state.archived_root_group_ids(), vec!["group-1"]);

        // Detaching one member keeps the group with the remaining member.
        assert!(state.detach_archived_session("session-a"));
        assert_eq!(
            state.archived_groups["group-1"].group.member_session_ids,
            vec!["session-b"]
        );

        // Restoring puts the group back into its active original parent folder.
        let restored = state
            .restore_archived_group("group-1")
            .expect("group should restore");
        assert_eq!(restored.session_ids, vec!["session-b"]);
        assert!(state.archived_groups.is_empty());
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Group("group-1".into())),
            Some("holder".into())
        );

        // Archiving again and detaching the last member drops the empty archived group.
        assert!(state.archive_group("group-1", 4000).is_some());
        assert!(state.detach_archived_session("session-b"));
        assert!(state.archived_groups.is_empty());
    }

    #[test]
    fn reconcile_places_new_sessions_below_pinned_and_above_folders_and_groups() {
        let mut state = SidebarOrganizationState::default();
        let initial_sessions = [
            ("pinned".to_string(), "project-a".to_string()),
            ("old".to_string(), "project-a".to_string()),
            ("member".to_string(), "project-a".to_string()),
            ("pinned-member".to_string(), "project-a".to_string()),
        ];
        let pinned = BTreeSet::from(["pinned".to_string()]);
        state.reconcile_with_group_members_and_pins(
            &["project-a".into()],
            &initial_sessions,
            &BTreeSet::new(),
            &pinned,
        );
        assert!(state.create_folder("folder-1", "Folder", Some("project-a".into()), None));
        let workspaces = BTreeMap::from([
            ("member".to_string(), "workspace-a".to_string()),
            ("pinned-member".to_string(), "workspace-a".to_string()),
        ]);
        assert!(state.create_group(
            "group-1",
            "Group",
            "project-a",
            "workspace-a",
            &["member".to_string()],
            &workspaces,
            None,
        ));
        assert!(state.create_group(
            "group-pinned",
            "Pinned Group",
            "project-a",
            "workspace-a",
            &["pinned-member".to_string()],
            &workspaces,
            None,
        ));
        assert!(state.set_group_pinned("group-pinned", true));

        let with_new = [
            ("pinned".to_string(), "project-a".to_string()),
            ("new-2".to_string(), "project-a".to_string()),
            ("new-1".to_string(), "project-a".to_string()),
            ("old".to_string(), "project-a".to_string()),
            ("member".to_string(), "project-a".to_string()),
            ("pinned-member".to_string(), "project-a".to_string()),
        ];
        state.reconcile_with_group_members_and_pins(
            &["project-a".into()],
            &with_new,
            &BTreeSet::new(),
            &pinned,
        );

        let session_ids = with_new
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for sort in [
            crate::SidebarSessionSort::Created,
            crate::SidebarSessionSort::Manual,
        ] {
            let items = crate::sidebar_project_items_with_sort(
                &state,
                "project-a",
                &session_ids,
                &pinned,
                None,
                sort,
            );
            assert_eq!(
                items,
                vec![
                    SidebarOrganizationItem::Group("group-pinned".into()),
                    SidebarOrganizationItem::Session("pinned".into()),
                    SidebarOrganizationItem::Session("new-2".into()),
                    SidebarOrganizationItem::Session("new-1".into()),
                    SidebarOrganizationItem::Group("group-1".into()),
                    SidebarOrganizationItem::Folder("folder-1".into()),
                    SidebarOrganizationItem::Session("old".into()),
                ],
                "sort={sort:?} should keep new sessions below pinned items and above folders/groups"
            );
        }
    }

    #[test]
    fn reconcile_places_new_session_above_folder_when_no_root_sessions_exist() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("folder-1", "Folder", Some("project-a".into()), None));
        let projects = BTreeMap::from([("filed".to_string(), "project-a".to_string())]);
        assert!(state.place_into_folder(
            &SidebarOrganizationItem::Session("filed".into()),
            "folder-1",
            &projects,
        ));

        state.reconcile(
            &["project-a".into()],
            &[
                ("new".into(), "project-a".into()),
                ("filed".into(), "project-a".into()),
            ],
        );
        let items = crate::sidebar_project_items(
            &state,
            "project-a",
            &["new".into(), "filed".into()],
            &BTreeSet::new(),
            None,
        );
        assert_eq!(
            items,
            vec![
                SidebarOrganizationItem::Session("new".into()),
                SidebarOrganizationItem::Folder("folder-1".into()),
            ]
        );
    }

    #[test]
    fn place_into_folder_inserts_new_session_below_pinned_and_above_subfolders_and_groups() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("parent", "Parent", Some("project-a".into()), None));
        assert!(state.create_folder(
            "child",
            "Child",
            Some("project-a".into()),
            Some("parent".into()),
        ));
        let workspaces = BTreeMap::from([("grouped".to_string(), "workspace-a".to_string())]);
        assert!(state.create_group(
            "group-1",
            "Group",
            "project-a",
            "workspace-a",
            &["grouped".to_string()],
            &workspaces,
            Some("parent".into()),
        ));
        let projects = BTreeMap::from([
            ("pinned".to_string(), "project-a".to_string()),
            ("old".to_string(), "project-a".to_string()),
            ("new".to_string(), "project-a".to_string()),
            ("grouped".to_string(), "project-a".to_string()),
        ]);
        // Existing sessions already sitting inside `parent`.
        state.placements.push(SidebarOrganizationPlacement {
            item: SidebarOrganizationItem::Session("pinned".into()),
            parent_folder_id: Some("parent".into()),
        });
        state.placements.push(SidebarOrganizationPlacement {
            item: SidebarOrganizationItem::Session("old".into()),
            parent_folder_id: Some("parent".into()),
        });

        assert!(state.place_into_folder(
            &SidebarOrganizationItem::Session("new".into()),
            "parent",
            &projects,
        ));
        let pinned = BTreeSet::from(["pinned".to_string()]);
        let session_ids = vec![
            "pinned".to_string(),
            "new".to_string(),
            "old".to_string(),
            "grouped".to_string(),
        ];
        for sort in [
            crate::SidebarSessionSort::Created,
            crate::SidebarSessionSort::Manual,
        ] {
            let items = crate::sidebar_project_items_with_sort(
                &state,
                "project-a",
                &session_ids,
                &pinned,
                Some("parent"),
                sort,
            );
            assert_eq!(
                items,
                vec![
                    SidebarOrganizationItem::Session("pinned".into()),
                    SidebarOrganizationItem::Session("new".into()),
                    SidebarOrganizationItem::Group("group-1".into()),
                    SidebarOrganizationItem::Folder("child".into()),
                    SidebarOrganizationItem::Session("old".into()),
                ],
                "sort={sort:?} should keep a new session filed in a folder below pinned and above subfolders/groups"
            );
        }
    }

    #[test]
    fn remap_folder_and_group_ids_rekey_placements_collapse_and_allow_immediate_rename() {
        let mut state = SidebarOrganizationState::default();
        assert!(state.create_folder("local-folder", "New Folder", Some("proj-1".into()), None));
        state.collapsed_folder_ids.insert("local-folder".into());
        state.placements.push(SidebarOrganizationPlacement {
            item: SidebarOrganizationItem::Session("sess-1".into()),
            parent_folder_id: Some("local-folder".into()),
        });
        assert!(state.create_group(
            "local-group",
            "Draft Group",
            "proj-1",
            "ws-1",
            &["sess-2".to_string()],
            &BTreeMap::from([("sess-2".into(), "ws-1".into())]),
            Some("local-folder".into()),
        ));
        state.collapsed_group_ids.insert("local-group".into());

        assert!(state.remap_folder_id("local-folder", "server-folder"));
        assert!(!state.folders.contains_key("local-folder"));
        assert!(state.folders.contains_key("server-folder"));
        assert!(state.collapsed_folder_ids.contains("server-folder"));
        assert!(!state.collapsed_folder_ids.contains("local-folder"));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Session("sess-1".into())),
            Some("server-folder".into())
        );
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Group("local-group".into())),
            Some("server-folder".into())
        );
        assert!(state.rename_folder("server-folder", "Renamed Folder"));
        assert_eq!(
            state.folder("server-folder").map(|f| f.name.as_str()),
            Some("Renamed Folder")
        );

        assert!(state.remap_group_id("local-group", "server-group"));
        assert!(!state.groups.contains_key("local-group"));
        assert!(state.groups.contains_key("server-group"));
        assert!(state.collapsed_group_ids.contains("server-group"));
        assert!(!state.collapsed_group_ids.contains("local-group"));
        assert_eq!(
            state.parent_of(&SidebarOrganizationItem::Group("server-group".into())),
            Some("server-folder".into())
        );
        assert!(state.rename_group("server-group", "Final Group"));
        assert_eq!(
            state.group("server-group").map(|g| g.name.as_str()),
            Some("Final Group")
        );
    }
}
