//! Session groups: several Agent sessions of one workspace shown together.
//!
//! A session group is a sidebar organization unit that also owns a multi-pane
//! workspace. The group is *not* a preview multi-tab window: the preview panel
//! groups files, Git diffs and terminals, while a session group groups Agent
//! conversations of a single Worktree and gives them one shared right-hand
//! column.
//!
//! This module owns the framework-neutral state only. Identifiers and clock
//! values are injected by the caller, exactly like the rest of this crate.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use vibex_core::{
    AppliedGroupLayout, SessionGroupLayoutIntent, SessionGroupLayoutPreset,
    VIBEX_USE_MAX_LIVE_PANES, VibexUseRef,
};

use crate::SplitDirection;
use crate::agent_ordering::move_strings_relative;

/// Distinct team outcomes; a finished round is not an accepted task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionGroupTeamStatus {
    pub running: usize,
    pub waiting: usize,
    pub review: usize,
    pub results_ready: usize,
    pub completed: usize,
    pub failed: usize,
    pub cancelled: usize,
}

impl SessionGroupTeamStatus {
    pub fn record(
        &mut self,
        node: Option<&vibex_core::SessionTreeNode>,
        state: vibex_core::AgentSessionState,
    ) {
        use vibex_core::{AgentSessionState, DelegationCompletionPolicy, DelegationTaskPhase};
        match node.and_then(|node| node.task_phase) {
            Some(DelegationTaskPhase::Completed)
                if node.and_then(|node| node.completion_policy)
                    == Some(DelegationCompletionPolicy::SingleTurnLegacy) =>
            {
                self.results_ready += 1
            }
            Some(DelegationTaskPhase::Completed) => self.completed += 1,
            Some(DelegationTaskPhase::Failed) => self.failed += 1,
            Some(DelegationTaskPhase::Cancelled) => self.cancelled += 1,
            Some(DelegationTaskPhase::AwaitingReview) => self.review += 1,
            _ if node.is_some_and(|node| node.blocked_on.is_some())
                || state == AgentSessionState::NeedsInput =>
            {
                self.waiting += 1
            }
            Some(
                DelegationTaskPhase::Queued
                | DelegationTaskPhase::Starting
                | DelegationTaskPhase::Active
                | DelegationTaskPhase::Cancelling,
            ) => self.running += 1,
            None => match state {
                AgentSessionState::Initializing | AgentSessionState::Running => self.running += 1,
                AgentSessionState::Error => self.failed += 1,
                _ => {}
            },
        }
    }
}

/// How many groups one sidebar may hold.
pub const SESSION_GROUP_LIMIT: usize = 500;
/// How many sessions one group may hold.
pub const SESSION_GROUP_MEMBER_LIMIT: usize = 64;
/// Group names are bounded like folder names.
pub const SESSION_GROUP_NAME_MAX_CHARS: usize = 160;
/// How many panes one group workspace may split into.
pub const SESSION_GROUP_PANE_LIMIT: usize = 8;
/// How many live panes an automatic layout may ask for.
///
/// A hand-split workspace is not bounded by this: every pane it paints owns a
/// live conversation, up to [`SESSION_GROUP_PANE_LIMIT`]. The bound is what an
/// Agent-requested presentation may open at once, so a wide split it creates
/// cannot multiply the per-session resident cost without limit.
pub const SESSION_GROUP_LIVE_PANE_LIMIT: usize = 4;
/// Split shares are stored as integer per-mille so the whole group stays
/// `Eq + Hash` and no persisted document can carry a NaN share.
pub const SESSION_GROUP_SPLIT_SCALE: u32 = 1_000;
/// One pane never shrinks below this share of a split.
const SESSION_GROUP_MIN_SPLIT_SHARE: u32 = 50;
const SESSION_GROUP_MAX_SPLIT_SHARE: u32 = 950;

/// Converts a stored per-mille share into the `0.0..=1.0` ratio the layout
/// renderer wants.
pub fn split_share(size: u16) -> f32 {
    f32::from(size) / SESSION_GROUP_SPLIT_SCALE as f32
}

/// The default pane id of a freshly created group workspace.
pub const SESSION_GROUP_MAIN_PANE_ID: &str = "session-group-pane-main";

/// One pane of a split workspace: the sessions stacked in this pane and the one
/// on top.
///
/// The pane belongs to a [`PaneTree`], which a session group owns through its
/// [`PaneLayout`] but which is not tied to a group: the same tree can host any
/// set of sessions.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pane {
    pub id: String,
    pub session_ids: Vec<String>,
    #[serde(default)]
    pub active_session_id: Option<String>,
}

impl Pane {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            session_ids: Vec::new(),
            active_session_id: None,
        }
    }

    /// Drops references to sessions the pane no longer holds and repairs the
    /// active selection so it always names a session the pane still shows.
    fn normalize(&mut self, members: &BTreeSet<String>) {
        let mut seen = BTreeSet::new();
        self.session_ids
            .retain(|session_id| members.contains(session_id) && seen.insert(session_id.clone()));
        self.session_ids.truncate(SESSION_GROUP_MEMBER_LIMIT);
        self.repair_active_session();
    }

    /// Points the active selection at a session the pane still shows.
    fn repair_active_session(&mut self) {
        let active_is_valid = self
            .active_session_id
            .as_ref()
            .is_some_and(|session_id| self.session_ids.contains(session_id));
        if !active_is_valid {
            self.active_session_id = self.session_ids.first().cloned();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.session_ids.is_empty()
    }
}

/// Former name of [`Pane`], from when only a session group could split.
pub type SessionGroupPane = Pane;

/// The pane tree of one split workspace.
///
/// The shape mirrors [`crate::PreviewSplitNode`] because both are split trees,
/// but the payload is a [`Pane`] — a session workspace never shares the
/// preview panel's tab set.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneTree {
    Pane {
        pane: Pane,
    },
    Split {
        id: String,
        direction: SplitDirection,
        children: Vec<PaneTree>,
        #[serde(default)]
        sizes: Vec<u16>,
    },
}

/// Former name of [`PaneTree`], from when only a session group could split.
pub type SessionGroupLayout = PaneTree;

impl Default for PaneTree {
    fn default() -> Self {
        Self::Pane {
            pane: Pane::new(SESSION_GROUP_MAIN_PANE_ID),
        }
    }
}

impl PaneTree {
    pub fn pane(pane_id: &str) -> Self {
        Self::Pane {
            pane: Pane::new(pane_id),
        }
    }

    fn for_each_pane(&self, visit: &mut impl FnMut(&Pane)) {
        match self {
            Self::Pane { pane } => visit(pane),
            Self::Split { children, .. } => {
                for child in children {
                    child.for_each_pane(visit);
                }
            }
        }
    }

    fn for_each_pane_mut(&mut self, visit: &mut impl FnMut(&mut Pane)) {
        match self {
            Self::Pane { pane } => visit(pane),
            Self::Split { children, .. } => {
                for child in children {
                    child.for_each_pane_mut(visit);
                }
            }
        }
    }

    pub fn pane_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        self.for_each_pane(&mut |pane| ids.push(pane.id.clone()));
        ids
    }

    pub fn pane_count(&self) -> usize {
        self.pane_ids().len()
    }

    pub fn find_pane(&self, pane_id: &str) -> Option<&Pane> {
        match self {
            Self::Pane { pane } => (pane.id == pane_id).then_some(pane),
            Self::Split { children, .. } => {
                children.iter().find_map(|child| child.find_pane(pane_id))
            }
        }
    }

    pub fn contains_pane(&self, pane_id: &str) -> bool {
        self.find_pane(pane_id).is_some()
    }

    /// The pane that currently shows `session_id`, if any.
    pub fn pane_containing_session(&self, session_id: &str) -> Option<String> {
        match self {
            Self::Pane { pane } => pane
                .session_ids
                .iter()
                .any(|id| id == session_id)
                .then(|| pane.id.clone()),
            Self::Split { children, .. } => children
                .iter()
                .find_map(|child| child.pane_containing_session(session_id)),
        }
    }

    pub fn first_pane_id(&self) -> Option<String> {
        match self {
            Self::Pane { pane } => Some(pane.id.clone()),
            Self::Split { children, .. } => children.iter().find_map(Self::first_pane_id),
        }
    }

    /// The last pane in reading order, which is where overflow tabs land.
    pub fn last_pane_mut(&mut self) -> Option<&mut Pane> {
        match self {
            Self::Pane { pane } => Some(pane),
            Self::Split { children, .. } => children.iter_mut().rev().find_map(Self::last_pane_mut),
        }
    }

    /// The ordered session ids across every pane, first pane first.
    pub fn ordered_session_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        self.for_each_pane(&mut |pane| ids.extend(pane.session_ids.iter().cloned()));
        ids
    }

    fn find_pane_mut(&mut self, pane_id: &str) -> Option<&mut Pane> {
        match self {
            Self::Pane { pane } => (pane.id == pane_id).then_some(pane),
            Self::Split { children, .. } => children
                .iter_mut()
                .find_map(|child| child.find_pane_mut(pane_id)),
        }
    }

    /// Rebuilds the pane tree so that it holds exactly `members`, each in
    /// exactly one pane, and drops panes that lost every session.
    ///
    /// The first pane keeps the caller's `preferred_first_pane_id` so a layout
    /// that survives a membership change keeps its identity; the remaining
    /// panes are re-filled in tree order.
    fn reconcile_members(&mut self, members: &[String], preferred_first_pane_id: &str) {
        let member_set = members.iter().cloned().collect::<BTreeSet<_>>();
        // A pane the user opened on purpose starts empty and must survive
        // normalization; only panes that *became* empty because their sessions
        // left the group are dropped.
        let already_empty = self.empty_pane_ids();
        self.for_each_pane_mut(&mut |pane| pane.normalize(&member_set));

        // Sessions the layout forgot are appended to the first pane in member
        // order, so adding a session never reshuffles the visible panes.
        let mut placed = self
            .ordered_session_ids()
            .into_iter()
            .collect::<BTreeSet<_>>();
        let missing = members
            .iter()
            .filter(|session_id| placed.insert((*session_id).clone()))
            .cloned()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            let first_id = self
                .first_pane_id()
                .unwrap_or_else(|| preferred_first_pane_id.to_string());
            if let Some(pane) = self.find_pane_mut(&first_id) {
                pane.session_ids.extend(missing);
                pane.session_ids.truncate(SESSION_GROUP_MEMBER_LIMIT);
                if pane.active_session_id.is_none() {
                    pane.active_session_id = pane.session_ids.first().cloned();
                }
            }
        }

        self.prune_empty_panes_preserving_nested(&already_empty);
        if !self.has_any_pane() {
            *self = Self::Pane {
                pane: Pane::new(preferred_first_pane_id),
            };
            if let Some(pane) = self.find_pane_mut(preferred_first_pane_id) {
                pane.session_ids = members.to_vec();
                pane.session_ids.truncate(SESSION_GROUP_MEMBER_LIMIT);
                pane.active_session_id = pane.session_ids.first().cloned();
            }
        }
    }

    fn has_any_pane(&self) -> bool {
        match self {
            Self::Pane { .. } => true,
            Self::Split { children, .. } => children.iter().any(Self::has_any_pane),
        }
    }

    /// The ids of every pane that currently holds no session.
    fn empty_pane_ids(&self) -> BTreeSet<String> {
        let mut ids = BTreeSet::new();
        self.for_each_pane(&mut |pane| {
            if pane.is_empty() {
                ids.insert(pane.id.clone());
            }
        });
        ids
    }

    /// Removes panes that hold no sessions and collapses single-child splits.
    fn prune_empty_panes(&mut self) {
        self.prune_empty_panes_preserving(&BTreeSet::new());
    }

    /// Like [`Self::prune_empty_panes`], but keeps the panes in `keep`.
    ///
    /// `keep` names the panes that were already empty before the operation, so
    /// a pane the user deliberately opened is not mistaken for one whose
    /// sessions left the group.
    fn prune_empty_panes_preserving(&mut self, keep: &BTreeSet<String>) {
        self.prune_empty_panes_with(keep, false);
    }

    /// Like [`Self::prune_empty_panes_preserving`], but honours `keep` at every
    /// depth of the tree, not only among the root split's direct children.
    fn prune_empty_panes_preserving_nested(&mut self, keep: &BTreeSet<String>) {
        self.prune_empty_panes_with(keep, true);
    }

    fn prune_empty_panes_with(&mut self, keep: &BTreeSet<String>, keep_nested: bool) {
        match self {
            Self::Pane { .. } => {}
            Self::Split { children, .. } => {
                for child in children.iter_mut() {
                    if keep_nested {
                        child.prune_empty_panes_with(keep, true);
                    } else {
                        child.prune_empty_panes();
                    }
                }
                children.retain(|child| match child {
                    Self::Pane { pane } => !pane.is_empty() || keep.contains(&pane.id),
                    Self::Split { children, .. } => !children.is_empty(),
                });
                // A split that lost every child is itself empty.
                if children.is_empty() {
                    return;
                }
            }
        }
        // Collapsing has to happen from the outside in, so a single-child split
        // is replaced by its child rather than left as a one-pane split.
        if let Self::Split {
            children, sizes, ..
        } = self
            && children.len() == 1
        {
            let only = children.remove(0);
            let _ = sizes;
            *self = only;
        }
    }

    fn normalize_sizes(&mut self) {
        match self {
            Self::Pane { .. } => {}
            Self::Split {
                children, sizes, ..
            } => {
                for child in children.iter_mut() {
                    child.normalize_sizes();
                }
                let count = children.len();
                sizes.truncate(count);
                while sizes.len() < count {
                    sizes.push(1);
                }
                let total = sizes.iter().map(|size| u64::from(*size)).sum::<u64>();
                let scale = u64::from(SESSION_GROUP_SPLIT_SCALE as u16);
                let normalized = sizes
                    .iter()
                    .map(|size| (u64::from(*size) * scale).checked_div(total))
                    .collect::<Option<Vec<u64>>>();
                if let Some(normalized) = normalized {
                    for (size, value) in sizes.iter_mut().zip(normalized) {
                        *size = value as u16;
                    }
                } else {
                    // No usable share at all: fall back to an even split rather
                    // than leaving every pane at a degenerate weight.
                    let even = scale / (count.max(1) as u64);
                    sizes.clear();
                    sizes.resize(count, even as u16);
                }
                for size in sizes.iter_mut() {
                    *size = (*size).clamp(
                        SESSION_GROUP_MIN_SPLIT_SHARE as u16,
                        SESSION_GROUP_MAX_SPLIT_SHARE as u16,
                    );
                }
                // Clamping can move the total away from the scale, so the
                // largest pane absorbs the remainder. That keeps the shares
                // summing to the scale without ever leaving the usable band.
                let clamped_total = sizes.iter().map(|size| u64::from(*size)).sum::<u64>();
                let scale = u64::from(SESSION_GROUP_SPLIT_SCALE as u16);
                if clamped_total != scale
                    && let Some((largest_index, _)) =
                        sizes.iter().enumerate().max_by_key(|(_, size)| **size)
                {
                    let largest = u64::from(sizes[largest_index]);
                    let adjusted = largest + scale;
                    let adjusted = adjusted.saturating_sub(clamped_total);
                    sizes[largest_index] = adjusted.clamp(
                        u64::from(SESSION_GROUP_MIN_SPLIT_SHARE as u16),
                        u64::from(SESSION_GROUP_MAX_SPLIT_SHARE as u16),
                    ) as u16;
                }
            }
        }
    }

    /// Splits `pane_id` in `direction`, moving `session_id` into the new pane.
    ///
    /// The session may live in `pane_id` or in any other pane; the new pane is
    /// always spliced next to `pane_id`, which is what lets a workspace grow
    /// past two panes. Splitting a pane with its own tab moves the tab into the
    /// new half and keeps the original pane, empty and ready for another
    /// session, so a one-tab pane splits instead of refusing.
    ///
    /// Returns the new pane id, or `None` when the layout cannot split further.
    pub fn split_with_session(
        &mut self,
        pane_id: &str,
        session_id: &str,
        direction: SplitDirection,
        new_pane_id: impl Into<String>,
        new_split_id: impl Into<String>,
        position: SessionGroupSplitPosition,
    ) -> Option<String> {
        if self.pane_count() >= SESSION_GROUP_PANE_LIMIT {
            return None;
        }
        let new_pane_id = new_pane_id.into();
        if new_pane_id.is_empty() || self.contains_pane(&new_pane_id) {
            return None;
        }
        if !self.contains_pane(pane_id) || self.find_pane(pane_id)?.is_empty() {
            return None;
        }
        let source_pane_id = self.pane_containing_session(session_id)?;
        let mut already_empty = self.empty_pane_ids();
        if source_pane_id == pane_id {
            // The source pane is about to lose its only session. Keep it: the
            // reader asked for a split, not for the pane to disappear.
            already_empty.insert(pane_id.to_string());
        }
        {
            let source = self.find_pane_mut(&source_pane_id)?;
            source.session_ids.retain(|id| id != session_id);
            if source.active_session_id.as_deref() == Some(session_id) {
                source.active_session_id = source.session_ids.first().cloned();
            }
        }

        let mut moved = Pane::new(new_pane_id.clone());
        moved.session_ids.push(session_id.to_string());
        moved.active_session_id = Some(session_id.to_string());
        let moved_node = Self::Pane { pane: moved };
        let split_id = new_split_id.into();

        if !self.splice_split(pane_id, &split_id, direction, moved_node, position) {
            return None;
        }
        self.prune_empty_panes_preserving(&already_empty);
        self.normalize_sizes();
        Some(new_pane_id)
    }

    /// Splits `pane_id` in `direction`, opening a new empty pane beside it.
    ///
    /// An empty pane is a drop target: the reader moves a tab into it, or drops
    /// a sidebar session on it. It is kept across normalization so the split
    /// survives the next membership change.
    pub fn split_open_pane(
        &mut self,
        pane_id: &str,
        direction: SplitDirection,
        new_pane_id: impl Into<String>,
        new_split_id: impl Into<String>,
        position: SessionGroupSplitPosition,
    ) -> Option<String> {
        if self.pane_count() >= SESSION_GROUP_PANE_LIMIT {
            return None;
        }
        let new_pane_id = new_pane_id.into();
        if new_pane_id.is_empty() || self.contains_pane(&new_pane_id) {
            return None;
        }
        if !self.contains_pane(pane_id) {
            return None;
        }
        let opened = Self::Pane {
            pane: Pane::new(new_pane_id.clone()),
        };
        if !self.splice_split(pane_id, &new_split_id.into(), direction, opened, position) {
            return None;
        }
        self.normalize_sizes();
        Some(new_pane_id)
    }

    /// Replaces the pane `pane_id` with a two-child split holding the original
    /// pane and `moved`.
    fn splice_split(
        &mut self,
        pane_id: &str,
        split_id: &str,
        direction: SplitDirection,
        moved: Self,
        position: SessionGroupSplitPosition,
    ) -> bool {
        if matches!(self, Self::Pane { pane } if pane.id == pane_id) {
            let existing = std::mem::take(self);
            let children = match position {
                SessionGroupSplitPosition::Before => vec![moved, existing],
                SessionGroupSplitPosition::After => vec![existing, moved],
            };
            *self = Self::Split {
                id: split_id.to_string(),
                direction,
                children,
                sizes: vec![
                    (SESSION_GROUP_SPLIT_SCALE / 2) as u16,
                    (SESSION_GROUP_SPLIT_SCALE / 2) as u16,
                ],
            };
            return true;
        }
        match self {
            Self::Split { children, .. } => children.iter_mut().any(|child| {
                child.splice_split(pane_id, split_id, direction, moved.clone(), position)
            }),
            Self::Pane { .. } => false,
        }
    }

    /// Moves `session_id` into `target_pane_id`, keeping the source pane.
    ///
    /// Returns whether the layout changed. An empty source pane is pruned.
    pub fn move_session_to_pane(&mut self, session_id: &str, target_pane_id: &str) -> bool {
        let Some(source_pane_id) = self.pane_containing_session(session_id) else {
            return false;
        };
        if source_pane_id == target_pane_id {
            return false;
        }
        if !self.contains_pane(target_pane_id) {
            return false;
        }
        // Panes that were already empty stay: the reader opened them on
        // purpose. The source pane, which is about to lose its last session,
        // does not.
        let already_empty = self.empty_pane_ids();
        let Some(source) = self.find_pane_mut(&source_pane_id) else {
            return false;
        };
        source.session_ids.retain(|id| id != session_id);
        if source.active_session_id.as_deref() == Some(session_id) {
            source.active_session_id = source.session_ids.first().cloned();
        }
        let Some(target) = self.find_pane_mut(target_pane_id) else {
            return false;
        };
        if !target.session_ids.iter().any(|id| id == session_id) {
            target.session_ids.push(session_id.to_string());
        }
        target.active_session_id = Some(session_id.to_string());
        self.prune_empty_panes_preserving(&already_empty);
        self.normalize_sizes();
        true
    }

    /// Reorders the tabs of one pane. `after` places the session directly after
    /// `anchor_session_id`.
    pub fn reorder_pane_session(
        &mut self,
        pane_id: &str,
        session_id: &str,
        anchor_session_id: &str,
        after: bool,
    ) -> bool {
        if session_id == anchor_session_id {
            return false;
        }
        let Some(pane) = self.find_pane_mut(pane_id) else {
            return false;
        };
        if !pane.session_ids.iter().any(|id| id == anchor_session_id) {
            return false;
        }
        let Some(index) = pane.session_ids.iter().position(|id| id == session_id) else {
            return false;
        };
        pane.session_ids.remove(index);
        let Some(anchor_index) = pane
            .session_ids
            .iter()
            .position(|id| id == anchor_session_id)
        else {
            // The anchor vanished; restore the original order.
            pane.session_ids.insert(index, session_id.to_string());
            return false;
        };
        let insertion = anchor_index + usize::from(after);
        pane.session_ids.insert(insertion, session_id.to_string());
        true
    }

    /// Sets which session a pane shows on top.
    pub fn focus_session(&mut self, pane_id: &str, session_id: &str) -> bool {
        let Some(pane) = self.find_pane_mut(pane_id) else {
            return false;
        };
        if !pane.session_ids.iter().any(|id| id == session_id) {
            return false;
        }
        if pane.active_session_id.as_deref() == Some(session_id) {
            return false;
        }
        pane.active_session_id = Some(session_id.to_string());
        true
    }

    pub fn resize_split(&mut self, split_id: &str, sizes: Vec<u16>) -> bool {
        match self {
            Self::Pane { .. } => false,
            Self::Split {
                id,
                children,
                sizes: current,
                ..
            } => {
                if id == split_id {
                    if sizes.len() != children.len() {
                        return false;
                    }
                    if *current == sizes {
                        return false;
                    }
                    *current = sizes;
                    self.normalize_sizes();
                    return true;
                }
                children
                    .iter_mut()
                    .any(|child| child.resize_split(split_id, sizes.clone()))
            }
        }
    }

    /// Splits the group back into one pane holding every member.
    pub fn collapse_to_single_pane(&mut self, pane_id: impl Into<String>, members: &[String]) {
        let mut pane = Pane::new(pane_id);
        pane.session_ids = members.to_vec();
        pane.session_ids.truncate(SESSION_GROUP_MEMBER_LIMIT);
        pane.active_session_id = pane.session_ids.first().cloned();
        *self = Self::Pane { pane };
    }
}

/// One pane holding exactly these sessions, with the first one on top.
fn pane_with(pane_id: &str, session_ids: &[String]) -> Pane {
    let mut pane = Pane::new(pane_id);
    pane.session_ids = session_ids.to_vec();
    pane.session_ids.truncate(SESSION_GROUP_MEMBER_LIMIT);
    pane.active_session_id = pane.session_ids.first().cloned();
    pane
}

/// Even per-mille shares for `count` children.
fn even_sizes(count: usize) -> Vec<u16> {
    if count == 0 {
        return Vec::new();
    }
    let share = (SESSION_GROUP_SPLIT_SCALE / count as u32) as u16;
    let mut sizes = vec![share; count];
    if let Some(last) = sizes.last_mut() {
        *last = SESSION_GROUP_SPLIT_SCALE as u16 - share * (count as u16 - 1);
    }
    sizes
}

fn split(id: &str, direction: SplitDirection, children: Vec<PaneTree>) -> PaneTree {
    let sizes = even_sizes(children.len());
    PaneTree::Split {
        id: id.to_string(),
        direction,
        children,
        sizes,
    }
}

/// One pane per session, side by side. Sessions beyond the budget become tabs
/// on the last visible pane.
fn columns_layout(ordered: &[String], live: usize) -> (PaneTree, Vec<String>, Vec<String>) {
    let live = live.max(1).min(ordered.len());
    let visible: Vec<String> = ordered.iter().take(live).cloned().collect();
    let tabbed: Vec<String> = ordered.iter().skip(live).cloned().collect();
    if live == 1 {
        let mut pane = pane_with(SESSION_GROUP_MAIN_PANE_ID, &visible);
        pane.session_ids.extend(tabbed.iter().cloned());
        return (PaneTree::Pane { pane }, visible, tabbed);
    }
    let mut children = Vec::with_capacity(live);
    for (index, session_id) in visible.iter().enumerate() {
        children.push(PaneTree::Pane {
            pane: pane_with(&pane_id(index), std::slice::from_ref(session_id)),
        });
    }
    if let Some(last) = children.last_mut()
        && let PaneTree::Pane { pane } = last
    {
        pane.session_ids.extend(tabbed.iter().cloned());
    }
    (
        split(
            "session-group-split-columns",
            SplitDirection::Horizontal,
            children,
        ),
        visible,
        tabbed,
    )
}

/// A roughly square grid. The fourth cell and beyond stack as tabs.
fn grid_layout(ordered: &[String], live: usize) -> (PaneTree, Vec<String>, Vec<String>) {
    let live = live.max(1).min(ordered.len());
    let visible: Vec<String> = ordered.iter().take(live).cloned().collect();
    let tabbed: Vec<String> = ordered.iter().skip(live).cloned().collect();
    if live <= 2 {
        return columns_layout(ordered, live);
    }
    let columns = live.div_ceil(2);
    let rows: Vec<PaneTree> = (0..2)
        .map(|row| {
            let cells: Vec<PaneTree> = (0..columns)
                .filter_map(|column| {
                    let index = row * columns + column;
                    let session_id = visible.get(index)?;
                    Some(PaneTree::Pane {
                        pane: pane_with(&pane_id(index), std::slice::from_ref(session_id)),
                    })
                })
                .collect();
            if cells.len() == 1 {
                cells.into_iter().next().unwrap_or_default()
            } else {
                split(
                    &format!("session-group-split-row-{row}"),
                    SplitDirection::Horizontal,
                    cells,
                )
            }
        })
        .collect();
    let mut layout = split("session-group-split-grid", SplitDirection::Vertical, rows);
    if !tabbed.is_empty()
        && let Some(last_pane) = layout.last_pane_mut()
    {
        last_pane.session_ids.extend(tabbed.iter().cloned());
    }
    (layout, visible, tabbed)
}

/// The lead in a stable column of its own, workers stacked beside it.
fn lead_and_workers_layout(
    ordered: &[String],
    live: usize,
) -> (PaneTree, Vec<String>, Vec<String>) {
    let live = live.max(1).min(ordered.len());
    if live <= 2 {
        return columns_layout(ordered, live);
    }
    let visible: Vec<String> = ordered.iter().take(live).cloned().collect();
    let tabbed: Vec<String> = ordered.iter().skip(live).cloned().collect();
    let lead = PaneTree::Pane {
        pane: pane_with(&pane_id(0), std::slice::from_ref(&visible[0])),
    };
    let workers: Vec<PaneTree> = visible
        .iter()
        .enumerate()
        .skip(1)
        .map(|(index, session_id)| PaneTree::Pane {
            pane: pane_with(&pane_id(index), std::slice::from_ref(session_id)),
        })
        .collect();
    let mut worker_column = if workers.len() == 1 {
        workers.into_iter().next().unwrap_or_default()
    } else {
        split(
            "session-group-split-workers",
            SplitDirection::Vertical,
            workers,
        )
    };
    if !tabbed.is_empty()
        && let PaneTree::Pane { pane } = &mut worker_column
    {
        pane.session_ids.extend(tabbed.iter().cloned());
    } else if !tabbed.is_empty()
        && let Some(pane) = worker_column.last_pane_mut()
    {
        pane.session_ids.extend(tabbed.iter().cloned());
    }
    (
        split(
            "session-group-split-lead",
            SplitDirection::Horizontal,
            vec![lead, worker_column],
        ),
        visible,
        tabbed,
    )
}

fn pane_id(index: usize) -> String {
    if index == 0 {
        SESSION_GROUP_MAIN_PANE_ID.to_string()
    } else {
        format!("{SESSION_GROUP_MAIN_PANE_ID}-{index}")
    }
}

/// Which side of the split target the moved session lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionGroupSplitPosition {
    Before,
    After,
}

/// One session group: sidebar identity plus its multi-pane workspace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionGroupUiState {
    pub name: String,
    pub project_id: String,
    /// The Worktree this group is scoped to. Every member must belong to it.
    pub workspace_id: String,
    /// Members in group order; also the order sessions appear in the panes.
    #[serde(default)]
    pub member_session_ids: Vec<String>,
    /// The group's split workspace. Flattened, so the persisted document keeps
    /// the `layout` / `focusedPaneId` / `maximizedPaneId` keys it always had,
    /// in the same place.
    #[serde(flatten)]
    pub pane_layout: PaneLayout,
    /// Group-level auto continue. `None` inherits the project preference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_continue: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Agent-requested layout, retained until the user arranges the panes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic_layout: Option<SessionGroupLayoutIntent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    applied_automatic_layout: Option<SessionGroupLayoutIntent>,
}

impl SessionGroupUiState {
    pub fn new(
        name: impl Into<String>,
        project_id: impl Into<String>,
        workspace_id: impl Into<String>,
        member_session_ids: Vec<String>,
    ) -> Self {
        let mut member_session_ids = member_session_ids;
        member_session_ids.truncate(SESSION_GROUP_MEMBER_LIMIT);
        let mut group = Self {
            name: name.into(),
            project_id: project_id.into(),
            workspace_id: workspace_id.into(),
            member_session_ids,
            pane_layout: PaneLayout::default(),
            auto_continue: None,
            pinned: false,
            automatic_layout: None,
            applied_automatic_layout: None,
        };
        group.normalize();
        group
    }

    pub fn member_count(&self) -> usize {
        self.member_session_ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.member_session_ids.is_empty()
    }

    pub fn contains(&self, session_id: &str) -> bool {
        self.member_session_ids.iter().any(|id| id == session_id)
    }

    /// Clones this session group into a target project/workspace by remapping
    /// member session ids and pane stacks from `session_map`. Returns `None` if
    /// none of the group's members are present in `session_map`.
    pub fn remap_sessions(
        &self,
        target_project_id: impl Into<String>,
        target_workspace_id: impl Into<String>,
        session_map: &BTreeMap<String, String>,
    ) -> Option<Self> {
        let member_session_ids = self
            .member_session_ids
            .iter()
            .filter_map(|id| session_map.get(id).cloned())
            .collect::<Vec<_>>();
        if member_session_ids.is_empty() {
            return None;
        }
        let mut pane_layout = self.pane_layout.clone();
        pane_layout.tree.for_each_pane_mut(&mut |pane| {
            pane.session_ids = pane
                .session_ids
                .iter()
                .filter_map(|id| session_map.get(id).cloned())
                .collect();
            pane.active_session_id = pane
                .active_session_id
                .as_ref()
                .and_then(|id| session_map.get(id).cloned());
        });
        let mut cloned = Self {
            name: self.name.clone(),
            project_id: target_project_id.into(),
            workspace_id: target_workspace_id.into(),
            member_session_ids,
            pane_layout,
            auto_continue: self.auto_continue,
            pinned: self.pinned,
            automatic_layout: self.automatic_layout.clone(),
            applied_automatic_layout: self.applied_automatic_layout.clone(),
        };
        cloned.normalize();
        Some(cloned)
    }

    /// Bounds every field and re-derives the layout from the member list, so a
    /// hand-edited or stale document cannot describe a session twice.
    pub fn normalize(&mut self) {
        self.name = bounded_text(&self.name, SESSION_GROUP_NAME_MAX_CHARS)
            .unwrap_or_else(|| "Session group".to_string());
        self.project_id = bounded_text(&self.project_id, 256).unwrap_or_default();
        self.workspace_id = bounded_text(&self.workspace_id, 256).unwrap_or_default();

        let mut seen = BTreeSet::new();
        let mut normalized_members = Vec::with_capacity(self.member_session_ids.len());
        for session_id in std::mem::take(&mut self.member_session_ids) {
            let Some(session_id) = bounded_text(&session_id, 256) else {
                continue;
            };
            if seen.insert(session_id.clone()) {
                normalized_members.push(session_id);
            }
        }
        normalized_members.truncate(SESSION_GROUP_MEMBER_LIMIT);
        self.member_session_ids = normalized_members;

        self.pane_layout.reconcile_members(&self.member_session_ids);
    }

    /// Reports the arrangement the group currently has, without changing it.
    ///
    /// Presenting an existing group uses this: the caller learns what is on
    /// screen, and the user's own arrangement is left exactly as it was.
    pub fn observed_layout(&self) -> AppliedGroupLayout {
        let visible = self.live_session_ids();
        let preset = if self.pane_layout.maximized_pane_id.is_some() {
            SessionGroupLayoutPreset::Single
        } else if let Some(applied) = self.applied_automatic_layout.as_ref() {
            applied.preset
        } else {
            match &self.pane_layout.tree {
                PaneTree::Pane { .. } => SessionGroupLayoutPreset::Tabs,
                PaneTree::Split { direction, .. } => match direction {
                    SplitDirection::Horizontal => SessionGroupLayoutPreset::Columns,
                    SplitDirection::Vertical => SessionGroupLayoutPreset::Grid,
                },
            }
        };
        let reference =
            |id: &String| VibexUseRef::new(vibex_core::VibexUseResourceKind::Session, id.clone());
        AppliedGroupLayout {
            preset,
            live_panes: visible.len(),
            visible_session_refs: visible.iter().map(reference).collect(),
            tabbed_session_refs: self
                .member_session_ids
                .iter()
                .filter(|id| !visible.contains(id))
                .map(reference)
                .collect(),
        }
    }

    /// Applies an automatic layout using the conversation column's width in
    /// rems. Its minimum pane width scales with interface zoom.
    pub fn set_automatic_layout(
        &mut self,
        intent: SessionGroupLayoutIntent,
        width_rem: f32,
    ) -> AppliedGroupLayout {
        self.automatic_layout = Some(intent);
        self.applied_automatic_layout = None;
        self.adapt_layout_to_width(width_rem);
        self.observed_layout()
    }

    /// Reflows only when a width boundary or the requested layout changes.
    /// Tab selection remains stable while the window stays in the same band.
    fn effective_automatic_layout(&self, width_rem: f32) -> Option<SessionGroupLayoutIntent> {
        let intent = self.automatic_layout.as_ref()?;
        let budget = intent
            .preferred_live_panes
            .unwrap_or(VIBEX_USE_MAX_LIVE_PANES)
            .clamp(1, VIBEX_USE_MAX_LIVE_PANES)
            .min(self.member_count().max(1));
        let columns = if width_rem.is_finite() {
            (width_rem.max(0.0) / 24.0).floor() as usize
        } else {
            1
        };
        let preset = match intent.preset {
            SessionGroupLayoutPreset::Single | SessionGroupLayoutPreset::Tabs => intent.preset,
            _ if columns < 2 => SessionGroupLayoutPreset::Tabs,
            SessionGroupLayoutPreset::LeadAndWorkers if budget == 3 && columns >= 3 => {
                SessionGroupLayoutPreset::Columns
            }
            SessionGroupLayoutPreset::LeadAndWorkers if budget >= 4 => {
                SessionGroupLayoutPreset::Grid
            }
            SessionGroupLayoutPreset::Columns if columns < budget => SessionGroupLayoutPreset::Grid,
            _ => intent.preset,
        };
        Some(SessionGroupLayoutIntent {
            preset,
            lead_session_ref: intent.lead_session_ref.clone(),
            preferred_live_panes: Some(budget),
        })
    }

    pub fn needs_layout_adaptation(&self, width_rem: f32) -> bool {
        self.effective_automatic_layout(width_rem).as_ref()
            != self.applied_automatic_layout.as_ref()
    }

    pub fn adapt_layout_to_width(&mut self, width_rem: f32) -> bool {
        let Some(effective) = self.effective_automatic_layout(width_rem) else {
            return false;
        };
        if self.applied_automatic_layout.as_ref() == Some(&effective) {
            return false;
        }
        let focused = self.focused_session_id();
        let before = self.pane_layout.tree.clone();
        self.apply_layout_preset(
            effective.preset,
            effective
                .lead_session_ref
                .as_ref()
                .map(|reference| reference.id.as_str()),
            effective.preferred_live_panes,
        );
        if let Some(focused) = focused
            && let Some(pane_id) = self.pane_layout.tree.pane_containing_session(&focused)
        {
            self.pane_layout.tree.focus_session(&pane_id, &focused);
            self.pane_layout.focused_pane_id = pane_id;
        }
        self.applied_automatic_layout = Some(effective);
        before != self.pane_layout.tree
    }

    /// Manual pane edits take over from the automatic presentation request.
    pub fn disable_automatic_layout(&mut self) {
        self.automatic_layout = None;
        self.applied_automatic_layout = None;
    }

    pub fn apply_layout_preset(
        &mut self,
        preset: SessionGroupLayoutPreset,
        lead_session_id: Option<&str>,
        preferred_live_panes: Option<usize>,
    ) -> AppliedGroupLayout {
        let live_budget = preferred_live_panes
            .unwrap_or(SESSION_GROUP_LIVE_PANE_LIMIT)
            .clamp(1, SESSION_GROUP_LIVE_PANE_LIMIT)
            .min(SESSION_GROUP_MEMBER_LIMIT);
        let lead = lead_session_id
            .filter(|lead| self.contains(lead))
            .map(ToString::to_string)
            .or_else(|| self.member_session_ids.first().cloned());

        // The lead always stays visible; the rest are filled in member order.
        let mut ordered = Vec::with_capacity(self.member_session_ids.len());
        if let Some(lead) = lead.as_ref() {
            ordered.push(lead.clone());
        }
        for session_id in &self.member_session_ids {
            if Some(session_id) != lead.as_ref() {
                ordered.push(session_id.clone());
            }
        }

        let (layout, _, _) = match (preset, ordered.len()) {
            (_, 0) => (PaneTree::default(), Vec::new(), Vec::new()),
            (SessionGroupLayoutPreset::Single | SessionGroupLayoutPreset::Tabs, _) => {
                let pane = pane_with(SESSION_GROUP_MAIN_PANE_ID, &ordered);
                (PaneTree::Pane { pane }, ordered.clone(), Vec::new())
            }
            (SessionGroupLayoutPreset::Columns, count) => {
                columns_layout(&ordered, count.min(live_budget))
            }
            (SessionGroupLayoutPreset::Grid, count) => {
                grid_layout(&ordered, count.min(live_budget))
            }
            (SessionGroupLayoutPreset::LeadAndWorkers, count) => {
                lead_and_workers_layout(&ordered, count.min(live_budget))
            }
        };

        self.pane_layout.tree = layout;
        self.pane_layout.maximized_pane_id = None;
        let pane_ids = self.pane_layout.tree.pane_ids();
        self.pane_layout.focused_pane_id = pane_ids
            .first()
            .cloned()
            .unwrap_or_else(|| SESSION_GROUP_MAIN_PANE_ID.to_string());
        self.normalize();

        let mut applied = self.observed_layout();
        applied.preset = preset;
        applied
    }

    /// Appends sessions that are not members yet. Returns whether anything
    /// changed. Callers are responsible for rejecting a session from another
    /// workspace.
    pub fn add_members(&mut self, session_ids: &[String]) -> bool {
        let mut changed = false;
        for session_id in session_ids {
            let Some(session_id) = bounded_text(session_id, 256) else {
                continue;
            };
            if self.member_session_ids.len() >= SESSION_GROUP_MEMBER_LIMIT {
                break;
            }
            if self.member_session_ids.iter().any(|id| id == &session_id) {
                continue;
            }
            self.member_session_ids.push(session_id);
            changed = true;
        }
        if changed {
            self.normalize();
        }
        changed
    }

    /// Removes sessions from the group and from every pane.
    pub fn remove_members(&mut self, session_ids: &[String]) -> bool {
        let removing = session_ids.iter().cloned().collect::<BTreeSet<_>>();
        let before = self.member_session_ids.len();
        self.member_session_ids
            .retain(|session_id| !removing.contains(session_id));
        if self.member_session_ids.len() == before {
            return false;
        }
        self.normalize();
        true
    }

    /// Replaces the member list, keeping the sessions that remain.
    pub fn set_members(&mut self, session_ids: Vec<String>) -> bool {
        if self.member_session_ids == session_ids {
            return false;
        }
        self.member_session_ids = session_ids;
        self.normalize();
        true
    }

    /// Moves already-joined members relative to one of their own.
    ///
    /// Only members move: a session the group does not hold has no place in
    /// its order, and the member list is not a way to admit one — that is
    /// [`Self::add_members`]. The order the panes show is left to the layout,
    /// so reordering the sidebar's member rows rearranges the rows and nothing
    /// else.
    pub fn reorder_members(&mut self, moving_ids: &[String], target_id: &str, after: bool) -> bool {
        if !moving_ids
            .iter()
            .all(|session_id| self.contains(session_id))
            || !self.contains(target_id)
        {
            return false;
        }
        move_strings_relative(&mut self.member_session_ids, moving_ids, target_id, after)
    }

    /// Sessions every pane the workspace paints is showing. See
    /// [`PaneLayout::painted_session_ids`].
    pub fn painted_session_ids(&self) -> Vec<String> {
        self.pane_layout.painted_session_ids()
    }

    /// Sessions an automatic presentation reports as live. See
    /// [`PaneLayout::live_session_ids`].
    pub fn live_session_ids(&self) -> Vec<String> {
        self.pane_layout.live_session_ids()
    }

    /// The session the group workspace treats as focused.
    pub fn focused_session_id(&self) -> Option<String> {
        self.pane_layout.focused_session_id()
    }

    pub fn focus_pane(&mut self, pane_id: &str) -> bool {
        self.pane_layout.focus_pane(pane_id)
    }

    pub fn toggle_maximized_pane(&mut self, pane_id: &str) -> bool {
        self.pane_layout.toggle_maximized_pane(pane_id)
    }

    /// Collapses the workspace back to one pane holding every member.
    pub fn merge_panes(&mut self) -> bool {
        self.pane_layout.merge_panes(&self.member_session_ids)
    }
}

/// A split workspace of sessions: the pane tree plus which pane holds the
/// keyboard and which one, if any, is shown alone.
///
/// A session group owns one (flattened into its persisted document), but the
/// layout itself knows nothing about groups: it has no member list, no name and
/// no worktree. That is what lets the same split host sessions that were never
/// grouped. The pane operations live on [`PaneTree`]; this type adds the focus
/// and maximize state and the session sets the renderer derives from them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaneLayout {
    /// Persisted as `layout`: the key the group document always used.
    #[serde(default, rename = "layout")]
    pub tree: PaneTree,
    #[serde(default)]
    pub focused_pane_id: String,
    /// Pane shown alone, covering the rest of the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximized_pane_id: Option<String>,
}

impl Default for PaneLayout {
    fn default() -> Self {
        Self {
            tree: PaneTree::default(),
            focused_pane_id: SESSION_GROUP_MAIN_PANE_ID.to_string(),
            maximized_pane_id: None,
        }
    }
}

impl PaneLayout {
    /// One pane holding `session_ids`, the first on top and focused.
    pub fn single_pane(pane_id: impl Into<String>, session_ids: &[String]) -> Self {
        let pane_id = pane_id.into();
        Self {
            tree: PaneTree::Pane {
                pane: pane_with(&pane_id, session_ids),
            },
            focused_pane_id: pane_id,
            maximized_pane_id: None,
        }
    }

    /// Sessions every pane the workspace paints is showing: the active tab of
    /// each painted pane, in pane order.
    ///
    /// This is the set the renderer owns views for. It is deliberately
    /// *independent of keyboard focus*: a pane the layout paints keeps a live
    /// conversation for as long as it is painted, so moving the keyboard to a
    /// sibling can never replace one pane's conversation with the
    /// "select this pane" placeholder. A maximized workspace paints one pane,
    /// so exactly that pane's session is returned.
    ///
    /// Every pane is bounded by [`SESSION_GROUP_PANE_LIMIT`], which is what
    /// keeps a hand-split workspace finite; the four-pane
    /// [`SESSION_GROUP_LIVE_PANE_LIMIT`] bounds what an automatic layout may
    /// open, not what the user already split by hand.
    pub fn painted_session_ids(&self) -> Vec<String> {
        let mut sessions = Vec::new();
        for pane_id in self.tree.pane_ids() {
            if self
                .maximized_pane_id
                .as_deref()
                .is_some_and(|maximized| maximized != pane_id)
            {
                continue;
            }
            let Some(active) = self
                .tree
                .find_pane(&pane_id)
                .and_then(|pane| pane.active_session_id.clone())
            else {
                continue;
            };
            if !sessions.contains(&active) {
                sessions.push(active);
            }
        }
        sessions
    }

    /// Sessions an automatic presentation reports as live: the focused pane
    /// first, then the remaining panes in tree order, bounded by
    /// [`SESSION_GROUP_LIVE_PANE_LIMIT`].
    ///
    /// The ordering and the bound describe what an Agent-requested layout asks
    /// for, so a presentation report stays comparable across requests. They are
    /// deliberately not what decides a hand-split pane's content — that is
    /// [`Self::painted_session_ids`], which cannot change when focus moves.
    pub fn live_session_ids(&self) -> Vec<String> {
        let pane_ids = self.tree.pane_ids();
        let mut ordered = Vec::with_capacity(pane_ids.len());
        if pane_ids.iter().any(|id| id == &self.focused_pane_id) {
            ordered.push(self.focused_pane_id.clone());
        }
        for pane_id in pane_ids {
            if !ordered.contains(&pane_id) {
                ordered.push(pane_id);
            }
        }
        if let Some(maximized) = self.maximized_pane_id.as_ref()
            && ordered.iter().any(|id| id == maximized)
        {
            ordered.retain(|id| id == maximized);
        }
        let mut sessions = Vec::new();
        for pane_id in ordered.into_iter().take(SESSION_GROUP_LIVE_PANE_LIMIT) {
            let Some(pane) = self.tree.find_pane(&pane_id) else {
                continue;
            };
            let Some(active) = pane.active_session_id.clone() else {
                continue;
            };
            if !sessions.contains(&active) {
                sessions.push(active);
            }
        }
        sessions
    }

    /// The session the workspace treats as focused: the active tab of the
    /// focused pane.
    pub fn focused_session_id(&self) -> Option<String> {
        self.tree
            .find_pane(&self.focused_pane_id)
            .and_then(|pane| pane.active_session_id.clone())
    }

    pub fn focus_pane(&mut self, pane_id: &str) -> bool {
        if self.focused_pane_id == pane_id || !self.tree.contains_pane(pane_id) {
            return false;
        }
        self.focused_pane_id = pane_id.to_string();
        true
    }

    pub fn toggle_maximized_pane(&mut self, pane_id: &str) -> bool {
        if !self.tree.contains_pane(pane_id) {
            return false;
        }
        if self.maximized_pane_id.as_deref() == Some(pane_id) {
            self.maximized_pane_id = None;
        } else {
            self.maximized_pane_id = Some(pane_id.to_string());
            self.focused_pane_id = pane_id.to_string();
        }
        true
    }

    /// Collapses the workspace back to one pane holding `session_ids`.
    ///
    /// A group passes its member list; a layout without one passes the
    /// sessions it currently shows ([`PaneTree::ordered_session_ids`]).
    pub fn merge_panes(&mut self, session_ids: &[String]) -> bool {
        if self.tree.pane_count() <= 1 && self.maximized_pane_id.is_none() {
            return false;
        }
        let pane_id = self
            .tree
            .first_pane_id()
            .unwrap_or_else(|| SESSION_GROUP_MAIN_PANE_ID.to_string());
        self.tree
            .collapse_to_single_pane(pane_id.clone(), session_ids);
        self.focused_pane_id = pane_id;
        self.maximized_pane_id = None;
        true
    }

    /// Rebuilds the tree around a group's member list: every member in exactly
    /// one pane, panes that lost every session dropped, and the focus and
    /// maximize state repaired.
    fn reconcile_members(&mut self, members: &[String]) {
        let preferred_first = self.preferred_first_pane_id();
        self.tree.reconcile_members(members, &preferred_first);
        self.tree.normalize_sizes();
        self.repair_focus();
    }

    /// Normalizes a layout that has no member list.
    ///
    /// Sessions outside `known` (deleted, archived, or never loaded) are
    /// dropped, and a session listed in more than one pane keeps only its first
    /// place. Unlike a group, nothing is *added*: the layout shows exactly the
    /// sessions it was given. A pane that was already empty is one the reader
    /// opened on purpose and survives at any depth; a pane that only became
    /// empty here is pruned, and its split collapses. The tree always keeps at
    /// least one pane.
    pub fn normalize_free(&mut self, known: &BTreeSet<String>) {
        let preferred_first = self.preferred_first_pane_id();
        let already_empty = self.tree.empty_pane_ids();
        let mut placed = BTreeSet::new();
        self.tree.for_each_pane_mut(&mut |pane| {
            pane.session_ids.retain(|session_id| {
                known.contains(session_id) && placed.insert(session_id.clone())
            });
            pane.session_ids.truncate(SESSION_GROUP_MEMBER_LIMIT);
            pane.repair_active_session();
        });
        self.tree
            .prune_empty_panes_preserving_nested(&already_empty);
        if !self.tree.has_any_pane() {
            self.tree = PaneTree::pane(&preferred_first);
        }
        self.tree.normalize_sizes();
        self.repair_focus();
    }

    /// Shows `session_id` as the active tab of `pane_id` and focuses that pane.
    ///
    /// A session another pane holds moves here; a session the layout does not
    /// hold yet joins as a new tab. A layout without a member list grows this
    /// way, which is how an ad-hoc split takes a session the reader drops on
    /// its tab strip. Returns whether the layout changed.
    pub fn add_session_to_pane(&mut self, pane_id: &str, session_id: &str) -> bool {
        if !self.tree.contains_pane(pane_id) {
            return false;
        }
        let changed = match self.tree.pane_containing_session(session_id) {
            Some(source) if source == pane_id => self.tree.focus_session(pane_id, session_id),
            Some(_) => self.tree.move_session_to_pane(session_id, pane_id),
            None => {
                let Some(pane) = self.tree.find_pane_mut(pane_id) else {
                    return false;
                };
                if pane.session_ids.len() >= SESSION_GROUP_MEMBER_LIMIT {
                    return false;
                }
                pane.session_ids.push(session_id.to_string());
                pane.active_session_id = Some(session_id.to_string());
                true
            }
        };
        self.focus_pane(pane_id) | changed
    }

    /// Splits `pane_id` in `direction` and shows `session_id` alone in the new
    /// pane, which takes the keyboard.
    ///
    /// The session may already live in any pane of the layout, or be new to
    /// it. Either the whole split happens or nothing changes: a layout at
    /// [`SESSION_GROUP_PANE_LIMIT`] refuses without having picked the session
    /// up. Returns the new pane's id.
    pub fn split_with_new_session(
        &mut self,
        pane_id: &str,
        session_id: &str,
        direction: SplitDirection,
        new_pane_id: impl Into<String>,
        new_split_id: impl Into<String>,
    ) -> Option<String> {
        if self.tree.pane_count() >= SESSION_GROUP_PANE_LIMIT || !self.tree.contains_pane(pane_id) {
            return None;
        }
        let mut tree = self.tree.clone();
        if tree.pane_containing_session(session_id).is_none() {
            // A session new to the layout starts as a hidden tab of the pane it
            // splits from, so the split below moves it like any other tab.
            tree.find_pane_mut(pane_id)?
                .session_ids
                .push(session_id.to_string());
        }
        let new_pane_id = tree.split_with_session(
            pane_id,
            session_id,
            direction,
            new_pane_id,
            new_split_id,
            SessionGroupSplitPosition::After,
        )?;
        self.tree = tree;
        self.focused_pane_id = new_pane_id.clone();
        self.repair_focus();
        Some(new_pane_id)
    }

    /// Closes `pane_id`; the sessions it held leave the layout.
    ///
    /// The last pane cannot be closed — the caller decides what an empty
    /// workspace becomes. Panes the reader opened empty elsewhere survive, the
    /// split that held the closed pane collapses, and focus moves to a pane
    /// the layout still has. Returns the sessions the pane held, or `None`
    /// when nothing was closed.
    pub fn close_pane(&mut self, pane_id: &str) -> Option<Vec<String>> {
        if self.tree.pane_count() <= 1 {
            return None;
        }
        let mut keep = self.tree.empty_pane_ids();
        keep.remove(pane_id);
        let pane = self.tree.find_pane_mut(pane_id)?;
        let removed = std::mem::take(&mut pane.session_ids);
        pane.active_session_id = None;
        self.tree.prune_empty_panes_preserving_nested(&keep);
        self.tree.normalize_sizes();
        self.repair_focus();
        Some(removed)
    }

    /// Takes `session_id` out of the layout. The pane it emptied is pruned
    /// unless it is the last one. Returns whether the session was there.
    pub fn remove_session(&mut self, session_id: &str) -> bool {
        if self.tree.pane_containing_session(session_id).is_none() {
            return false;
        }
        let known = self
            .tree
            .ordered_session_ids()
            .into_iter()
            .filter(|id| id != session_id)
            .collect::<BTreeSet<_>>();
        self.normalize_free(&known);
        true
    }

    /// Whether a layout without a member list has nothing left to split.
    ///
    /// That is a layout holding no session at all — whatever panes it has
    /// left, they are empty ones nothing can be selected into — or one pane
    /// showing at most one session, which is the plain session view with extra
    /// chrome. One pane holding several tabs still has something to split.
    pub fn has_nothing_to_split(&self) -> bool {
        let sessions = self.tree.ordered_session_ids().len();
        sessions == 0 || (self.tree.pane_count() <= 1 && sessions <= 1)
    }

    /// Bounds a layout without a member list that was read back from disk.
    ///
    /// The document may be stale or hand-edited, so it is held to the same
    /// limits the gestures enforce: a session id is bounded and listed once,
    /// a pane that only lost unreadable ids is pruned the way
    /// [`Self::normalize_free`] prunes one, and a tree past
    /// [`SESSION_GROUP_PANE_LIMIT`] closes its trailing panes until it fits.
    /// A tree that names one pane id twice cannot be addressed pane by pane,
    /// so it collapses to one pane holding its sessions in reading order.
    pub fn normalize_persisted(&mut self) {
        let pane_ids = self.tree.pane_ids();
        let unique_pane_ids = pane_ids.iter().collect::<BTreeSet<_>>();
        let pane_ids_valid = unique_pane_ids.len() == pane_ids.len()
            && pane_ids
                .iter()
                .all(|id| bounded_text(id, 256).as_deref() == Some(id.as_str()));
        if !pane_ids_valid {
            let sessions = self.tree.ordered_session_ids();
            *self = Self::single_pane(SESSION_GROUP_MAIN_PANE_ID, &sessions);
        }
        let known = self
            .tree
            .ordered_session_ids()
            .into_iter()
            .filter(|id| bounded_text(id, 256).as_deref() == Some(id.as_str()))
            .collect::<BTreeSet<_>>();
        self.normalize_free(&known);
        while self.tree.pane_count() > SESSION_GROUP_PANE_LIMIT {
            let Some(last) = self.tree.pane_ids().pop() else {
                break;
            };
            if self.close_pane(&last).is_none() {
                break;
            }
        }
        if self
            .maximized_pane_id
            .as_deref()
            .is_some_and(|pane_id| bounded_text(pane_id, 256).is_none())
        {
            self.maximized_pane_id = None;
        }
    }

    /// The session whose project and Worktree a new session started from
    /// `pane_id` belongs with.
    ///
    /// A pane showing a session answers with that session. An empty pane has
    /// none of its own, so it borrows its neighbour's: the nearest pane before
    /// it in reading order that shows a session — the pane it was split from,
    /// for a pane opened empty beside another — or else the nearest one after
    /// it. A layout that shows no session at all answers `None`.
    pub fn draft_anchor_session(&self, pane_id: &str) -> Option<String> {
        let pane_ids = self.tree.pane_ids();
        let index = pane_ids.iter().position(|id| id == pane_id)?;
        let active = |id: &String| {
            self.tree
                .find_pane(id)
                .and_then(|pane| pane.active_session_id.clone())
        };
        active(&pane_ids[index])
            .or_else(|| pane_ids[..index].iter().rev().find_map(active))
            .or_else(|| pane_ids[index + 1..].iter().find_map(active))
    }

    fn preferred_first_pane_id(&self) -> String {
        if self.focused_pane_id.is_empty() {
            SESSION_GROUP_MAIN_PANE_ID.to_string()
        } else {
            self.focused_pane_id.clone()
        }
    }

    /// Points focus at a pane the tree still has and drops a maximized pane
    /// the tree lost.
    fn repair_focus(&mut self) {
        let pane_ids = self.tree.pane_ids();
        if !pane_ids.iter().any(|id| id == &self.focused_pane_id) {
            self.focused_pane_id = pane_ids
                .first()
                .cloned()
                .unwrap_or_else(|| SESSION_GROUP_MAIN_PANE_ID.to_string());
        }
        if self
            .maximized_pane_id
            .as_ref()
            .is_some_and(|pane_id| !pane_ids.iter().any(|id| id == pane_id))
        {
            self.maximized_pane_id = None;
        }
    }
}

fn bounded_text(value: &str, max_chars: usize) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        return None;
    }
    Some(trimmed.to_string())
}

/// The group name a new group should take inside one workspace: `会话组 N` for
/// the first free ordinal, or `Session group N` in an English locale.
pub fn next_available_group_name<'a>(
    existing_names: impl IntoIterator<Item = &'a str>,
    localized_stem: &str,
) -> String {
    let taken = existing_names
        .into_iter()
        .map(|name| name.to_lowercase())
        .collect::<BTreeSet<_>>();
    let mut ordinal = 1usize;
    loop {
        let candidate = format!("{localized_stem} {ordinal}");
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        ordinal += 1;
        if ordinal > SESSION_GROUP_LIMIT {
            return format!("{localized_stem} {ordinal}");
        }
    }
}

/// Groups ordered for the sidebar: pinned first, then the caller's order, then
/// by name so a freshly discovered group never lands above a placed one.
pub fn ordered_groups<'a>(
    groups: impl IntoIterator<Item = (&'a String, &'a SessionGroupUiState)>,
    order: &[String],
) -> Vec<(String, &'a SessionGroupUiState)> {
    let positions = order
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut entries = groups
        .into_iter()
        .map(|(id, group)| (id.clone(), group))
        .collect::<Vec<_>>();
    entries.sort_by(|(left_id, left), (right_id, right)| {
        left.pinned
            .cmp(&right.pinned)
            .reverse()
            .then_with(|| {
                let left_position = positions.get(left_id.as_str()).copied();
                let right_position = positions.get(right_id.as_str()).copied();
                match (left_position, right_position) {
                    (Some(left), Some(right)) => left.cmp(&right),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            })
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left_id.cmp(right_id))
    });
    entries
}

/// A group as `desktop-ui-state.json` stored it before the split workspace
/// became a [`PaneLayout`]: a split, a maximized pane and every optional key.
/// Loading and saving it must reproduce these exact bytes.
#[cfg(test)]
pub(crate) const SESSION_GROUP_DOCUMENT_FIXTURE: &str = r#"{"name":"Squad","projectId":"project-a","workspaceId":"workspace-a","memberSessionIds":["a","b","c"],"layout":{"kind":"split","id":"split-1","direction":"horizontal","children":[{"kind":"pane","pane":{"id":"session-group-pane-main","sessionIds":["a","b"],"activeSessionId":"a"}},{"kind":"pane","pane":{"id":"pane-2","sessionIds":["c"],"activeSessionId":"c"}}],"sizes":[500,500]},"focusedPaneId":"pane-2","maximizedPaneId":"pane-2","autoContinue":true,"pinned":true,"automaticLayout":{"preset":"lead_and_workers","leadSessionRef":null,"preferredLivePanes":4}}"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn members(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_string()).collect()
    }

    #[test]
    fn a_new_group_holds_every_member_in_one_pane() {
        let group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a", "b"]));
        assert_eq!(group.member_count(), 2);
        assert_eq!(group.pane_layout.tree.pane_count(), 1);
        assert_eq!(
            group.pane_layout.focused_pane_id,
            SESSION_GROUP_MAIN_PANE_ID
        );
        assert_eq!(
            group.pane_layout.tree.ordered_session_ids(),
            members(&["a", "b"])
        );
        assert_eq!(group.focused_session_id().as_deref(), Some("a"));
    }

    #[test]
    fn an_empty_group_still_describes_one_pane() {
        let group = SessionGroupUiState::new("会话组 1", "project", "workspace", Vec::new());
        assert!(group.is_empty());
        assert_eq!(group.pane_layout.tree.pane_count(), 1);
        assert_eq!(group.focused_session_id(), None);
    }

    #[test]
    fn adding_and_removing_members_keeps_the_layout_consistent() {
        let mut group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a"]));
        assert!(group.add_members(&members(&["b", "c"])));
        assert!(!group.add_members(&members(&["b"])));
        assert_eq!(group.member_count(), 3);
        assert_eq!(group.pane_layout.tree.pane_count(), 1);

        assert!(group.remove_members(&members(&["a"])));
        assert_eq!(group.member_count(), 2);
        assert_eq!(
            group.pane_layout.tree.ordered_session_ids(),
            members(&["b", "c"])
        );
        assert_eq!(group.focused_session_id().as_deref(), Some("b"));
    }

    #[test]
    fn removing_every_member_leaves_a_valid_empty_layout() {
        let mut group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a", "b"]));
        assert!(group.remove_members(&members(&["a", "b"])));
        assert!(group.is_empty());
        assert_eq!(group.pane_layout.tree.pane_count(), 1);
        assert_eq!(group.focused_session_id(), None);
        assert!(group.live_session_ids().is_empty());
    }

    #[test]
    fn splitting_moves_a_session_into_a_second_pane() {
        let mut group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a", "b"]));
        let new_pane = group
            .pane_layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "b",
                SplitDirection::Horizontal,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("split should succeed");
        assert_eq!(new_pane, "pane-2");
        assert_eq!(group.pane_layout.tree.pane_count(), 2);
        assert_eq!(
            group
                .pane_layout
                .tree
                .pane_containing_session("a")
                .as_deref(),
            Some(SESSION_GROUP_MAIN_PANE_ID)
        );
        assert_eq!(
            group
                .pane_layout
                .tree
                .pane_containing_session("b")
                .as_deref(),
            Some("pane-2")
        );
        // Both members are still present exactly once.
        let mut ordered = group.pane_layout.tree.ordered_session_ids();
        ordered.sort();
        assert_eq!(ordered, members(&["a", "b"]));
    }

    #[test]
    fn splitting_a_pane_with_one_session_moves_it_and_keeps_the_pane() {
        let mut group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a"]));
        let opened = group
            .pane_layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "a",
                SplitDirection::Horizontal,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("a one-tab pane should still split");
        // The tab lands in the new half and the original pane stays, empty, so
        // the reader can fill it with another session.
        assert_eq!(opened, "pane-2");
        assert_eq!(
            group
                .pane_layout
                .tree
                .pane_containing_session("a")
                .as_deref(),
            Some("pane-2")
        );
        assert_eq!(group.pane_layout.tree.pane_count(), 2);
        assert!(
            group
                .pane_layout
                .tree
                .find_pane(SESSION_GROUP_MAIN_PANE_ID)
                .is_some_and(|pane| pane.is_empty())
        );
        // And the empty pane survives the next membership change.
        assert!(group.add_members(&members(&["b"])));
        assert_eq!(group.pane_layout.tree.pane_count(), 2);
    }

    #[test]
    fn splitting_stops_at_the_pane_limit() {
        let mut group = SessionGroupUiState::new(
            "会话组 1",
            "project",
            "workspace",
            members(&["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]),
        );
        for index in 0..(SESSION_GROUP_PANE_LIMIT - 1) {
            let pane_id = group
                .pane_layout
                .tree
                .first_pane_id()
                .expect("a pane should remain");
            let moved = group
                .pane_layout
                .tree
                .find_pane(&pane_id)
                .and_then(|pane| pane.session_ids.last().cloned())
                .expect("a session should remain");
            if group
                .pane_layout
                .tree
                .split_with_session(
                    &pane_id,
                    &moved,
                    SplitDirection::Horizontal,
                    format!("pane-{index}"),
                    format!("split-{index}"),
                    SessionGroupSplitPosition::After,
                )
                .is_none()
            {
                break;
            }
        }
        assert_eq!(
            group.pane_layout.tree.pane_count(),
            SESSION_GROUP_PANE_LIMIT
        );
        assert!(
            group
                .pane_layout
                .tree
                .split_with_session(
                    SESSION_GROUP_MAIN_PANE_ID,
                    "a",
                    SplitDirection::Horizontal,
                    "pane-overflow",
                    "split-overflow",
                    SessionGroupSplitPosition::After,
                )
                .is_none()
        );
    }

    /// A workspace grows past two panes by splitting any pane again, which is
    /// what makes a group behave like a tab panel instead of a fixed pair.
    #[test]
    fn a_workspace_grows_past_two_panes() {
        let mut group = SessionGroupUiState::new(
            "会话组 1",
            "project",
            "workspace",
            members(&["a", "b", "c", "d"]),
        );
        group
            .pane_layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "b",
                SplitDirection::Horizontal,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("first split");
        // The pane that kept the other sessions splits again, so the workspace
        // reaches three panes without ever merging anything back.
        group
            .pane_layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "c",
                SplitDirection::Horizontal,
                "pane-3",
                "split-2",
                SessionGroupSplitPosition::After,
            )
            .expect("second split");
        // A pane holding one tab has nothing to leave behind, so it opens an
        // empty pane instead; that is the path a one-tab pane grows by.
        group
            .pane_layout
            .tree
            .split_open_pane(
                "pane-2",
                SplitDirection::Vertical,
                "pane-4",
                "split-3",
                SessionGroupSplitPosition::After,
            )
            .expect("third split");
        assert_eq!(group.pane_layout.tree.pane_count(), 4);
        assert_eq!(group.pane_layout.tree.ordered_session_ids().len(), 4);
        for session_id in ["a", "b", "c", "d"] {
            assert!(
                group
                    .pane_layout
                    .tree
                    .pane_containing_session(session_id)
                    .is_some(),
                "{session_id} should still live in exactly one pane"
            );
        }
    }

    /// Splitting with a session that lives in another pane moves it next to the
    /// target, which is how a drag from one pane (or the sidebar) creates a new
    /// pane instead of doing nothing.
    #[test]
    fn a_session_from_another_pane_splits_next_to_the_target() {
        let mut group = SessionGroupUiState::new(
            "会话组 1",
            "project",
            "workspace",
            members(&["a", "b", "c"]),
        );
        group
            .pane_layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "c",
                SplitDirection::Horizontal,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("first split");
        // "a" lives in the main pane; splitting pane-2 with it must still work.
        let opened = group
            .pane_layout
            .tree
            .split_with_session(
                "pane-2",
                "a",
                SplitDirection::Vertical,
                "pane-3",
                "split-2",
                SessionGroupSplitPosition::After,
            )
            .expect("cross-pane split");
        assert_eq!(opened, "pane-3");
        assert_eq!(
            group
                .pane_layout
                .tree
                .pane_containing_session("a")
                .as_deref(),
            Some("pane-3")
        );
        assert_eq!(group.pane_layout.tree.pane_count(), 3);
        assert_eq!(group.pane_layout.tree.ordered_session_ids().len(), 3);
    }

    /// A pane opened on purpose starts empty and has to survive normalization,
    /// or the split the reader just made would disappear on the next edit.
    #[test]
    fn an_opened_empty_pane_survives_normalization() {
        let mut group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a"]));
        let opened = group
            .pane_layout
            .tree
            .split_open_pane(
                SESSION_GROUP_MAIN_PANE_ID,
                SplitDirection::Horizontal,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("opening a pane should succeed");
        assert_eq!(opened, "pane-2");
        assert_eq!(group.pane_layout.tree.pane_count(), 2);
        assert!(
            group
                .pane_layout
                .tree
                .find_pane("pane-2")
                .is_some_and(|pane| pane.is_empty())
        );

        // Any later membership change normalizes the group; the empty pane stays.
        assert!(group.add_members(&members(&["b"])));
        assert_eq!(group.pane_layout.tree.pane_count(), 2);
        assert!(
            group
                .pane_layout
                .tree
                .find_pane("pane-2")
                .is_some_and(|pane| pane.is_empty())
        );

        // Filling it makes it an ordinary pane holding that session.
        assert!(group.pane_layout.tree.move_session_to_pane("b", "pane-2"));
        assert_eq!(
            group
                .pane_layout
                .tree
                .pane_containing_session("b")
                .as_deref(),
            Some("pane-2")
        );
        assert_eq!(group.pane_layout.tree.pane_count(), 2);
    }

    #[test]
    fn moving_a_session_out_of_a_pane_prunes_the_empty_pane() {
        let mut group = SessionGroupUiState::new(
            "会话组 1",
            "project",
            "workspace",
            members(&["a", "b", "c"]),
        );
        group
            .pane_layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "c",
                SplitDirection::Vertical,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("split should succeed");
        assert_eq!(group.pane_layout.tree.pane_count(), 2);

        assert!(
            group
                .pane_layout
                .tree
                .move_session_to_pane("c", SESSION_GROUP_MAIN_PANE_ID)
        );
        assert_eq!(group.pane_layout.tree.pane_count(), 1);
        assert_eq!(
            group.pane_layout.tree.ordered_session_ids(),
            members(&["a", "b", "c"])
        );
    }

    #[test]
    fn a_removed_member_disappears_from_the_layout() {
        let mut group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a", "b"]));
        group
            .pane_layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "b",
                SplitDirection::Horizontal,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("split should succeed");
        group.remove_members(&members(&["b"]));
        assert_eq!(group.pane_layout.tree.pane_count(), 1);
        assert_eq!(
            group.pane_layout.tree.ordered_session_ids(),
            members(&["a"])
        );
    }

    #[test]
    fn live_sessions_put_the_focused_pane_first_and_stay_bounded() {
        let mut group = SessionGroupUiState::new(
            "会话组 1",
            "project",
            "workspace",
            members(&["a", "b", "c", "d", "e", "f", "g", "h"]),
        );
        for (index, session) in ["b", "c", "d", "e", "f", "g", "h"].iter().enumerate() {
            let pane_id = group.pane_layout.tree.first_pane_id().expect("a pane");
            if group
                .pane_layout
                .tree
                .split_with_session(
                    &pane_id,
                    session,
                    SplitDirection::Horizontal,
                    format!("pane-{index}"),
                    format!("split-{index}"),
                    SessionGroupSplitPosition::After,
                )
                .is_none()
            {
                break;
            }
        }
        assert!(group.pane_layout.tree.pane_count() > SESSION_GROUP_LIVE_PANE_LIMIT);
        let live = group.live_session_ids();
        assert_eq!(live.len(), SESSION_GROUP_LIVE_PANE_LIMIT);
        assert_eq!(live.first().map(String::as_str), Some("a"));
    }

    /// A painted pane keeps its conversation when another pane takes the
    /// keyboard.
    ///
    /// The live budget orders what an automatic presentation asks for; it must
    /// not decide what a hand-split workspace paints. Eight panes all paint,
    /// so the painted set is every one of them, in pane order, and moving the
    /// keyboard between panes leaves it exactly as it was. A maximized
    /// workspace paints one pane, and only that pane's session stays live.
    #[test]
    fn painted_sessions_cover_every_pane_no_matter_where_focus_is() {
        let mut group = SessionGroupUiState::new(
            "会话组 1",
            "project",
            "workspace",
            members(&["a", "b", "c", "d", "e", "f", "g", "h"]),
        );
        for (index, session) in ["b", "c", "d", "e", "f", "g", "h"].iter().enumerate() {
            let pane_id = group.pane_layout.tree.first_pane_id().expect("a pane");
            if group
                .pane_layout
                .tree
                .split_with_session(
                    &pane_id,
                    session,
                    SplitDirection::Horizontal,
                    format!("pane-{index}"),
                    format!("split-{index}"),
                    SessionGroupSplitPosition::After,
                )
                .is_none()
            {
                break;
            }
        }
        assert_eq!(group.pane_layout.tree.pane_count(), group.member_count());
        let painted = |group: &SessionGroupUiState| {
            group
                .painted_session_ids()
                .into_iter()
                .collect::<BTreeSet<_>>()
        };
        let every_member = members(&["a", "b", "c", "d", "e", "f", "g", "h"])
            .into_iter()
            .collect::<BTreeSet<_>>();
        assert_eq!(painted(&group), every_member);
        // Focus is the keyboard, not visibility: every pane that is painted
        // stays painted after the keyboard moves to the last one.
        assert!(group.focus_pane("pane-6"));
        assert_eq!(painted(&group), every_member);
        assert_eq!(group.focused_session_id().as_deref(), Some("h"));
        // The maximized workspace paints one pane, so its set narrows to it.
        assert!(group.toggle_maximized_pane("pane-2"));
        assert_eq!(group.painted_session_ids(), members(&["d"]));
    }

    #[test]
    fn maximized_pane_narrows_the_live_set() {
        let mut group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a", "b"]));
        group
            .pane_layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "b",
                SplitDirection::Horizontal,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("split should succeed");
        assert!(group.toggle_maximized_pane("pane-2"));
        assert_eq!(
            group.pane_layout.maximized_pane_id.as_deref(),
            Some("pane-2")
        );
        assert_eq!(group.pane_layout.focused_pane_id, "pane-2");
        assert_eq!(group.live_session_ids(), members(&["b"]));
        assert!(group.toggle_maximized_pane("pane-2"));
        assert_eq!(group.pane_layout.maximized_pane_id, None);
    }

    #[test]
    fn merging_panes_restores_one_pane_with_every_member() {
        let mut group = SessionGroupUiState::new(
            "会话组 1",
            "project",
            "workspace",
            members(&["a", "b", "c"]),
        );
        group
            .pane_layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "c",
                SplitDirection::Horizontal,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("split should succeed");
        assert!(group.merge_panes());
        assert_eq!(group.pane_layout.tree.pane_count(), 1);
        assert_eq!(
            group.pane_layout.tree.ordered_session_ids(),
            members(&["a", "b", "c"])
        );
        assert!(!group.merge_panes());
    }

    #[test]
    fn normalize_drops_duplicate_and_unknown_sessions() {
        let mut group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a", "b"]));
        group.member_session_ids = members(&["a", "a", "b", "a"]);
        group.normalize();
        assert_eq!(group.member_session_ids, members(&["a", "b"]));
    }

    #[test]
    fn normalize_repairs_a_layout_that_lost_its_members() {
        let mut group =
            SessionGroupUiState::new("会话组 1", "project", "workspace", members(&["a", "b"]));
        // A hand-edited document that places an unknown session in the pane.
        group.pane_layout.tree = PaneTree::Pane {
            pane: Pane {
                id: "stale-pane".to_string(),
                session_ids: members(&["ghost"]),
                active_session_id: Some("ghost".to_string()),
            },
        };
        group.pane_layout.focused_pane_id = "missing-pane".to_string();
        group.pane_layout.maximized_pane_id = Some("missing-pane".to_string());
        group.normalize();
        assert_eq!(
            group.pane_layout.tree.ordered_session_ids(),
            members(&["a", "b"])
        );
        assert!(
            group
                .pane_layout
                .tree
                .contains_pane(&group.pane_layout.focused_pane_id)
        );
        assert_eq!(group.pane_layout.maximized_pane_id, None);
    }

    #[test]
    fn normalize_bounds_the_group_name() {
        let mut group = SessionGroupUiState::new("", "project", "workspace", members(&["a"]));
        assert_eq!(group.name, "Session group");
        let long = "x".repeat(SESSION_GROUP_NAME_MAX_CHARS + 1);
        group.name = long;
        group.normalize();
        assert_eq!(group.name, "Session group");
    }

    #[test]
    fn next_available_group_name_skips_taken_ordinals() {
        assert_eq!(
            next_available_group_name(std::iter::empty(), "会话组"),
            "会话组 1"
        );
        assert_eq!(
            next_available_group_name(["会话组 1", "会话组 2"], "会话组"),
            "会话组 3"
        );
        // Matching is case-insensitive so "Session group 1" blocks a duplicate.
        assert_eq!(
            next_available_group_name(["session group 1"], "Session group"),
            "Session group 2"
        );
    }

    #[test]
    fn ordered_groups_puts_pinned_groups_first_then_the_saved_order() {
        let mut first = SessionGroupUiState::new("A", "p", "w", members(&["a"]));
        let second = SessionGroupUiState::new("B", "p", "w", members(&["b"]));
        let third = SessionGroupUiState::new("C", "p", "w", members(&["c"]));
        first.pinned = true;
        let groups = BTreeMap::from([
            ("g1".to_string(), first),
            ("g2".to_string(), second),
            ("g3".to_string(), third),
        ]);
        let ordered = ordered_groups(groups.iter(), &["g2".to_string(), "g3".to_string()]);
        assert_eq!(
            ordered
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            vec!["g1", "g2", "g3"]
        );
    }

    #[test]
    fn split_sizes_are_normalized_into_a_usable_share() {
        let mut layout = PaneTree::Split {
            id: "split-1".to_string(),
            direction: SplitDirection::Horizontal,
            children: vec![PaneTree::pane("pane-1"), PaneTree::pane("pane-2")],
            sizes: vec![0, 0],
        };
        layout.normalize_sizes();
        let PaneTree::Split { sizes, .. } = &layout else {
            panic!("layout should stay a split");
        };
        assert_eq!(sizes.len(), 2);
        assert_eq!(
            sizes.iter().map(|size| u32::from(*size)).sum::<u32>(),
            SESSION_GROUP_SPLIT_SCALE
        );
        assert!((split_share(sizes[0]) - 0.5).abs() < 0.01);
    }

    #[test]
    fn a_lopsided_split_is_clamped_but_still_sums_to_the_scale() {
        let mut layout = PaneTree::Split {
            id: "split-1".to_string(),
            direction: SplitDirection::Vertical,
            children: vec![
                PaneTree::pane("pane-1"),
                PaneTree::pane("pane-2"),
                PaneTree::pane("pane-3"),
            ],
            sizes: vec![980, 10, 10],
        };
        layout.normalize_sizes();
        let PaneTree::Split { sizes, .. } = &layout else {
            panic!("layout should stay a split");
        };
        assert_eq!(
            sizes.iter().map(|size| u32::from(*size)).sum::<u32>(),
            SESSION_GROUP_SPLIT_SCALE
        );
        assert!(sizes.iter().all(|size| *size >= 50));
    }

    #[test]
    fn reordering_within_a_pane_places_the_session_next_to_its_anchor() {
        let mut group = SessionGroupUiState::new(
            "会话组 1",
            "project",
            "workspace",
            members(&["a", "b", "c"]),
        );
        assert!(group.pane_layout.tree.reorder_pane_session(
            SESSION_GROUP_MAIN_PANE_ID,
            "c",
            "a",
            false
        ));
        assert_eq!(
            group
                .pane_layout
                .tree
                .find_pane(SESSION_GROUP_MAIN_PANE_ID)
                .map(|pane| pane.session_ids.clone()),
            Some(members(&["c", "a", "b"]))
        );
        assert!(!group.pane_layout.tree.reorder_pane_session(
            SESSION_GROUP_MAIN_PANE_ID,
            "c",
            "c",
            false
        ));
    }

    fn preset_group(members: &[&str]) -> SessionGroupUiState {
        SessionGroupUiState::new(
            "Team",
            "project",
            "workspace",
            members.iter().map(|id| (*id).to_string()).collect(),
        )
    }

    #[test]
    fn a_single_preset_keeps_every_member_as_a_tab() {
        let mut group = preset_group(&["lead", "worker-a", "worker-b"]);
        let applied =
            group.apply_layout_preset(SessionGroupLayoutPreset::Single, Some("lead"), None);
        assert_eq!(group.pane_layout.tree.pane_count(), 1);
        assert_eq!(
            group.pane_layout.tree.ordered_session_ids(),
            vec!["lead", "worker-a", "worker-b"]
        );
        assert_eq!(applied.visible_session_refs.len(), 1);
        assert_eq!(applied.tabbed_session_refs.len(), 2);
        assert_eq!(applied.preset, SessionGroupLayoutPreset::Single);
    }

    #[test]
    fn lead_and_workers_keeps_the_lead_in_its_own_column() {
        let mut group = preset_group(&["worker-a", "lead", "worker-b"]);
        let applied =
            group.apply_layout_preset(SessionGroupLayoutPreset::LeadAndWorkers, Some("lead"), None);
        assert_eq!(group.pane_layout.tree.pane_count(), 3);
        let lead_pane = group
            .pane_layout
            .tree
            .pane_containing_session("lead")
            .expect("the lead keeps a pane of its own");
        assert_eq!(
            group
                .pane_layout
                .tree
                .find_pane(&lead_pane)
                .map(|pane| pane.session_ids.clone()),
            Some(vec!["lead".to_string()])
        );
        assert_eq!(applied.visible_session_refs.len(), 3);
    }

    #[test]
    fn sessions_beyond_the_live_budget_become_tabs_instead_of_disappearing() {
        let members = ["a", "b", "c", "d", "e", "f"];
        let mut group = preset_group(&members);
        let applied =
            group.apply_layout_preset(SessionGroupLayoutPreset::Columns, Some("a"), Some(2));
        assert_eq!(applied.visible_session_refs.len(), 2);
        assert_eq!(applied.tabbed_session_refs.len(), 4);
        // Every member is still reachable: overflow lands as tabs, not in a
        // pane list that silently dropped it.
        let placed = group.pane_layout.tree.ordered_session_ids();
        for member in members {
            assert!(placed.contains(&member.to_string()), "{member} was dropped");
        }
        assert!(group.pane_layout.tree.pane_count() <= 2);
    }

    #[test]
    fn a_grid_preset_stays_within_the_pane_limit() {
        let mut group = preset_group(&["a", "b", "c", "d", "e", "f", "g", "h"]);
        let applied = group.apply_layout_preset(SessionGroupLayoutPreset::Grid, None, Some(4));
        assert!(group.pane_layout.tree.pane_count() <= 4);
        assert_eq!(applied.live_panes, group.pane_layout.tree.pane_count());
        assert!(!applied.visible_session_refs.is_empty());
    }

    #[test]
    fn applying_a_preset_clears_a_maximized_pane_and_focuses_a_live_one() {
        let mut group = preset_group(&["a", "b", "c"]);
        group.pane_layout.maximized_pane_id = Some(SESSION_GROUP_MAIN_PANE_ID.to_string());
        group.apply_layout_preset(SessionGroupLayoutPreset::Columns, Some("a"), None);
        assert!(group.pane_layout.maximized_pane_id.is_none());
        assert!(
            group
                .pane_layout
                .tree
                .contains_pane(&group.pane_layout.focused_pane_id)
        );
    }

    #[test]
    fn an_empty_group_keeps_a_single_pane() {
        let mut group = preset_group(&[]);
        let applied =
            group.apply_layout_preset(SessionGroupLayoutPreset::LeadAndWorkers, None, None);
        assert_eq!(group.pane_layout.tree.pane_count(), 1);
        assert!(applied.visible_session_refs.is_empty());
        assert_eq!(applied.live_panes, 0);
    }

    fn automatic_intent() -> SessionGroupLayoutIntent {
        SessionGroupLayoutIntent {
            preset: SessionGroupLayoutPreset::LeadAndWorkers,
            lead_session_ref: None,
            preferred_live_panes: Some(4),
        }
    }

    #[test]
    fn observed_layout_counts_only_live_panes_and_keeps_all_other_members_reachable() {
        let mut group = preset_group(&["a", "b", "c", "d", "e", "f", "g", "h"]);
        group.pane_layout.tree = split(
            "eight-panes",
            SplitDirection::Horizontal,
            group
                .member_session_ids
                .iter()
                .enumerate()
                .map(|(index, id)| PaneTree::Pane {
                    pane: pane_with(&pane_id(index), std::slice::from_ref(id)),
                })
                .collect(),
        );
        group.pane_layout.focused_pane_id = pane_id(7);
        let observed = group.observed_layout();
        assert_eq!(observed.live_panes, 4);
        assert_eq!(
            observed
                .visible_session_refs
                .iter()
                .map(|reference| reference.id.as_str())
                .collect::<Vec<_>>(),
            ["h", "a", "b", "c"]
        );
        assert_eq!(observed.tabbed_session_refs.len(), 4);
        group.pane_layout.maximized_pane_id = Some(pane_id(7));
        let observed = group.observed_layout();
        assert_eq!(observed.live_panes, 1);
        assert_eq!(observed.visible_session_refs[0].id, "h");
        assert_eq!(observed.tabbed_session_refs.len(), 7);
    }

    #[test]
    fn automatic_team_layout_adapts_to_width_without_losing_the_selected_tab() {
        let mut group = preset_group(&["lead", "a", "b"]);
        assert_eq!(
            group.set_automatic_layout(automatic_intent(), 80.0).preset,
            SessionGroupLayoutPreset::Columns
        );
        assert_eq!(group.pane_layout.tree.pane_count(), 3);
        assert!(group.adapt_layout_to_width(44.0));
        assert_eq!(
            group.observed_layout().preset,
            SessionGroupLayoutPreset::Tabs
        );
        assert_eq!(group.live_session_ids(), ["lead"]);
        assert!(
            group
                .pane_layout
                .tree
                .focus_session(SESSION_GROUP_MAIN_PANE_ID, "b")
        );
        assert!(!group.adapt_layout_to_width(45.0));
        assert_eq!(group.live_session_ids(), ["b"]);
        assert!(group.adapt_layout_to_width(80.0));
        assert_eq!(group.focused_session_id().as_deref(), Some("b"));
        group.add_members(&["c".into()]);
        assert!(group.adapt_layout_to_width(80.0));
        assert_eq!(
            group.observed_layout().preset,
            SessionGroupLayoutPreset::Grid
        );
        assert_eq!(group.live_session_ids().len(), 4);
        assert_eq!(group.focused_session_id().as_deref(), Some("b"));
    }

    #[test]
    fn automatic_layout_restores_the_selected_tab_and_manual_layout_stays_owned_by_the_user() {
        let mut group = preset_group(&["lead", "a", "b", "c"]);
        group.set_automatic_layout(automatic_intent(), 40.0);
        group
            .pane_layout
            .tree
            .focus_session(SESSION_GROUP_MAIN_PANE_ID, "c");
        let mut restored: SessionGroupUiState =
            serde_json::from_str(&serde_json::to_string(&group).unwrap()).unwrap();
        restored.normalize();
        assert!(!restored.needs_layout_adaptation(41.0));
        assert!(!restored.adapt_layout_to_width(41.0));
        assert_eq!(restored.live_session_ids(), ["c"]);
        restored.disable_automatic_layout();
        let manual = restored.pane_layout.tree.clone();
        assert!(!restored.adapt_layout_to_width(100.0));
        assert_eq!(restored.pane_layout.tree, manual);
    }

    #[test]
    fn review_ready_confirmed_failure_and_cancellation_are_distinct_team_counts() {
        use vibex_core::{
            AgentSessionState, DelegationCompletionPolicy, DelegationTaskPhase, SessionTreeNode,
        };
        let mut node = SessionTreeNode {
            session_ref: VibexUseRef::session(&vibex_core::VibexSessionId::new()),
            parent_session_ref: None,
            title: "Worker".into(),
            agent_id: None,
            agent_label: None,
            task_ref: None,
            task_title: None,
            task_phase: None,
            completion_policy: Some(DelegationCompletionPolicy::OwnerReview),
            child_count: 0,
            has_more_children: false,
            blocked_on: None,
            active_descendants: 0,
            blocked_descendants: 0,
            current_task_ref: None,
            updated_at_ms: 0,
        };
        let mut status = SessionGroupTeamStatus::default();
        for phase in [
            DelegationTaskPhase::AwaitingReview,
            DelegationTaskPhase::Completed,
            DelegationTaskPhase::Failed,
            DelegationTaskPhase::Cancelled,
        ] {
            node.task_phase = Some(phase);
            status.record(Some(&node), AgentSessionState::Idle);
        }
        node.task_phase = Some(DelegationTaskPhase::Completed);
        node.completion_policy = Some(DelegationCompletionPolicy::SingleTurnLegacy);
        status.record(Some(&node), AgentSessionState::Idle);
        status.record(None, AgentSessionState::Running);
        status.record(None, AgentSessionState::NeedsInput);
        assert_eq!(
            (
                status.review,
                status.results_ready,
                status.completed,
                status.failed,
                status.cancelled,
                status.running,
                status.waiting
            ),
            (1, 1, 1, 1, 1, 1, 1)
        );
    }

    // -- PaneLayout ---------------------------------------------------------

    #[test]
    fn a_group_document_round_trips_byte_for_byte() {
        let group: SessionGroupUiState =
            serde_json::from_str(SESSION_GROUP_DOCUMENT_FIXTURE).unwrap();
        assert_eq!(group.pane_layout.focused_pane_id, "pane-2");
        assert_eq!(
            group.pane_layout.maximized_pane_id.as_deref(),
            Some("pane-2")
        );
        assert_eq!(group.pane_layout.tree.pane_count(), 2);
        assert_eq!(
            serde_json::to_string(&group).unwrap(),
            SESSION_GROUP_DOCUMENT_FIXTURE
        );
        // Normalizing an already-normal group changes nothing either.
        let mut normalized = group.clone();
        normalized.normalize();
        assert_eq!(normalized, group);

        // The keys `skip_serializing_if` omits stay omitted.
        let plain = SessionGroupUiState::new("Plain", "project-a", "workspace-a", members(&["a"]));
        assert_eq!(
            serde_json::to_string(&plain).unwrap(),
            r#"{"name":"Plain","projectId":"project-a","workspaceId":"workspace-a","memberSessionIds":["a"],"layout":{"kind":"pane","pane":{"id":"session-group-pane-main","sessionIds":["a"],"activeSessionId":"a"}},"focusedPaneId":"session-group-pane-main"}"#
        );
    }

    #[test]
    fn a_group_document_without_layout_keys_takes_the_old_defaults() {
        let legacy: SessionGroupUiState = serde_json::from_str(
            r#"{"name":"Legacy","projectId":"p","workspaceId":"w","memberSessionIds":["a","b"]}"#,
        )
        .unwrap();
        assert_eq!(legacy.pane_layout.tree, PaneTree::default());
        assert_eq!(legacy.pane_layout.focused_pane_id, "");
        assert_eq!(legacy.pane_layout.maximized_pane_id, None);
        assert_eq!(
            serde_json::to_string(&legacy).unwrap(),
            r#"{"name":"Legacy","projectId":"p","workspaceId":"w","memberSessionIds":["a","b"],"layout":{"kind":"pane","pane":{"id":"session-group-pane-main","sessionIds":[],"activeSessionId":null}},"focusedPaneId":""}"#
        );
    }

    #[test]
    fn a_pane_layout_serializes_with_the_group_keys() {
        let layout = PaneLayout::single_pane("p", &members(&["a"]));
        assert_eq!(
            serde_json::to_string(&layout).unwrap(),
            r#"{"layout":{"kind":"pane","pane":{"id":"p","sessionIds":["a"],"activeSessionId":"a"}},"focusedPaneId":"p"}"#
        );
        let back: PaneLayout =
            serde_json::from_str(&serde_json::to_string(&layout).unwrap()).unwrap();
        assert_eq!(back, layout);
    }

    fn known(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| (*id).to_string()).collect()
    }

    /// Two panes side by side: `a`, `b` in the main pane, `c` in `pane-2`.
    fn split_layout() -> PaneLayout {
        let mut layout =
            PaneLayout::single_pane(SESSION_GROUP_MAIN_PANE_ID, &members(&["a", "b", "c"]));
        layout
            .tree
            .split_with_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "c",
                SplitDirection::Horizontal,
                "pane-2",
                "split-1",
                SessionGroupSplitPosition::After,
            )
            .expect("split should succeed");
        layout
    }

    #[test]
    fn a_pane_layout_splits_and_moves_sessions_without_a_group() {
        let mut layout = split_layout();
        assert_eq!(layout.tree.pane_count(), 2);
        assert_eq!(
            layout.tree.pane_containing_session("c").as_deref(),
            Some("pane-2")
        );

        assert!(layout.tree.move_session_to_pane("b", "pane-2"));
        assert_eq!(
            layout.tree.pane_containing_session("b").as_deref(),
            Some("pane-2")
        );
        assert_eq!(
            layout
                .tree
                .find_pane("pane-2")
                .and_then(|pane| pane.active_session_id.as_deref()),
            Some("b")
        );
        // Moving the main pane's last session prunes the pane and collapses
        // the split; focus follows to a pane that still exists.
        assert!(layout.tree.move_session_to_pane("a", "pane-2"));
        assert_eq!(layout.tree.pane_ids(), ["pane-2"]);
        layout.normalize_free(&known(&["a", "b", "c"]));
        assert_eq!(layout.focused_pane_id, "pane-2");
    }

    #[test]
    fn painted_sessions_follow_the_pane_layout_and_its_maximized_pane() {
        let mut layout = split_layout();
        assert_eq!(layout.painted_session_ids(), ["a", "c"]);
        assert!(layout.focus_pane("pane-2"));
        assert!(!layout.focus_pane("pane-2"));
        assert!(!layout.focus_pane("missing"));
        // Focus does not decide what is painted.
        assert_eq!(layout.painted_session_ids(), ["a", "c"]);
        assert_eq!(layout.focused_session_id().as_deref(), Some("c"));
        assert_eq!(layout.live_session_ids(), ["c", "a"]);

        assert!(layout.toggle_maximized_pane(SESSION_GROUP_MAIN_PANE_ID));
        assert_eq!(layout.focused_pane_id, SESSION_GROUP_MAIN_PANE_ID);
        assert_eq!(layout.painted_session_ids(), ["a"]);
        assert!(layout.toggle_maximized_pane(SESSION_GROUP_MAIN_PANE_ID));
        assert_eq!(layout.painted_session_ids(), ["a", "c"]);
        assert!(!layout.toggle_maximized_pane("missing"));
    }

    #[test]
    fn merging_a_pane_layout_collapses_to_the_given_sessions() {
        let mut layout = split_layout();
        layout.toggle_maximized_pane("pane-2");
        let showing = layout.tree.ordered_session_ids();
        assert!(layout.merge_panes(&showing));
        assert_eq!(layout.tree.pane_ids(), [SESSION_GROUP_MAIN_PANE_ID]);
        assert_eq!(layout.tree.ordered_session_ids(), members(&["a", "b", "c"]));
        assert_eq!(layout.focused_pane_id, SESSION_GROUP_MAIN_PANE_ID);
        assert_eq!(layout.maximized_pane_id, None);
        assert!(!layout.merge_panes(&showing));
    }

    #[test]
    fn normalize_free_drops_unknown_sessions_and_prunes_panes_they_emptied() {
        let mut layout = split_layout();
        layout.toggle_maximized_pane("pane-2");
        // `c` was deleted: its pane is pruned, the split collapses, and the
        // maximize and focus that pointed at it are repaired.
        layout.normalize_free(&known(&["a", "b"]));
        assert_eq!(layout.tree.pane_ids(), [SESSION_GROUP_MAIN_PANE_ID]);
        assert_eq!(layout.tree.ordered_session_ids(), members(&["a", "b"]));
        assert_eq!(layout.focused_pane_id, SESSION_GROUP_MAIN_PANE_ID);
        assert_eq!(layout.maximized_pane_id, None);

        // Nothing is added: a known session the layout never held stays out.
        layout.normalize_free(&known(&["a", "b", "z"]));
        assert_eq!(layout.tree.ordered_session_ids(), members(&["a", "b"]));

        // An active tab that vanished hands over to the pane's first tab.
        layout.normalize_free(&known(&["b"]));
        assert_eq!(layout.focused_session_id().as_deref(), Some("b"));

        // Losing every session still leaves one (empty) pane.
        layout.normalize_free(&BTreeSet::new());
        assert_eq!(layout.tree.pane_count(), 1);
        assert!(layout.painted_session_ids().is_empty());
    }

    #[test]
    fn normalize_free_keeps_a_session_in_one_pane_only() {
        let mut layout = split_layout();
        if let Some(pane) = layout.tree.find_pane_mut("pane-2") {
            pane.session_ids.push("a".to_string());
        }
        layout.normalize_free(&known(&["a", "b", "c"]));
        assert_eq!(layout.tree.ordered_session_ids(), members(&["a", "b", "c"]));
        assert_eq!(
            layout.tree.pane_containing_session("a").as_deref(),
            Some(SESSION_GROUP_MAIN_PANE_ID)
        );
    }

    #[test]
    fn normalize_free_keeps_panes_the_reader_opened_at_any_depth() {
        let mut layout = split_layout();
        layout
            .tree
            .split_open_pane(
                "pane-2",
                SplitDirection::Vertical,
                "pane-3",
                "split-2",
                SessionGroupSplitPosition::After,
            )
            .expect("an empty pane should open");
        layout.focus_pane("pane-3");
        layout.normalize_free(&known(&["a", "b", "c"]));
        assert_eq!(
            layout.tree.pane_ids(),
            [SESSION_GROUP_MAIN_PANE_ID, "pane-2", "pane-3"]
        );
        assert_eq!(layout.focused_pane_id, "pane-3");
        assert_eq!(layout.focused_session_id(), None);

        // `pane-2` *became* empty, so it goes; the opened `pane-3` stays.
        layout.normalize_free(&known(&["a", "b"]));
        assert_eq!(
            layout.tree.pane_ids(),
            [SESSION_GROUP_MAIN_PANE_ID, "pane-3"]
        );
        assert_eq!(layout.focused_pane_id, "pane-3");
    }

    #[test]
    fn a_session_new_to_a_layout_splits_into_its_own_pane() {
        let mut layout = PaneLayout::single_pane(SESSION_GROUP_MAIN_PANE_ID, &members(&["a"]));
        let new_pane = layout
            .split_with_new_session(
                SESSION_GROUP_MAIN_PANE_ID,
                "z",
                SplitDirection::Vertical,
                "pane-2",
                "split-1",
            )
            .expect("a new session should split");
        assert_eq!(new_pane, "pane-2");
        assert_eq!(
            layout.tree.pane_ids(),
            [SESSION_GROUP_MAIN_PANE_ID, "pane-2"]
        );
        assert_eq!(layout.painted_session_ids(), ["a", "z"]);
        assert_eq!(layout.focused_session_id().as_deref(), Some("z"));
        assert!(matches!(
            layout.tree,
            PaneTree::Split {
                direction: SplitDirection::Vertical,
                ..
            }
        ));

        // A session the layout already holds moves instead of duplicating.
        layout
            .split_with_new_session(
                "pane-2",
                "a",
                SplitDirection::Horizontal,
                "pane-3",
                "split-2",
            )
            .expect("an existing session should split");
        assert_eq!(layout.tree.ordered_session_ids(), members(&["z", "a"]));
    }

    #[test]
    fn a_full_layout_refuses_a_split_without_taking_the_session() {
        let mut layout = PaneLayout::single_pane(SESSION_GROUP_MAIN_PANE_ID, &members(&["s0"]));
        for index in 1..SESSION_GROUP_PANE_LIMIT {
            layout
                .split_with_new_session(
                    SESSION_GROUP_MAIN_PANE_ID,
                    &format!("s{index}"),
                    SplitDirection::Horizontal,
                    format!("pane-{index}"),
                    format!("split-{index}"),
                )
                .expect("the layout should split up to the limit");
        }
        assert_eq!(layout.tree.pane_count(), SESSION_GROUP_PANE_LIMIT);
        let before = layout.clone();
        assert!(
            layout
                .split_with_new_session(
                    SESSION_GROUP_MAIN_PANE_ID,
                    "extra",
                    SplitDirection::Horizontal,
                    "pane-extra",
                    "split-extra",
                )
                .is_none()
        );
        assert_eq!(layout, before);
    }

    #[test]
    fn adding_a_session_to_a_pane_moves_or_joins_it_as_the_active_tab() {
        let mut layout = split_layout();
        assert!(layout.add_session_to_pane("pane-2", "z"));
        assert_eq!(
            layout
                .tree
                .find_pane("pane-2")
                .map(|pane| pane.session_ids.clone()),
            Some(members(&["c", "z"]))
        );
        assert_eq!(layout.focused_session_id().as_deref(), Some("z"));
        assert!(layout.add_session_to_pane(SESSION_GROUP_MAIN_PANE_ID, "c"));
        assert_eq!(
            layout.tree.pane_containing_session("c").as_deref(),
            Some(SESSION_GROUP_MAIN_PANE_ID)
        );
        assert!(!layout.add_session_to_pane("missing", "q"));
    }

    #[test]
    fn closing_a_pane_drops_its_sessions_and_keeps_opened_empty_panes() {
        let mut layout = split_layout();
        layout
            .tree
            .split_open_pane(
                "pane-2",
                SplitDirection::Vertical,
                "pane-3",
                "split-2",
                SessionGroupSplitPosition::After,
            )
            .expect("an empty pane should open");
        layout.focus_pane("pane-2");
        assert_eq!(layout.close_pane("pane-2"), Some(members(&["c"])));
        assert_eq!(
            layout.tree.pane_ids(),
            [SESSION_GROUP_MAIN_PANE_ID, "pane-3"]
        );
        assert_eq!(layout.focused_pane_id, SESSION_GROUP_MAIN_PANE_ID);
        assert_eq!(layout.tree.ordered_session_ids(), members(&["a", "b"]));

        assert_eq!(layout.close_pane("pane-3"), Some(Vec::new()));
        assert_eq!(layout.tree.pane_ids(), [SESSION_GROUP_MAIN_PANE_ID]);
        // The last pane stays.
        assert_eq!(layout.close_pane(SESSION_GROUP_MAIN_PANE_ID), None);
        assert_eq!(layout.close_pane("missing"), None);
    }

    #[test]
    fn removing_a_session_prunes_the_pane_it_emptied() {
        let mut layout = split_layout();
        assert!(layout.remove_session("c"));
        assert_eq!(layout.tree.pane_ids(), [SESSION_GROUP_MAIN_PANE_ID]);
        assert!(!layout.remove_session("c"));
        assert_eq!(layout.tree.ordered_session_ids(), members(&["a", "b"]));
    }

    #[test]
    fn a_layout_has_nothing_to_split_once_it_is_one_session_or_none() {
        // Two panes, or two tabs in one pane, still split something.
        assert!(!split_layout().has_nothing_to_split());
        let mut tabs = PaneLayout::single_pane(SESSION_GROUP_MAIN_PANE_ID, &members(&["a", "b"]));
        assert!(!tabs.has_nothing_to_split());
        assert!(tabs.remove_session("b"));
        assert!(tabs.has_nothing_to_split(), "one pane, one session");

        // Panes the reader opened empty survive the last session leaving, so
        // the layout keeps several panes but holds nothing to select.
        let mut layout = PaneLayout::single_pane(SESSION_GROUP_MAIN_PANE_ID, &members(&["a"]));
        for (from, pane, split) in [
            (SESSION_GROUP_MAIN_PANE_ID, "pane-2", "split-1"),
            ("pane-2", "pane-3", "split-2"),
        ] {
            layout
                .tree
                .split_open_pane(
                    from,
                    SplitDirection::Horizontal,
                    pane,
                    split,
                    SessionGroupSplitPosition::After,
                )
                .expect("an empty pane should open");
        }
        assert!(!layout.has_nothing_to_split(), "empty panes beside `a`");
        assert!(layout.remove_session("a"));
        assert_eq!(layout.tree.pane_ids(), ["pane-2", "pane-3"]);
        assert!(layout.tree.ordered_session_ids().is_empty());
        assert!(layout.has_nothing_to_split());
    }

    /// A flat split of `count` panes, pane `n` holding session `s{n}`, as a
    /// hand-edited document could describe it past the pane limit.
    fn flat_split(count: usize) -> PaneLayout {
        let children = (0..count)
            .map(|index| PaneTree::Pane {
                pane: pane_with(&format!("pane-{index}"), &[format!("s{index}")]),
            })
            .collect::<Vec<_>>();
        PaneLayout {
            tree: PaneTree::Split {
                id: "split-flat".into(),
                direction: SplitDirection::Horizontal,
                sizes: vec![1; count],
                children,
            },
            focused_pane_id: format!("pane-{}", count - 1),
            maximized_pane_id: None,
        }
    }

    #[test]
    fn a_persisted_layout_is_held_to_the_pane_limit() {
        let mut layout = flat_split(SESSION_GROUP_PANE_LIMIT + 2);
        layout.normalize_persisted();
        assert_eq!(layout.tree.pane_count(), SESSION_GROUP_PANE_LIMIT);
        // The trailing panes close, and their sessions leave with them.
        let kept = (0..SESSION_GROUP_PANE_LIMIT)
            .map(|index| format!("s{index}"))
            .collect::<Vec<_>>();
        assert_eq!(layout.tree.ordered_session_ids(), kept);
        assert!(layout.tree.contains_pane(&layout.focused_pane_id));

        // A layout already inside the limit is left as it was.
        let mut fitting = split_layout();
        let before = fitting.clone();
        fitting.normalize_persisted();
        assert_eq!(fitting, before);
    }

    #[test]
    fn a_persisted_layout_drops_unreadable_ids_and_repeated_sessions() {
        let mut layout = split_layout();
        let long = "x".repeat(300);
        layout.tree = PaneTree::Split {
            id: "split-1".into(),
            direction: SplitDirection::Horizontal,
            sizes: vec![500, 500],
            children: vec![
                PaneTree::Pane {
                    pane: pane_with(SESSION_GROUP_MAIN_PANE_ID, &members(&["a", "b"])),
                },
                PaneTree::Pane {
                    pane: pane_with("pane-2", &[long.clone(), "a".to_string()]),
                },
            ],
        };
        layout.maximized_pane_id = Some("pane-2".into());
        layout.normalize_persisted();
        // `pane-2` only held an unreadable id and a session listed earlier, so
        // it became empty here and is pruned with its maximization.
        assert_eq!(layout.tree.pane_ids(), [SESSION_GROUP_MAIN_PANE_ID]);
        assert_eq!(layout.tree.ordered_session_ids(), members(&["a", "b"]));
        assert_eq!(layout.maximized_pane_id, None);
    }

    #[test]
    fn a_persisted_layout_with_a_repeated_pane_id_collapses_to_one_pane() {
        let mut layout = flat_split(2);
        if let PaneTree::Split { children, .. } = &mut layout.tree {
            children[1] = PaneTree::Pane {
                pane: pane_with("pane-0", &members(&["s1"])),
            };
        }
        layout.normalize_persisted();
        assert_eq!(layout.tree.pane_ids(), [SESSION_GROUP_MAIN_PANE_ID]);
        assert_eq!(layout.tree.ordered_session_ids(), members(&["s0", "s1"]));
        assert_eq!(layout.focused_pane_id, SESSION_GROUP_MAIN_PANE_ID);
    }

    #[test]
    fn an_empty_pane_takes_its_draft_anchor_from_the_pane_beside_it() {
        let mut layout = split_layout();
        // A pane showing a session anchors on that session.
        assert_eq!(layout.draft_anchor_session("pane-2").as_deref(), Some("c"));
        assert_eq!(
            layout
                .draft_anchor_session(SESSION_GROUP_MAIN_PANE_ID)
                .as_deref(),
            Some("a")
        );
        // An empty pane opened after `pane-2` borrows the pane before it.
        layout
            .tree
            .split_open_pane(
                "pane-2",
                SplitDirection::Vertical,
                "pane-3",
                "split-2",
                SessionGroupSplitPosition::After,
            )
            .expect("an empty pane should open");
        assert_eq!(layout.draft_anchor_session("pane-3").as_deref(), Some("c"));
        // An empty first pane borrows the next pane that shows a session.
        let mut leading = PaneLayout::single_pane("pane-x", &members(&["q"]));
        leading
            .tree
            .split_open_pane(
                "pane-x",
                SplitDirection::Horizontal,
                "pane-y",
                "split-y",
                SessionGroupSplitPosition::Before,
            )
            .expect("an empty pane should open");
        assert_eq!(leading.tree.pane_ids(), ["pane-y", "pane-x"]);
        assert_eq!(leading.draft_anchor_session("pane-y").as_deref(), Some("q"));
        // Nothing to anchor on, and no such pane.
        assert!(layout.remove_session("a"));
        assert!(layout.remove_session("b"));
        assert!(layout.remove_session("c"));
        assert_eq!(layout.draft_anchor_session("pane-3"), None);
        assert_eq!(layout.draft_anchor_session("missing"), None);
    }

    #[test]
    fn group_pane_methods_delegate_to_the_pane_layout() {
        let mut group =
            SessionGroupUiState::new("g", "project", "workspace", members(&["a", "b", "c"]));
        group.pane_layout = split_layout();
        assert_eq!(
            group.painted_session_ids(),
            group.pane_layout.painted_session_ids()
        );
        assert!(group.focus_pane("pane-2"));
        assert_eq!(group.pane_layout.focused_pane_id, "pane-2");
        assert_eq!(group.focused_session_id().as_deref(), Some("c"));
        assert!(group.toggle_maximized_pane("pane-2"));
        assert_eq!(group.live_session_ids(), ["c"]);
        assert!(group.merge_panes());
        assert_eq!(
            group.pane_layout.tree.ordered_session_ids(),
            group.member_session_ids
        );
    }

    #[test]
    fn normalize_free_drops_emptied_nested_split_without_leaving_blank_void() {
        let leaf = |id: &str, sid: &str| PaneTree::Pane {
            pane: Pane {
                id: id.to_string(),
                session_ids: vec![sid.to_string()],
                active_session_id: Some(sid.to_string()),
            },
        };
        let mut layout = PaneLayout {
            tree: PaneTree::Split {
                id: "root".to_string(),
                direction: SplitDirection::Horizontal,
                children: vec![
                    PaneTree::Split {
                        id: "left".to_string(),
                        direction: SplitDirection::Vertical,
                        children: vec![leaf("p1", "s1"), leaf("p2", "s2")],
                        sizes: vec![500, 500],
                    },
                    PaneTree::Split {
                        id: "right".to_string(),
                        direction: SplitDirection::Vertical,
                        children: vec![leaf("p3", "s3"), leaf("p4", "s4")],
                        sizes: vec![500, 500],
                    },
                ],
                sizes: vec![500, 500],
            },
            focused_pane_id: "p3".to_string(),
            maximized_pane_id: None,
        };
        let known = ["s1", "s2"]
            .into_iter()
            .map(str::to_string)
            .collect::<BTreeSet<_>>();
        layout.normalize_free(&known);
        assert_eq!(layout.tree.pane_ids(), ["p1", "p2"]);
        assert_eq!(layout.focused_pane_id, "p1");
        assert!(matches!(
            layout.tree,
            PaneTree::Split {
                ref id,
                direction: SplitDirection::Vertical,
                ref children,
                ..
            } if id == "left" && children.len() == 2
        ));
    }

    #[test]
    fn reconcile_members_preserves_nested_empty_pane() {
        let leaf = |id: &str, sid: &str| PaneTree::Pane {
            pane: Pane {
                id: id.to_string(),
                session_ids: vec![sid.to_string()],
                active_session_id: Some(sid.to_string()),
            },
        };
        let mut group = SessionGroupUiState::new("g", "project", "workspace", members(&["a", "b"]));
        group.pane_layout = PaneLayout {
            tree: PaneTree::Split {
                id: "split-1".to_string(),
                direction: SplitDirection::Horizontal,
                children: vec![
                    leaf("main", "a"),
                    PaneTree::Split {
                        id: "split-2".to_string(),
                        direction: SplitDirection::Vertical,
                        children: vec![leaf("pane-2", "b"), PaneTree::pane("nested-empty")],
                        sizes: vec![500, 500],
                    },
                ],
                sizes: vec![500, 500],
            },
            focused_pane_id: "nested-empty".to_string(),
            maximized_pane_id: None,
        };
        group.add_members(&members(&["c"]));
        assert!(group.pane_layout.tree.contains_pane("nested-empty"));
    }
}
