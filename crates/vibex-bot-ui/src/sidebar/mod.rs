//! Left IM-first Bot & Group Room sidebar rendered in Native Shell (`nsh`).
//!
//! Modular layout:
//! - [`header`]: slim `Bots` title row (`Filter`, `Search`, `+ Create`), on-demand
//!   collapsible search bar with keyboard `↑`/`↓`/`Enter`/`Esc`, progressive top
//!   category pill switcher (`All` / `Bots` / `Groups` / `Cloud` / `Linked`), inline
//!   New Group bar, and Multi-select toolbar (mounted outside `scroll()` so
//!   search/category/menu toggles never unmount or reset scroll position).
//! - [`favorites`]: centered Favorites Showcase at the top of the scroll area.
//! - [`bot_row`]: dense 34px-avatar Bot & Room rows with relative timestamps,
//!   5-tier second-line status priority, clean status slots, and hover `+ New topic`.
//! - [`topics`]: Bot direct-topic sublist with leading house icon for Main topic,
//!   hover `⋯` menu, and automatic folding of inactive (> 24h) subtopics beyond 4.
//! - [`groups`]: custom Bot groups & multi-instance runtime section headers/banners.
//! - [`menus`]: independent floating overlays for Filter/Sort, `+ Create`, and Context menus.

mod bot_row;
mod favorites;
mod groups;
mod header;
mod hover_card;
mod menus;
mod topics;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    AgentSessionState, BotExpressionState, BotHomeSessionSummary, BotId, BotManagedSessionState,
    BotRoomRecord, BotStatusSnapshot, VibexSessionId,
};

use crate::{
    avatar::AvatarLiveClock,
    bridge::{
        BotRuntimeSectionSnapshot, BotSidebarMultiInstanceMode, BotSpaceBridge, BotSpaceCommand,
        BotSpaceLocale, BotSpaceSnapshot, OverlayDismissScope,
    },
    controls::{direct_topic_display_title, pill_button},
    icons,
    theme::{SpaceTheme, scale_alpha, with_alpha},
};

pub use crate::bridge::{BotSidebarSort, BotTopicSort};
pub use bot_row::{BotSecondLineTone, resolve_bot_second_line_summary};
pub use hover_card::clamp_hover_card_top;
pub(crate) use hover_card::render_sidebar_hover_overlay;
pub(crate) use menus::render_sidebar_overlays;
pub use topics::split_recent_and_older_subtopics;

const DRAG_ACTIVATION_PX: f32 = 6.0;
const AUTO_SHOW_SEARCH_THRESHOLD: usize = 6;
const AUTO_COLLAPSE_SECONDARY_THRESHOLD: usize = 6;

/// Top-level conversation category in the Bot left sidebar pill switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BotSidebarCategory {
    /// Unified overview across all available categories.
    #[default]
    All,
    /// Local Bots (custom groups and ungrouped direct Bots).
    Bots,
    /// Multi-Bot Group Rooms.
    Groups,
    /// Connected third-party Cloud Assistants.
    Cloud,
    /// Linked peer instances and their discoverable remote Bots.
    Linked,
}

impl BotSidebarCategory {
    pub fn label(self, locale: BotSpaceLocale) -> &'static str {
        match self {
            Self::All => locale.tr("All", "全部", "全部"),
            Self::Bots => locale.tr("Bots", "Bots", "Bots"),
            Self::Groups => locale.tr("Groups", "群聊", "群聊"),
            Self::Cloud => locale.tr("Cloud", "云端", "雲端"),
            Self::Linked => locale.tr("Linked", "互联", "互聯"),
        }
    }
}

/// Descriptor for one visible category pill in the sidebar top switcher,
/// carrying aggregated cross-tab attention and unread counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotSidebarCategoryTab {
    pub category: BotSidebarCategory,
    pub needs_attention: usize,
    pub unread_count: usize,
}

fn cloud_account_needs_attention(state: vibex_core::CloudAssistantConnectionState) -> bool {
    matches!(
        state,
        vibex_core::CloudAssistantConnectionState::SignedOut
            | vibex_core::CloudAssistantConnectionState::Unreachable
            | vibex_core::CloudAssistantConnectionState::DisabledByAdvisory
    )
}

fn cloud_bots_attention_count(snap: &BotSpaceSnapshot, cloud_bots: &[&BotStatusSnapshot]) -> usize {
    let needs_you: usize = cloud_bots.iter().map(|s| s.needs_you.len()).sum();
    let cloud_ids: HashSet<&BotId> = cloud_bots.iter().map(|s| &s.bot.id).collect();
    let conn_issues = snap
        .cloud_assistant_accounts
        .iter()
        .filter(|acc| {
            cloud_ids.contains(&acc.bot_id) && cloud_account_needs_attention(acc.connection_state)
        })
        .count();
    needs_you + conn_issues
}

/// Computes the ordered category pills to show in the Bot sidebar top switcher.
///
/// Follows zero-clutter progressive disclosure:
/// - Each concrete category (`Bots`, `Groups`, `Cloud`, `Linked`) is included
///   only when it has at least one item in the active sidebar scope.
/// - When fewer than 2 concrete categories are present, returns an empty `Vec`
///   so the category pill bar stays completely hidden.
pub fn compute_sidebar_category_tabs(snap: &BotSpaceSnapshot) -> Vec<BotSidebarCategoryTab> {
    if !snap.runtime_sections.is_empty() {
        match snap.multi_instance_mode {
            BotSidebarMultiInstanceMode::Grouped => {
                let mut has_local = false;
                let mut local_needs = 0usize;
                let mut local_unread = 0usize;
                let mut has_groups = false;
                let mut group_unread = 0usize;
                let mut has_cloud = false;
                let mut cloud_needs = 0usize;
                let mut cloud_unread = 0usize;

                for section in &snap.runtime_sections {
                    let statuses: &[BotStatusSnapshot] = if section.is_focal {
                        snap.statuses.as_slice()
                    } else {
                        section.statuses.as_slice()
                    };
                    let rooms: &[BotRoomRecord] = if section.is_focal {
                        snap.rooms.as_slice()
                    } else {
                        section.rooms.as_slice()
                    };
                    let online = section.is_focal || section.is_online;
                    let mut focal_cloud_refs = Vec::new();
                    for s in statuses {
                        if s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant {
                            has_cloud = true;
                            if section.is_focal {
                                focal_cloud_refs.push(s);
                            } else if online {
                                cloud_needs += s.needs_you.len();
                            }
                            if online {
                                cloud_unread += s.unread_count;
                            }
                        } else {
                            has_local = true;
                            if online {
                                local_needs += s.needs_you.len();
                                local_unread += s.unread_count;
                            }
                        }
                    }
                    if section.is_focal {
                        cloud_needs += cloud_bots_attention_count(snap, &focal_cloud_refs);
                    }
                    if !rooms.is_empty() {
                        has_groups = true;
                        if online {
                            let unread_map = if section.is_focal {
                                &snap.room_unread_counts
                            } else {
                                &section.room_unread_counts
                            };
                            for r in rooms {
                                group_unread += unread_map.get(&r.id).copied().unwrap_or(0);
                            }
                        }
                    }
                }

                let mut concrete = Vec::with_capacity(3);
                if has_local {
                    concrete.push(BotSidebarCategoryTab {
                        category: BotSidebarCategory::Bots,
                        needs_attention: local_needs,
                        unread_count: local_unread,
                    });
                }
                if has_groups {
                    concrete.push(BotSidebarCategoryTab {
                        category: BotSidebarCategory::Groups,
                        needs_attention: 0,
                        unread_count: group_unread,
                    });
                }
                if has_cloud {
                    concrete.push(BotSidebarCategoryTab {
                        category: BotSidebarCategory::Cloud,
                        needs_attention: cloud_needs,
                        unread_count: cloud_unread,
                    });
                }
                if concrete.len() < 2 {
                    return Vec::new();
                }
                let mut tabs = Vec::with_capacity(concrete.len() + 1);
                tabs.push(BotSidebarCategoryTab {
                    category: BotSidebarCategory::All,
                    needs_attention: 0,
                    unread_count: 0,
                });
                tabs.extend(concrete);
                return tabs;
            }
            BotSidebarMultiInstanceMode::Tabs => {
                if let Some(section) = snap.selected_runtime_section()
                    && !section.is_focal
                {
                    let mut local_bots = Vec::new();
                    let mut cloud_bots = Vec::new();
                    for s in &section.statuses {
                        if s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant {
                            cloud_bots.push(s);
                        } else {
                            local_bots.push(s);
                        }
                    }
                    let has_local = !local_bots.is_empty() || !section.custom_groups.is_empty();
                    let has_groups = !section.rooms.is_empty();
                    let has_cloud = !cloud_bots.is_empty();

                    let mut concrete = Vec::with_capacity(3);
                    if has_local {
                        concrete.push(BotSidebarCategoryTab {
                            category: BotSidebarCategory::Bots,
                            needs_attention: if section.is_online {
                                local_bots.iter().map(|s| s.needs_you.len()).sum()
                            } else {
                                0
                            },
                            unread_count: if section.is_online {
                                local_bots.iter().map(|s| s.unread_count).sum()
                            } else {
                                0
                            },
                        });
                    }
                    if has_groups {
                        concrete.push(BotSidebarCategoryTab {
                            category: BotSidebarCategory::Groups,
                            needs_attention: 0,
                            unread_count: if section.is_online {
                                section
                                    .rooms
                                    .iter()
                                    .map(|r| {
                                        section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
                                    })
                                    .sum()
                            } else {
                                0
                            },
                        });
                    }
                    if has_cloud {
                        concrete.push(BotSidebarCategoryTab {
                            category: BotSidebarCategory::Cloud,
                            needs_attention: if section.is_online {
                                cloud_bots.iter().map(|s| s.needs_you.len()).sum()
                            } else {
                                0
                            },
                            unread_count: if section.is_online {
                                cloud_bots.iter().map(|s| s.unread_count).sum()
                            } else {
                                0
                            },
                        });
                    }
                    if concrete.len() < 2 {
                        return Vec::new();
                    }
                    let mut tabs = Vec::with_capacity(concrete.len() + 1);
                    tabs.push(BotSidebarCategoryTab {
                        category: BotSidebarCategory::All,
                        needs_attention: 0,
                        unread_count: 0,
                    });
                    tabs.extend(concrete);
                    return tabs;
                }
            }
            BotSidebarMultiInstanceMode::Single => {}
        }
    }

    let mut local_bots = Vec::new();
    let mut cloud_bots = Vec::new();
    for s in &snap.statuses {
        if s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant {
            cloud_bots.push(s);
        } else {
            local_bots.push(s);
        }
    }
    let has_local = !local_bots.is_empty() || !snap.custom_groups.is_empty();
    let has_groups = !snap.rooms.is_empty();
    let has_cloud = !cloud_bots.is_empty();
    let has_linked = snap
        .peer_instances
        .iter()
        .any(|peer| peer.trust_tier == vibex_core::PeerTrustTier::RestrictedPeer);

    let mut concrete = Vec::with_capacity(4);
    if has_local {
        concrete.push(BotSidebarCategoryTab {
            category: BotSidebarCategory::Bots,
            needs_attention: local_bots.iter().map(|s| s.needs_you.len()).sum(),
            unread_count: local_bots.iter().map(|s| s.unread_count).sum(),
        });
    }
    if has_groups {
        concrete.push(BotSidebarCategoryTab {
            category: BotSidebarCategory::Groups,
            needs_attention: 0,
            unread_count: snap
                .rooms
                .iter()
                .map(|r| snap.room_unread_counts.get(&r.id).copied().unwrap_or(0))
                .sum(),
        });
    }
    if has_cloud {
        concrete.push(BotSidebarCategoryTab {
            category: BotSidebarCategory::Cloud,
            needs_attention: cloud_bots_attention_count(snap, &cloud_bots),
            unread_count: cloud_bots.iter().map(|s| s.unread_count).sum(),
        });
    }
    if has_linked {
        concrete.push(BotSidebarCategoryTab {
            category: BotSidebarCategory::Linked,
            needs_attention: 0,
            unread_count: 0,
        });
    }

    if concrete.len() < 2 {
        return Vec::new();
    }

    let mut tabs = Vec::with_capacity(concrete.len() + 1);
    tabs.push(BotSidebarCategoryTab {
        category: BotSidebarCategory::All,
        needs_attention: 0,
        unread_count: 0,
    });
    tabs.extend(concrete);
    tabs
}

/// Resolves the effective category given the currently available `tabs`,
/// falling back to [`BotSidebarCategory::All`] when `requested` is no longer present.
pub fn resolve_effective_category(
    requested: BotSidebarCategory,
    tabs: &[BotSidebarCategoryTab],
) -> BotSidebarCategory {
    if tabs.is_empty() || requested == BotSidebarCategory::All {
        return BotSidebarCategory::All;
    }
    if tabs.iter().any(|tab| tab.category == requested) {
        requested
    } else {
        BotSidebarCategory::All
    }
}

/// Resolves which sidebar category owns a concrete active conversation target.
pub fn category_for_view_target(
    target: &crate::bridge::BotSpaceViewTarget,
    snap: &BotSpaceSnapshot,
) -> Option<BotSidebarCategory> {
    match target {
        crate::bridge::BotSpaceViewTarget::Bot(bot_id) => {
            let is_cloud = snap.statuses.iter().any(|s| {
                &s.bot.id == bot_id
                    && s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant
            });
            Some(if is_cloud {
                BotSidebarCategory::Cloud
            } else {
                BotSidebarCategory::Bots
            })
        }
        crate::bridge::BotSpaceViewTarget::Room(_) => Some(BotSidebarCategory::Groups),
        crate::bridge::BotSpaceViewTarget::PeerBot { .. } => Some(BotSidebarCategory::Linked),
        crate::bridge::BotSpaceViewTarget::None
        | crate::bridge::BotSpaceViewTarget::NewGroup
        | crate::bridge::BotSpaceViewTarget::CreateBot
        | crate::bridge::BotSpaceViewTarget::MemoryDoc => None,
    }
}

/// Returns whether a Bot row belongs to the active sidebar category.
pub fn bot_matches_category(status: &BotStatusSnapshot, category: BotSidebarCategory) -> bool {
    let is_cloud = status.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant;
    match category {
        BotSidebarCategory::All => true,
        BotSidebarCategory::Bots => !is_cloud,
        BotSidebarCategory::Cloud => is_cloud,
        BotSidebarCategory::Groups | BotSidebarCategory::Linked => false,
    }
}

/// Filters and sorts restricted linked peers and their discoverable remote Bots
/// (online peers first, then alphabetically), applying search and status filters.
pub fn filter_linked_colleagues<'a>(
    snap: &'a BotSpaceSnapshot,
    query_raw: &str,
    hide_paused: bool,
    active_only: bool,
) -> Vec<(
    &'a vibex_core::PeerInstanceSummary,
    Vec<&'a vibex_core::DiscoverablePeerBotSummary>,
)> {
    let query = query_raw.trim().to_ascii_lowercase();
    let mut colleagues: Vec<&vibex_core::PeerInstanceSummary> = snap
        .peer_instances
        .iter()
        .filter(|peer| peer.trust_tier == vibex_core::PeerTrustTier::RestrictedPeer)
        .filter(|peer| !active_only || peer.online)
        .collect();
    colleagues.sort_by(|a, b| {
        b.online
            .cmp(&a.online)
            .then_with(|| {
                a.display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase())
            })
            .then_with(|| a.instance_id.cmp(&b.instance_id))
    });

    let mut out = Vec::with_capacity(colleagues.len());
    for peer in colleagues {
        let all_bots = snap
            .remote_peer_bots
            .get(&peer.instance_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let eligible_bots: Vec<&vibex_core::DiscoverablePeerBotSummary> = all_bots
            .iter()
            .filter(|rb| !hide_paused || !rb.paused)
            .collect();
        if query.is_empty() {
            out.push((peer, eligible_bots));
            continue;
        }
        let peer_name_hit = peer.display_name.to_ascii_lowercase().contains(&query);
        if peer_name_hit {
            out.push((peer, eligible_bots));
        } else {
            let matched_bots: Vec<&vibex_core::DiscoverablePeerBotSummary> = eligible_bots
                .into_iter()
                .filter(|rb| {
                    rb.name.to_ascii_lowercase().contains(&query)
                        || rb.description.to_ascii_lowercase().contains(&query)
                })
                .collect();
            if !matched_bots.is_empty() {
                out.push((peer, matched_bots));
            }
        }
    }
    out
}

/// Active pointer drag payload for moving or reordering one or more Bots.
#[derive(Debug, Clone, PartialEq)]
pub struct BotDragPayload {
    pub bot_ids: Vec<BotId>,
    pub label: String,
    pub start_x: f32,
    pub start_y: f32,
    pub has_grouped_bot: bool,
    pub is_cloud_assistant: bool,
}

/// Drop zone targeted during a Bot sidebar drag operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarDropTarget {
    Group(String),
    Ungrouped,
    /// Reorder before (`after == false`) or after (`after == true`) another Bot row.
    /// `assign_group == Some(Some(gid))` assigns dragged Bots to group `gid`;
    /// `Some(None)` removes them from any group; `None` preserves existing groups.
    BotRow {
        target_bot_id: BotId,
        after: bool,
        assign_group: Option<Option<String>>,
    },
}

/// Active pointer drag payload for reordering multi-instance runtime sections
/// in the grouped Bots sidebar.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeSectionDragPayload {
    pub runtime_id: String,
    pub label: String,
    pub is_local: bool,
    pub is_online: bool,
    pub start_x: f32,
    pub start_y: f32,
}

/// Drop slot targeted while dragging a multi-instance runtime section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSectionDropTarget {
    pub runtime_id: String,
    pub after: bool,
}

/// Target of a right-click / `⋯` context menu in the Bot sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarContextTarget {
    Bot(BotId),
    Topic {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    Room(String),
    Group(String),
    RuntimeSection(String),
    BlankArea,
}

/// Identifies the currently hovered row in the Bot sidebar so right-side hover
/// action buttons stay stably visible across live snapshot rebuilds of the
/// sidebar scroll body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarHoveredRow {
    Bot(BotId),
    MirroredBot {
        runtime_id: String,
        bot_id: BotId,
    },
    Topic {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    Group(String),
    RuntimeSection(String),
}

/// Floating context menu placement and confirmation state.
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarContextMenuState {
    pub target: SidebarContextTarget,
    pub x: f32,
    pub y: f32,
    pub delete_armed: bool,
}

/// Ordered target for keyboard search navigation (`↓` / `↑` / `Enter`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SidebarSearchHit {
    Bot {
        runtime_id: Option<String>,
        bot_id: BotId,
    },
    Room {
        runtime_id: Option<String>,
        room_id: String,
    },
    PeerBot {
        instance_id: String,
        bot_id: BotId,
    },
}

/// Persistent UI state owned by [`crate::BotSidebarRoot`] so search, filters,
/// sorting, drag-and-drop, context menus, multi-select, and inline
/// create/rename inputs stay intact across snapshot updates.
#[derive(Clone, Copy)]
pub struct BotSidebarSignals {
    pub search_query: Signal<String>,
    pub search_open: Signal<bool>,
    pub search_dismissed: Signal<bool>,
    pub search_focused: Signal<bool>,
    pub search_highlight_idx: Signal<usize>,
    /// Active top-level conversation category pill (`All`, `Bots`, `Groups`, `Cloud`, `Linked`).
    pub active_category: Signal<BotSidebarCategory>,
    pub hide_paused: Signal<bool>,
    pub active_only: Signal<bool>,
    pub filter_menu_open: Signal<bool>,
    pub create_menu_open: Signal<bool>,
    pub new_group_open: Signal<bool>,
    pub new_group_draft: Signal<String>,
    pub renaming_group_id: Signal<Option<String>>,
    pub renaming_group_draft: Signal<String>,
    pub renaming_bot_id: Signal<Option<BotId>>,
    pub renaming_bot_draft: Signal<String>,
    pub renaming_room_id: Signal<Option<String>>,
    pub renaming_room_draft: Signal<String>,
    pub renaming_topic: Signal<Option<(BotId, VibexSessionId)>>,
    pub renaming_topic_draft: Signal<String>,
    pub expanded_bots: Signal<HashSet<BotId>>,
    pub collapsed_bots: Signal<HashSet<BotId>>,
    pub expanded_archived_bots: Signal<HashSet<BotId>>,
    pub expanded_older_topics_bots: Signal<HashSet<BotId>>,
    pub multi_select_mode: Signal<bool>,
    pub selected_bot_ids: Signal<Vec<BotId>>,
    pub selection_anchor: Signal<Option<BotId>>,
    pub batch_group_picker_open: Signal<bool>,
    pub batch_delete_armed: Signal<bool>,
    pub drag_payload: Signal<Option<BotDragPayload>>,
    pub drag_active: Signal<bool>,
    pub drag_cursor: Signal<(f32, f32)>,
    pub drop_target: Signal<Option<SidebarDropTarget>>,
    pub runtime_drag_payload: Signal<Option<RuntimeSectionDragPayload>>,
    pub runtime_drag_active: Signal<bool>,
    pub runtime_drop_target: Signal<Option<RuntimeSectionDropTarget>>,
    pub suppress_next_click: Signal<bool>,
    pub context_menu: Signal<Option<SidebarContextMenuState>>,
    pub hovered_row: Signal<Option<SidebarHoveredRow>>,
    pub sidebar_size: Signal<(f32, f32)>,
    pub hover_seq: Signal<u64>,
    pub colleagues_collapsed: Signal<Option<bool>>,
    pub cloud_assistants_collapsed: Signal<Option<bool>>,
    pub colleague_disconnect_armed: Signal<Option<String>>,
}

impl Default for BotSidebarSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl BotSidebarSignals {
    pub fn new() -> Self {
        Self {
            search_query: signal(String::new()),
            search_open: signal(false),
            search_dismissed: signal(false),
            search_focused: signal(false),
            search_highlight_idx: signal(0usize),
            active_category: signal(BotSidebarCategory::All),
            hide_paused: signal(false),
            active_only: signal(false),
            filter_menu_open: signal(false),
            create_menu_open: signal(false),
            new_group_open: signal(false),
            new_group_draft: signal(String::new()),
            renaming_group_id: signal(None),
            renaming_group_draft: signal(String::new()),
            renaming_bot_id: signal(None),
            renaming_bot_draft: signal(String::new()),
            renaming_room_id: signal(None),
            renaming_room_draft: signal(String::new()),
            renaming_topic: signal(None),
            renaming_topic_draft: signal(String::new()),
            expanded_bots: signal(HashSet::new()),
            collapsed_bots: signal(HashSet::new()),
            expanded_archived_bots: signal(HashSet::new()),
            expanded_older_topics_bots: signal(HashSet::new()),
            multi_select_mode: signal(false),
            selected_bot_ids: signal(Vec::new()),
            selection_anchor: signal(None),
            batch_group_picker_open: signal(false),
            batch_delete_armed: signal(false),
            drag_payload: signal(None),
            drag_active: signal(false),
            drag_cursor: signal((0.0_f32, 0.0_f32)),
            drop_target: signal(None),
            runtime_drag_payload: signal(None),
            runtime_drag_active: signal(false),
            runtime_drop_target: signal(None),
            suppress_next_click: signal(false),
            context_menu: signal(None),
            hovered_row: signal(None),
            sidebar_size: signal((260.0_f32, 680.0_f32)),
            hover_seq: signal(0u64),
            colleagues_collapsed: signal(None),
            cloud_assistants_collapsed: signal(None),
            colleague_disconnect_armed: signal(None),
        }
    }

    pub(crate) fn has_active_rename(&self) -> bool {
        self.renaming_group_id.get_untracked().is_some()
            || self.renaming_bot_id.get_untracked().is_some()
            || self.renaming_room_id.get_untracked().is_some()
            || self.renaming_topic.get_untracked().is_some()
    }

    /// True only when status filters (`Hide paused` / `Active & needs you only`)
    /// are enabled. Top category pill navigation is decoupled from status filters.
    pub(crate) fn has_active_filters(&self) -> bool {
        self.hide_paused.get() || self.active_only.get()
    }

    pub(crate) fn clear_filters(&self) {
        self.hide_paused.set(false);
        self.active_only.set(false);
    }

    pub(crate) fn select_category(&self, category: BotSidebarCategory) {
        self.close_menus();
        if matches!(
            category,
            BotSidebarCategory::Groups | BotSidebarCategory::Linked
        ) {
            self.exit_multi_select();
        }
        if self.active_category.get_untracked() != category {
            self.active_category.set(category);
        }
        self.search_highlight_idx.set(0);
    }

    pub(crate) fn is_cloud_section_collapsed(&self, local_bot_count: usize) -> bool {
        self.cloud_assistants_collapsed
            .get()
            .unwrap_or(local_bot_count >= AUTO_COLLAPSE_SECONDARY_THRESHOLD)
    }

    pub(crate) fn is_colleagues_section_collapsed(&self, local_bot_count: usize) -> bool {
        self.colleagues_collapsed
            .get()
            .unwrap_or(local_bot_count >= AUTO_COLLAPSE_SECONDARY_THRESHOLD)
    }

    pub(crate) fn close_menus(&self) {
        if self.filter_menu_open.get_untracked() {
            self.filter_menu_open.set(false);
        }
        if self.create_menu_open.get_untracked() {
            self.create_menu_open.set(false);
        }
        if self.context_menu.get_untracked().is_some() {
            self.context_menu.set(None);
        }
    }

    pub(crate) fn clear_renames(&self) {
        if self.renaming_group_id.get_untracked().is_some() {
            self.renaming_group_id.set(None);
        }
        if self.renaming_bot_id.get_untracked().is_some() {
            self.renaming_bot_id.set(None);
        }
        if self.renaming_room_id.get_untracked().is_some() {
            self.renaming_room_id.set(None);
        }
        if self.renaming_topic.get_untracked().is_some() {
            self.renaming_topic.set(None);
        }
    }

    pub(crate) fn dismiss_search(&self) {
        if !self.search_query.get_untracked().is_empty() {
            self.search_query.set(String::new());
        }
        self.search_open.set(false);
        self.search_dismissed.set(true);
        self.search_focused.set(false);
        self.search_highlight_idx.set(0);
    }

    pub(crate) fn expand_bot_topics(&self, bot_id: &BotId) {
        let mut collapsed = self.collapsed_bots.get_untracked();
        if collapsed.remove(bot_id) {
            self.collapsed_bots.set(collapsed);
        }
        let mut expanded = self.expanded_bots.get_untracked();
        if expanded.insert(bot_id.clone()) {
            self.expanded_bots.set(expanded);
        }
    }

    pub(crate) fn toggle_bot_topics(&self, bot_id: &BotId, currently_expanded: bool) {
        let mut expanded = self.expanded_bots.get_untracked();
        let mut collapsed = self.collapsed_bots.get_untracked();
        if currently_expanded {
            expanded.remove(bot_id);
            collapsed.insert(bot_id.clone());
        } else {
            collapsed.remove(bot_id);
            expanded.insert(bot_id.clone());
        }
        self.expanded_bots.set(expanded);
        self.collapsed_bots.set(collapsed);
    }

    pub(crate) fn toggle_bot_archived_topics(&self, bot_id: &BotId) {
        let mut set = self.expanded_archived_bots.get_untracked();
        if !set.remove(bot_id) {
            set.insert(bot_id.clone());
        }
        self.expanded_archived_bots.set(set);
    }

    pub(crate) fn toggle_bot_older_topics(&self, bot_id: &BotId) {
        let mut set = self.expanded_older_topics_bots.get_untracked();
        if !set.remove(bot_id) {
            set.insert(bot_id.clone());
        }
        self.expanded_older_topics_bots.set(set);
    }

    pub(crate) fn exit_multi_select(&self) {
        self.multi_select_mode.set(false);
        self.selected_bot_ids.set(Vec::new());
        self.batch_group_picker_open.set(false);
        self.batch_delete_armed.set(false);
    }

    pub(crate) fn set_hovered_row(&self, row: SidebarHoveredRow) {
        if self
            .hovered_row
            .with_untracked(|cur| cur.as_ref() != Some(&row))
        {
            self.hovered_row.set(Some(row));
        }
    }

    pub(crate) fn clear_hovered_row_if(&self, row: &SidebarHoveredRow) {
        if self
            .hovered_row
            .with_untracked(|cur| cur.as_ref() == Some(row))
        {
            self.hovered_row.set(None);
        }
    }

    pub(crate) fn clear_hovered_row(&self) {
        if self.hovered_row.with_untracked(Option::is_some) {
            self.hovered_row.set(None);
        }
    }

    pub(crate) fn is_row_hovered(&self, row: &SidebarHoveredRow) -> bool {
        self.hovered_row.with(|cur| cur.as_ref() == Some(row))
    }

    pub(crate) fn cancel_drag(&self) {
        if self.drag_payload.get_untracked().is_some() {
            self.drag_payload.set(None);
        }
        if self.drag_active.get_untracked() {
            self.drag_active.set(false);
        }
        if self.drop_target.get_untracked().is_some() {
            self.drop_target.set(None);
        }
        if self.runtime_drag_payload.get_untracked().is_some() {
            self.runtime_drag_payload.set(None);
        }
        if self.runtime_drag_active.get_untracked() {
            self.runtime_drag_active.set(false);
        }
        if self.runtime_drop_target.get_untracked().is_some() {
            self.runtime_drop_target.set(None);
        }
    }
}

/// Determines whether the sidebar search input should be expanded.
/// Collapsed to an icon by default when `total_items < 6`; automatically shown
/// once `total_items >= 6` unless explicitly dismissed, and always visible when
/// explicitly opened or holding a non-empty query.
pub fn should_show_search_bar(
    total_items: usize,
    search_open: bool,
    has_query: bool,
    search_dismissed: bool,
) -> bool {
    search_open || has_query || (total_items >= AUTO_SHOW_SEARCH_THRESHOLD && !search_dismissed)
}

/// Resolves the ordered insertion slot when dragging `dragged_id` over
/// `target_id` in the multi-instance grouped Bots sidebar. Matches the desktop
/// Projects sidebar's `resolve_runtime_drop_target` rules so adjacent-neighbor
/// drags flip cleanly and no-op moves return `None`.
pub fn resolve_runtime_section_drop_target(
    visible_order: &[String],
    dragged_id: &str,
    target_id: &str,
    prefer_after: bool,
    allow_flip: bool,
) -> Option<RuntimeSectionDropTarget> {
    if dragged_id == target_id {
        return None;
    }
    let from = visible_order.iter().position(|id| id == dragged_id)?;
    let target = visible_order.iter().position(|id| id == target_id)?;
    let slot_is_noop = |after: bool| {
        let insert_at = if after { target + 1 } else { target };
        insert_at == from || insert_at == from + 1
    };
    if !slot_is_noop(prefer_after) {
        return Some(RuntimeSectionDropTarget {
            runtime_id: target_id.to_string(),
            after: prefer_after,
        });
    }
    if allow_flip && !slot_is_noop(!prefer_after) {
        return Some(RuntimeSectionDropTarget {
            runtime_id: target_id.to_string(),
            after: !prefer_after,
        });
    }
    None
}

/// Splits a Bot's direct topic summaries into `(pinned_main_topic, active_subtopics, archived_subtopics)`.
pub fn partition_bot_topics(
    topics: &[BotHomeSessionSummary],
) -> (
    Option<&BotHomeSessionSummary>,
    Vec<&BotHomeSessionSummary>,
    Vec<&BotHomeSessionSummary>,
) {
    let mut main_topic: Option<&BotHomeSessionSummary> = None;
    let mut active_subtopics: Vec<&BotHomeSessionSummary> = Vec::new();
    let mut archived_subtopics: Vec<&BotHomeSessionSummary> = Vec::new();
    for topic in topics {
        if topic.is_home {
            main_topic = Some(topic);
        } else if topic.archived_at_ms.is_some() {
            archived_subtopics.push(topic);
        } else {
            active_subtopics.push(topic);
        }
    }
    (main_topic, active_subtopics, archived_subtopics)
}

/// Determines whether a Bot's direct-topic tree is expanded in the left sidebar.
pub fn is_bot_topics_expanded(
    bot_id: &BotId,
    topics: &[BotHomeSessionSummary],
    active_session_id: Option<&VibexSessionId>,
    expanded: &HashSet<BotId>,
    collapsed: &HashSet<BotId>,
) -> bool {
    if collapsed.contains(bot_id) {
        return false;
    }
    if expanded.contains(bot_id) {
        return true;
    }
    let active_count = topics.iter().filter(|t| t.archived_at_ms.is_none()).count();
    active_count > 1
        || active_session_id
            .is_some_and(|sid| topics.iter().any(|t| &t.session_id == sid && !t.is_home))
}

/// Resolves the effective update/activity timestamp used to sort and display a Bot.
pub fn bot_activity_timestamp_ms(s: &BotStatusSnapshot, snap: &BotSpaceSnapshot) -> i64 {
    snap.bot_last_activity_ms
        .get(&s.bot.id)
        .copied()
        .unwrap_or(0)
        .max(s.bot.updated_at_ms)
}

/// Returns whether a Bot matches the sidebar's optional `Hide paused` and
/// `Active & needs you only` filters.
pub fn bot_passes_extra_filters(
    s: &BotStatusSnapshot,
    hide_paused: bool,
    active_only: bool,
) -> bool {
    if hide_paused && s.bot.paused {
        return false;
    }
    if active_only {
        let is_working = matches!(s.expression, BotExpressionState::Working)
            || !s.active_workers.is_empty()
            || s.managed_sessions.iter().any(|ms| {
                ms.custody_state == BotManagedSessionState::Controlled
                    || matches!(
                        ms.session_state,
                        AgentSessionState::Running | AgentSessionState::Initializing
                    )
            });
        let needs_attention = !s.needs_you.is_empty() || s.unread_count > 0;
        if !is_working && !needs_attention {
            return false;
        }
    }
    true
}

/// Returns whether a Group Room passes the sidebar's `Active & needs you only` filter.
pub fn room_passes_extra_filters(unread: usize, active_only: bool) -> bool {
    !active_only || unread > 0
}

/// Aggregates `(total_needs_you, first_needs_you_bot, total_unread)` across
/// members of a custom sidebar group for collapsed header summaries.
pub fn aggregate_group_attention(members: &[&BotStatusSnapshot]) -> (usize, Option<BotId>, usize) {
    let mut needs_you_count = 0usize;
    let mut first_needs_you_bot: Option<BotId> = None;
    let mut unread_count = 0usize;
    for member in members {
        if !member.needs_you.is_empty() {
            needs_you_count += member.needs_you.len();
            if first_needs_you_bot.is_none() {
                first_needs_you_bot = Some(member.bot.id.clone());
            }
        }
        unread_count += member.unread_count;
    }
    (needs_you_count, first_needs_you_bot, unread_count)
}

/// Compares two Bot direct topics according to `sort`, keeping the main home
/// topic pinned first and archived subtopics grouped after active subtopics.
pub fn compare_bot_topics(
    a: &BotHomeSessionSummary,
    b: &BotHomeSessionSummary,
    bot_name: &str,
    locale: BotSpaceLocale,
    sort: BotTopicSort,
) -> std::cmp::Ordering {
    b.is_home
        .cmp(&a.is_home)
        .then_with(|| a.archived_at_ms.is_some().cmp(&b.archived_at_ms.is_some()))
        .then_with(|| match sort {
            BotTopicSort::Created => b
                .created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| a.session_id.as_str().cmp(b.session_id.as_str())),
            BotTopicSort::Updated => b
                .updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
                .then_with(|| a.session_id.as_str().cmp(b.session_id.as_str())),
            BotTopicSort::Name => {
                let title_a = direct_topic_display_title(a, bot_name, locale).to_lowercase();
                let title_b = direct_topic_display_title(b, bot_name, locale).to_lowercase();
                title_a
                    .cmp(&title_b)
                    .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
                    .then_with(|| a.session_id.as_str().cmp(b.session_id.as_str()))
            }
        })
}

/// Sorts direct topics in place according to `sort`, keeping the main home
/// topic pinned first and archived subtopics grouped after active subtopics.
pub fn sort_bot_topics(
    topics: &mut [BotHomeSessionSummary],
    bot_name: &str,
    locale: BotSpaceLocale,
    sort: BotTopicSort,
) {
    topics.sort_by(|a, b| compare_bot_topics(a, b, bot_name, locale, sort));
}

/// Sorts borrowed direct topic references in place according to `sort`.
pub fn sort_bot_topic_refs(
    topics: &mut [&BotHomeSessionSummary],
    bot_name: &str,
    locale: BotSpaceLocale,
    sort: BotTopicSort,
) {
    topics.sort_by(|a, b| compare_bot_topics(a, b, bot_name, locale, sort));
}

fn compare_bots_by_created(a: &BotStatusSnapshot, b: &BotStatusSnapshot) -> std::cmp::Ordering {
    a.bot
        .created_at_ms
        .cmp(&b.bot.created_at_ms)
        .then_with(|| {
            a.bot
                .name
                .to_ascii_lowercase()
                .cmp(&b.bot.name.to_ascii_lowercase())
        })
        .then_with(|| a.bot.id.as_str().cmp(b.bot.id.as_str()))
}

fn sort_bots_with_order_and_activity(
    bots: &mut [&BotStatusSnapshot],
    bot_order: &[BotId],
    sort: BotSidebarSort,
    activity_ms: impl Fn(&BotStatusSnapshot) -> i64,
) {
    match sort {
        BotSidebarSort::Created => {
            bots.sort_by(|a, b| compare_bots_by_created(a, b));
        }
        BotSidebarSort::Manual => {
            let order_index: HashMap<&BotId, usize> = bot_order
                .iter()
                .enumerate()
                .map(|(idx, id)| (id, idx))
                .collect();
            bots.sort_by(
                |a, b| match (order_index.get(&a.bot.id), order_index.get(&b.bot.id)) {
                    (Some(ia), Some(ib)) => ia.cmp(ib),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => compare_bots_by_created(a, b),
                },
            );
        }
        BotSidebarSort::Name => {
            bots.sort_by(|a, b| {
                a.bot
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.bot.name.to_ascii_lowercase())
                    .then_with(|| a.bot.created_at_ms.cmp(&b.bot.created_at_ms))
                    .then_with(|| a.bot.id.as_str().cmp(b.bot.id.as_str()))
            });
        }
        BotSidebarSort::Updated => {
            bots.sort_by(|a, b| {
                activity_ms(b)
                    .cmp(&activity_ms(a))
                    .then_with(|| {
                        a.bot
                            .name
                            .to_ascii_lowercase()
                            .cmp(&b.bot.name.to_ascii_lowercase())
                    })
                    .then_with(|| a.bot.id.as_str().cmp(b.bot.id.as_str()))
            });
        }
    }
}

/// Sorts Bot rows according to the active sidebar sort mode.
pub fn sort_bots(bots: &mut [&BotStatusSnapshot], snap: &BotSpaceSnapshot, sort: BotSidebarSort) {
    sort_bots_with_order_and_activity(bots, &snap.bot_order, sort, |s| {
        bot_activity_timestamp_ms(s, snap)
    });
}

/// Sorts Group Rooms according to the active sidebar sort mode.
pub fn sort_rooms(rooms: &mut [&BotRoomRecord], sort: BotSidebarSort) {
    match sort {
        BotSidebarSort::Created | BotSidebarSort::Manual => {
            rooms.sort_by(|a, b| {
                a.created_at_ms
                    .cmp(&b.created_at_ms)
                    .then_with(|| {
                        a.title
                            .to_ascii_lowercase()
                            .cmp(&b.title.to_ascii_lowercase())
                    })
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        BotSidebarSort::Name => {
            rooms.sort_by(|a, b| {
                a.title
                    .to_ascii_lowercase()
                    .cmp(&b.title.to_ascii_lowercase())
                    .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        BotSidebarSort::Updated => {
            rooms.sort_by(|a, b| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then_with(|| {
                        a.title
                            .to_ascii_lowercase()
                            .cmp(&b.title.to_ascii_lowercase())
                    })
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
    }
}

pub(crate) fn section_bot_activity_timestamp_ms(
    s: &BotStatusSnapshot,
    section: &BotRuntimeSectionSnapshot,
) -> i64 {
    section
        .bot_last_activity_ms
        .get(&s.bot.id)
        .copied()
        .unwrap_or(0)
        .max(s.bot.updated_at_ms)
}

pub(crate) fn sort_section_bots(
    bots: &mut [&BotStatusSnapshot],
    section: &BotRuntimeSectionSnapshot,
    sort: BotSidebarSort,
) {
    sort_bots_with_order_and_activity(bots, &section.bot_order, sort, |s| {
        section_bot_activity_timestamp_ms(s, section)
    });
}

/// Returns true when the sidebar is rendering multi-instance `Grouped` mode,
/// where focal Bots appear in a single flat list without custom-group or Cloud
/// Assistant partitioning.
pub(crate) fn is_flat_grouped_multi_instance(snap: &BotSpaceSnapshot) -> bool {
    !snap.runtime_sections.is_empty()
        && snap.multi_instance_mode == BotSidebarMultiInstanceMode::Grouped
}

/// Computes the full rendered Bot ID order so manual drag-and-drop anchors
/// every Bot in its current visual position rather than letting unlisted Bots
/// jump.
///
/// In multi-instance `Grouped` mode, focal Bots are rendered as a flat list
/// sorted by `snap.sort_mode`; in single-instance and `Tabs` modes, Bots are
/// partitioned into `custom_groups -> ungrouped -> cloud_assistants`.
pub(crate) fn compute_full_rendered_bot_order(snap: &BotSpaceSnapshot) -> Vec<BotId> {
    let mut all_bots: Vec<&BotStatusSnapshot> = snap.statuses.iter().collect();
    sort_bots(&mut all_bots, snap, snap.sort_mode);

    if is_flat_grouped_multi_instance(snap) {
        return all_bots.into_iter().map(|s| s.bot.id.clone()).collect();
    }

    let valid_group_ids: HashSet<&str> = snap.custom_groups.iter().map(|g| g.id.as_str()).collect();
    let mut bots_by_group: HashMap<&str, Vec<&BotStatusSnapshot>> = HashMap::new();
    let mut ungrouped_bots: Vec<&BotStatusSnapshot> = Vec::new();
    let mut cloud_bots: Vec<&BotStatusSnapshot> = Vec::new();

    for s in all_bots {
        if s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant {
            cloud_bots.push(s);
        } else if let Some(gid) = snap
            .bot_group_assignments
            .get(&s.bot.id)
            .map(String::as_str)
            .filter(|gid| valid_group_ids.contains(gid))
        {
            bots_by_group.entry(gid).or_default().push(s);
        } else {
            ungrouped_bots.push(s);
        }
    }

    let mut out = Vec::with_capacity(snap.statuses.len());
    for group in &snap.custom_groups {
        if let Some(members) = bots_by_group.get(group.id.as_str()) {
            for s in members {
                out.push(s.bot.id.clone());
            }
        }
    }
    for s in ungrouped_bots {
        out.push(s.bot.id.clone());
    }
    for s in cloud_bots {
        out.push(s.bot.id.clone());
    }
    out
}

/// Computes the next persisted `bot_order` after dragging `dragged_ids` before
/// (`after == false`) or after (`after == true`) `target_bot_id`.
///
/// Starts from `rendered_order` so Bots not previously listed in
/// `existing_bot_order` stay visually anchored in place, preserves any remaining
/// IDs from `existing_bot_order` at the tail, removes `dragged_ids` while
/// preserving their visual order, and inserts them relative to `target_bot_id`.
pub fn compute_reordered_bot_ids(
    rendered_order: &[BotId],
    existing_bot_order: &[BotId],
    dragged_ids: &[BotId],
    target_bot_id: &BotId,
    after: bool,
) -> Vec<BotId> {
    let mut base: Vec<BotId> = Vec::with_capacity(rendered_order.len() + existing_bot_order.len());
    let mut seen: HashSet<BotId> = HashSet::new();
    for id in rendered_order.iter().chain(existing_bot_order.iter()) {
        if seen.insert(id.clone()) {
            base.push(id.clone());
        }
    }
    let dragged_set: HashSet<&BotId> = dragged_ids.iter().collect();
    if dragged_set.is_empty() || dragged_set.contains(target_bot_id) {
        return base;
    }

    // Preserve the dragged items' visual order from `base`, plus any dragged ID
    // not present in `base` (defensive fallback).
    let mut ordered_dragged: Vec<BotId> = base
        .iter()
        .filter(|id| dragged_set.contains(id))
        .cloned()
        .collect();
    let mut dragged_seen: HashSet<BotId> = ordered_dragged.iter().cloned().collect();
    for id in dragged_ids {
        if dragged_seen.insert(id.clone()) {
            ordered_dragged.push(id.clone());
        }
    }

    let mut remaining: Vec<BotId> = base
        .into_iter()
        .filter(|id| !dragged_set.contains(id))
        .collect();

    if let Some(target_idx) = remaining.iter().position(|id| id == target_bot_id) {
        let insert_at = if after { target_idx + 1 } else { target_idx };
        remaining.splice(insert_at..insert_at, ordered_dragged);
    } else {
        remaining.extend(ordered_dragged);
    }
    remaining
}

/// Resolves the drop target when dragging `dragged_ids` over `target_bot_id`.
///
/// Rejects self-drops (`target_bot_id` in `dragged_ids`). When all dragged Bots
/// already belong to the target's group, suppresses no-op slots and flips to the
/// opposite edge of an adjacent row when `allow_flip` is true; cross-group drops
/// are always accepted because they also reassign the dragged Bots' group.
#[allow(clippy::too_many_arguments)]
pub fn resolve_bot_row_drop_target(
    rendered_order: &[BotId],
    existing_bot_order: &[BotId],
    dragged_ids: &[BotId],
    target_bot_id: &BotId,
    assign_group: Option<Option<String>>,
    dragged_same_group_as_target: bool,
    prefer_after: bool,
    allow_flip: bool,
) -> Option<SidebarDropTarget> {
    if dragged_ids.is_empty() || dragged_ids.iter().any(|id| id == target_bot_id) {
        return None;
    }
    if !dragged_same_group_as_target {
        return Some(SidebarDropTarget::BotRow {
            target_bot_id: target_bot_id.clone(),
            after: prefer_after,
            assign_group,
        });
    }

    let baseline = compute_reordered_bot_ids(
        rendered_order,
        existing_bot_order,
        &[],
        target_bot_id,
        false,
    );
    let candidate_pref = compute_reordered_bot_ids(
        rendered_order,
        existing_bot_order,
        dragged_ids,
        target_bot_id,
        prefer_after,
    );
    if candidate_pref != baseline {
        return Some(SidebarDropTarget::BotRow {
            target_bot_id: target_bot_id.clone(),
            after: prefer_after,
            assign_group,
        });
    }
    if allow_flip {
        let candidate_flip = compute_reordered_bot_ids(
            rendered_order,
            existing_bot_order,
            dragged_ids,
            target_bot_id,
            !prefer_after,
        );
        if candidate_flip != baseline {
            return Some(SidebarDropTarget::BotRow {
                target_bot_id: target_bot_id.clone(),
                after: !prefer_after,
                assign_group,
            });
        }
    }
    None
}

/// Maps a drop zone target to the `group_id` payload for [`BotSpaceCommand::AssignBotGroup`].
pub fn resolve_drop_group_id(target: &SidebarDropTarget) -> Option<String> {
    match target {
        SidebarDropTarget::Group(gid) => Some(gid.clone()),
        SidebarDropTarget::Ungrouped => None,
        SidebarDropTarget::BotRow { assign_group, .. } => assign_group.clone().flatten(),
    }
}

/// Toggles `bot_id` inside a multi-select Bot ID list.
pub fn toggle_bot_selection(selected: &[BotId], bot_id: &BotId) -> Vec<BotId> {
    let mut next = selected.to_vec();
    if let Some(pos) = next.iter().position(|id| id == bot_id) {
        next.remove(pos);
    } else {
        next.push(bot_id.clone());
    }
    next
}

/// Selects the contiguous visible range between `anchor` and `target` inclusive.
pub fn select_bot_range(visible_order: &[BotId], anchor: &BotId, target: &BotId) -> Vec<BotId> {
    let Some(start) = visible_order.iter().position(|id| id == anchor) else {
        return vec![target.clone()];
    };
    let Some(end) = visible_order.iter().position(|id| id == target) else {
        return vec![target.clone()];
    };
    let (lo, hi) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    visible_order[lo..=hi].to_vec()
}

/// Resolves which Bot IDs are carried when starting a drag on `bot_id`.
pub fn drag_payload_bot_ids(bot_id: &BotId, multi_select: bool, selected: &[BotId]) -> Vec<BotId> {
    if multi_select && selected.len() > 1 && selected.iter().any(|id| id == bot_id) {
        selected.to_vec()
    } else {
        vec![bot_id.clone()]
    }
}

/// Resolves which Bot IDs are carried when starting a drag on `bot_id`, keeping
/// only Bots in the same `CloudAssistant` vs regular partition when the sidebar
/// renders them in separate sections (`partition_by_backing_kind == true`).
pub fn drag_payload_bot_ids_for_partition(
    bot_id: &BotId,
    multi_select: bool,
    selected: &[BotId],
    cloud_bot_ids: &HashSet<BotId>,
    partition_by_backing_kind: bool,
) -> Vec<BotId> {
    let raw = drag_payload_bot_ids(bot_id, multi_select, selected);
    if !partition_by_backing_kind {
        return raw;
    }
    let target_is_cloud = cloud_bot_ids.contains(bot_id);
    let filtered: Vec<BotId> = raw
        .into_iter()
        .filter(|id| cloud_bot_ids.contains(id) == target_is_cloud)
        .collect();
    if filtered.is_empty() {
        vec![bot_id.clone()]
    } else {
        filtered
    }
}

/// Clamps a floating context menu inside the sidebar surface bounds.
pub fn clamp_menu_position(
    x: f32,
    y: f32,
    menu_w: f32,
    menu_h: f32,
    surface_w: f32,
    surface_h: f32,
) -> (f32, f32) {
    let margin = 8.0_f32;
    let max_x = (surface_w - menu_w - margin).max(margin);
    let max_y = (surface_h - menu_h - margin).max(margin);
    (x.clamp(margin, max_x), y.clamp(margin, max_y))
}

pub(crate) fn create_room_command_for_selection(selected_ids: &[BotId]) -> Option<BotSpaceCommand> {
    let mut member_bot_ids = Vec::with_capacity(selected_ids.len());
    for id in selected_ids {
        if !member_bot_ids.iter().any(|existing| existing == id) {
            member_bot_ids.push(id.clone());
        }
    }
    let lead_bot_id = member_bot_ids.first().cloned()?;
    Some(BotSpaceCommand::CreateRoom {
        title: String::new(),
        member_bot_ids,
        member_refs: None,
        lead_bot_id: Some(lead_bot_id),
        reply_mode: None,
    })
}

pub(crate) fn render_inline_tag_pill(
    tag: &str,
    theme: SpaceTheme,
    compact: bool,
) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .max_w(px(if compact { 76.0 } else { 92.0 }))
        .px(px(if compact { 5.0 } else { 6.0 }))
        .py(px(if compact { 1.0 } else { 1.5 }))
        .rounded(px(5.0))
        .bg(theme.sidebar_subtle_surface())
        .child(
            text(tag.to_string())
                .text_size(px(if compact { 9.5 } else { 10.5 }))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        )
}

pub(crate) fn render_section_label(label: &str, theme: SpaceTheme) -> impl IntoElement {
    view().w_full().px(px(8.0)).pt(px(6.0)).pb(px(2.0)).child(
        text(label.to_string())
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_muted),
    )
}

/// Computes the exact top-to-bottom visible Rooms, Bots, and Linked Peer Bots
/// list for keyboard search navigation (`↓` / `↑` / `Enter`) across Single,
/// Grouped, and Tabs modes.
pub(crate) fn collect_visible_search_hits(
    snap: &BotSpaceSnapshot,
    query_raw: &str,
    requested_category: BotSidebarCategory,
    hide_paused: bool,
    active_only: bool,
    active_sort: BotSidebarSort,
) -> Vec<SidebarSearchHit> {
    let query = query_raw.trim().to_ascii_lowercase();
    let tabs = compute_sidebar_category_tabs(snap);
    let active_category = resolve_effective_category(requested_category, &tabs);
    let mut hits = Vec::new();

    if !snap.runtime_sections.is_empty() {
        match snap.multi_instance_mode {
            BotSidebarMultiInstanceMode::Grouped => {
                for section in &snap.runtime_sections {
                    let is_expanded = !section.collapsed || !query.is_empty();
                    if !is_expanded {
                        continue;
                    }
                    let mut matching_rooms: Vec<&BotRoomRecord> = if !matches!(
                        active_category,
                        BotSidebarCategory::All | BotSidebarCategory::Groups
                    ) {
                        Vec::new()
                    } else {
                        let source = if section.is_focal {
                            snap.rooms.as_slice()
                        } else {
                            section.rooms.as_slice()
                        };
                        source
                            .iter()
                            .filter(|r| {
                                let unread = if section.is_focal {
                                    snap.room_unread_counts.get(&r.id).copied().unwrap_or(0)
                                } else if section.is_online {
                                    section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
                                } else {
                                    0
                                };
                                room_passes_extra_filters(unread, active_only)
                                    && (query.is_empty()
                                        || r.title.to_ascii_lowercase().contains(&query))
                            })
                            .collect()
                    };
                    sort_rooms(&mut matching_rooms, active_sort);
                    for r in matching_rooms {
                        hits.push(SidebarSearchHit::Room {
                            runtime_id: (!section.is_focal).then(|| section.runtime_id.clone()),
                            room_id: r.id.clone(),
                        });
                    }

                    let mut matching_bots: Vec<&BotStatusSnapshot> = if !matches!(
                        active_category,
                        BotSidebarCategory::All
                            | BotSidebarCategory::Bots
                            | BotSidebarCategory::Cloud
                    ) {
                        Vec::new()
                    } else {
                        let source = if section.is_focal {
                            snap.statuses.as_slice()
                        } else {
                            section.statuses.as_slice()
                        };
                        source
                            .iter()
                            .filter(|s| {
                                if !bot_matches_category(s, active_category)
                                    || !bot_passes_extra_filters(s, hide_paused, active_only)
                                {
                                    return false;
                                }
                                if query.is_empty() {
                                    return true;
                                }
                                let tag_hit = if section.is_focal {
                                    snap.bot_tags.get(&s.bot.id)
                                } else {
                                    section.bot_tags.get(&s.bot.id)
                                }
                                .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                                s.bot.name.to_ascii_lowercase().contains(&query)
                                    || s.bot.description.to_ascii_lowercase().contains(&query)
                                    || tag_hit
                            })
                            .collect()
                    };
                    if section.is_focal {
                        sort_bots(&mut matching_bots, snap, active_sort);
                    } else {
                        sort_section_bots(&mut matching_bots, section, active_sort);
                    }
                    for s in matching_bots {
                        hits.push(SidebarSearchHit::Bot {
                            runtime_id: (!section.is_focal).then(|| section.runtime_id.clone()),
                            bot_id: s.bot.id.clone(),
                        });
                    }
                }
                return hits;
            }
            BotSidebarMultiInstanceMode::Tabs => {
                if let Some(section) = snap.selected_runtime_section()
                    && !section.is_focal
                {
                    let mut matching_rooms: Vec<&BotRoomRecord> = if !matches!(
                        active_category,
                        BotSidebarCategory::All | BotSidebarCategory::Groups
                    ) {
                        Vec::new()
                    } else {
                        section
                            .rooms
                            .iter()
                            .filter(|r| {
                                let unread = if section.is_online {
                                    section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
                                } else {
                                    0
                                };
                                room_passes_extra_filters(unread, active_only)
                                    && (query.is_empty()
                                        || r.title.to_ascii_lowercase().contains(&query))
                            })
                            .collect()
                    };
                    sort_rooms(&mut matching_rooms, active_sort);
                    for r in matching_rooms {
                        hits.push(SidebarSearchHit::Room {
                            runtime_id: Some(section.runtime_id.clone()),
                            room_id: r.id.clone(),
                        });
                    }

                    let mut matching_bots: Vec<&BotStatusSnapshot> = if !matches!(
                        active_category,
                        BotSidebarCategory::All
                            | BotSidebarCategory::Bots
                            | BotSidebarCategory::Cloud
                    ) {
                        Vec::new()
                    } else {
                        section
                            .statuses
                            .iter()
                            .filter(|s| {
                                if !bot_matches_category(s, active_category)
                                    || !bot_passes_extra_filters(s, hide_paused, active_only)
                                {
                                    return false;
                                }
                                if query.is_empty() {
                                    return true;
                                }
                                let tag_hit = section
                                    .bot_tags
                                    .get(&s.bot.id)
                                    .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                                s.bot.name.to_ascii_lowercase().contains(&query)
                                    || s.bot.description.to_ascii_lowercase().contains(&query)
                                    || tag_hit
                            })
                            .collect()
                    };
                    sort_section_bots(&mut matching_bots, section, active_sort);
                    let valid_group_ids: HashSet<&str> = section
                        .custom_groups
                        .iter()
                        .map(|g| g.id.as_str())
                        .collect();
                    let mut bots_by_group: HashMap<&str, Vec<&BotStatusSnapshot>> = HashMap::new();
                    let mut ungrouped_bots: Vec<&BotStatusSnapshot> = Vec::new();
                    let mut cloud_bots: Vec<&BotStatusSnapshot> = Vec::new();
                    for s in matching_bots {
                        if s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant {
                            cloud_bots.push(s);
                        } else if let Some(gid) = section
                            .bot_group_assignments
                            .get(&s.bot.id)
                            .map(|g| g.as_str())
                            .filter(|gid| valid_group_ids.contains(gid))
                        {
                            bots_by_group.entry(gid).or_default().push(s);
                        } else {
                            ungrouped_bots.push(s);
                        }
                    }
                    for group in &section.custom_groups {
                        let is_expanded = !group.collapsed || !query.is_empty();
                        if is_expanded && let Some(members) = bots_by_group.get(group.id.as_str()) {
                            for s in members {
                                hits.push(SidebarSearchHit::Bot {
                                    runtime_id: Some(section.runtime_id.clone()),
                                    bot_id: s.bot.id.clone(),
                                });
                            }
                        }
                    }
                    for s in ungrouped_bots {
                        hits.push(SidebarSearchHit::Bot {
                            runtime_id: Some(section.runtime_id.clone()),
                            bot_id: s.bot.id.clone(),
                        });
                    }
                    for s in cloud_bots {
                        hits.push(SidebarSearchHit::Bot {
                            runtime_id: Some(section.runtime_id.clone()),
                            bot_id: s.bot.id.clone(),
                        });
                    }
                    return hits;
                }
            }
            BotSidebarMultiInstanceMode::Single => {}
        }
    }

    // Single / Focal mode: Rooms -> Custom Groups -> Ungrouped Bots -> Cloud Assistants -> Linked Peer Bots
    if matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Groups
    ) {
        let mut matching_rooms: Vec<&BotRoomRecord> = snap
            .rooms
            .iter()
            .filter(|r| {
                let unread = snap.room_unread_counts.get(&r.id).copied().unwrap_or(0);
                room_passes_extra_filters(unread, active_only)
                    && (query.is_empty() || r.title.to_ascii_lowercase().contains(&query))
            })
            .collect();
        sort_rooms(&mut matching_rooms, active_sort);
        for r in matching_rooms {
            hits.push(SidebarSearchHit::Room {
                runtime_id: None,
                room_id: r.id.clone(),
            });
        }
    }

    if matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Bots | BotSidebarCategory::Cloud
    ) {
        let mut matching_bots: Vec<&BotStatusSnapshot> = snap
            .statuses
            .iter()
            .filter(|s| {
                if !bot_matches_category(s, active_category)
                    || !bot_passes_extra_filters(s, hide_paused, active_only)
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                let tag_hit = snap
                    .bot_tags
                    .get(&s.bot.id)
                    .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                s.bot.name.to_ascii_lowercase().contains(&query)
                    || s.bot.description.to_ascii_lowercase().contains(&query)
                    || tag_hit
            })
            .collect();
        sort_bots(&mut matching_bots, snap, active_sort);

        let valid_group_ids: HashSet<&str> =
            snap.custom_groups.iter().map(|g| g.id.as_str()).collect();
        let mut bots_by_group: HashMap<&str, Vec<&BotStatusSnapshot>> = HashMap::new();
        let mut ungrouped_bots: Vec<&BotStatusSnapshot> = Vec::new();
        let mut cloud_bots: Vec<&BotStatusSnapshot> = Vec::new();
        for s in matching_bots {
            if s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant {
                cloud_bots.push(s);
            } else if let Some(gid) = snap
                .bot_group_assignments
                .get(&s.bot.id)
                .map(|g| g.as_str())
                .filter(|gid| valid_group_ids.contains(gid))
            {
                bots_by_group.entry(gid).or_default().push(s);
            } else {
                ungrouped_bots.push(s);
            }
        }
        for group in &snap.custom_groups {
            let is_expanded = !group.collapsed || !query.is_empty();
            if is_expanded && let Some(members) = bots_by_group.get(group.id.as_str()) {
                for s in members {
                    hits.push(SidebarSearchHit::Bot {
                        runtime_id: None,
                        bot_id: s.bot.id.clone(),
                    });
                }
            }
        }
        for s in ungrouped_bots {
            hits.push(SidebarSearchHit::Bot {
                runtime_id: None,
                bot_id: s.bot.id.clone(),
            });
        }
        for s in cloud_bots {
            hits.push(SidebarSearchHit::Bot {
                runtime_id: None,
                bot_id: s.bot.id.clone(),
            });
        }
    }

    if matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Linked
    ) {
        let colleagues = filter_linked_colleagues(snap, query_raw, hide_paused, active_only);
        for (peer, bots) in colleagues {
            for rb in bots {
                hits.push(SidebarSearchHit::PeerBot {
                    instance_id: peer.instance_id.clone(),
                    bot_id: rb.bot_id.clone(),
                });
            }
        }
    }

    hits
}

fn active_search_highlight_target(
    snap: &BotSpaceSnapshot,
    signals: BotSidebarSignals,
) -> Option<SidebarSearchHit> {
    if !signals.search_focused.get() {
        return None;
    }
    let query_raw = signals.search_query.get();
    if query_raw.trim().is_empty() {
        return None;
    }
    let hits = collect_visible_search_hits(
        snap,
        &query_raw,
        signals.active_category.get(),
        signals.hide_paused.get(),
        signals.active_only.get(),
        snap.sort_mode,
    );
    if hits.is_empty() {
        return None;
    }
    let idx = signals.search_highlight_idx.get().min(hits.len() - 1);
    hits.into_iter().nth(idx)
}

/// Persistent root mounted inside [`crate::BotSidebarRoot`]: keeps the outer
/// drag/layout shell, header + search input, and `scroll()` viewport mounted
/// across search toggles, menu opens, and live snapshot updates so scroll
/// offset, input focus, and topic fold state are never lost.
pub fn render_sidebar_root(
    snapshot: Signal<Arc<BotSpaceSnapshot>>,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement + use<> {
    let theme_memo = computed(move || snapshot.with(|s| SpaceTheme::from_snapshot(s)));
    let sidebar_body_memo = computed(move || snapshot.with(|s| s.sidebar_body_projection()));
    let last_synced_target = signal(snapshot.with_untracked(|s| s.target.clone()));

    // Keep the active category valid when categories appear/disappear, and
    // reveal newly opened targets (e.g. a freshly created room or notification
    // jump) when hidden by the currently selected category pill.
    effect(move || {
        let snap = sidebar_body_memo.get();
        let tabs = compute_sidebar_category_tabs(&snap);
        let current = signals.active_category.get_untracked();
        let effective = resolve_effective_category(current, &tabs);
        if effective != current {
            signals.active_category.set(effective);
        }

        let prev_target = last_synced_target.get_untracked();
        if snap.target != prev_target {
            last_synced_target.set(snap.target.clone());
            let active_now = signals.active_category.get_untracked();
            if let Some(target_cat) = category_for_view_target(&snap.target, &snap) {
                if active_now != BotSidebarCategory::All && target_cat != active_now {
                    let next = resolve_effective_category(target_cat, &tabs);
                    signals.active_category.set(next);
                } else if active_now == BotSidebarCategory::All {
                    match target_cat {
                        BotSidebarCategory::Cloud => {
                            signals.cloud_assistants_collapsed.set(Some(false));
                        }
                        BotSidebarCategory::Linked => {
                            signals.colleagues_collapsed.set(Some(false));
                        }
                        _ => {}
                    }
                }
            }
        }
    });

    let b_header = bridge.clone();
    let b_fav = bridge.clone();
    let b_body = bridge.clone();
    let b_drop = bridge.clone();
    let b_drag_hover = bridge.clone();
    let b_scroll_hover = bridge.clone();
    let b_root_leave = bridge.clone();
    let b_blank_ctx = bridge.clone();
    let b_dismiss_main = bridge;

    let favorites_host = favorites::render_persistent_favorites_host(
        sidebar_body_memo,
        theme_memo,
        b_fav,
        signals,
        avatar_clock,
    );

    let scroll_body = dynamic(move || {
        let snap = sidebar_body_memo.get();
        let theme = theme_memo.get();
        let now_ms = chrono::Utc::now().timestamp_millis();
        render_sidebar_scroll_body(&snap, now_ms, theme, b_body.clone(), signals, avatar_clock)
    });

    let drag_ghost = when(
        move || signals.drag_active.get() || signals.runtime_drag_active.get(),
        move || {
            let theme = theme_memo.get_untracked();
            if signals.drag_active.get_untracked()
                && let Some(payload) = signals.drag_payload.get_untracked()
            {
                let target = signals.drop_target.get();
                let target_hint = snapshot.with_untracked(|snap| match &target {
                    Some(SidebarDropTarget::Group(gid)) => snap
                        .custom_groups
                        .iter()
                        .find(|g| &g.id == gid)
                        .map(|g| format!("→ {}", g.name)),
                    Some(SidebarDropTarget::Ungrouped) => Some(format!(
                        "→ {}",
                        snap.locale.tr("Ungroup", "移出分组", "移出分組")
                    )),
                    Some(SidebarDropTarget::BotRow {
                        assign_group: Some(target_gid),
                        ..
                    }) => {
                        let valid_groups: HashSet<&str> =
                            snap.custom_groups.iter().map(|g| g.id.as_str()).collect();
                        let same_group = payload.bot_ids.iter().all(|bid| {
                            snap.bot_group_assignments
                                .get(bid)
                                .filter(|gid| valid_groups.contains(gid.as_str()))
                                == target_gid.as_ref()
                        });
                        if same_group {
                            None
                        } else if let Some(gid) = target_gid {
                            snap.custom_groups
                                .iter()
                                .find(|g| &g.id == gid)
                                .map(|g| format!("→ {}", g.name))
                        } else {
                            Some(format!(
                                "→ {}",
                                snap.locale.tr("Ungroup", "移出分组", "移出分組")
                            ))
                        }
                    }
                    Some(SidebarDropTarget::BotRow {
                        assign_group: None, ..
                    })
                    | None => None,
                });
                let mut ghost = view()
                    .absolute()
                    .z_index(45)
                    .left(move || px((signals.drag_cursor.get().0 + 10.0).max(6.0)))
                    .top(move || px((signals.drag_cursor.get().1 - 14.0).max(6.0)))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded_full()
                    .bg(theme.surface_elevated)
                    .shadow_lg()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .pointer_events(PointerEvents::None)
                    .child(
                        text(payload.label)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    );
                if let Some(hint) = target_hint {
                    ghost = ghost.child(
                        text(hint)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.primary),
                    );
                }
                return ghost.into_element();
            }

            if signals.runtime_drag_active.get_untracked()
                && let Some(payload) = signals.runtime_drag_payload.get_untracked()
            {
                let icon = if payload.is_local {
                    icons::monitor()
                } else {
                    icons::server()
                };
                return view()
                    .absolute()
                    .z_index(45)
                    .left(move || px((signals.drag_cursor.get().0 + 10.0).max(6.0)))
                    .top(move || px((signals.drag_cursor.get().1 - 14.0).max(6.0)))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .pointer_events(PointerEvents::None)
                    .child(svg(icon).size(px(13.0)).text_color(if payload.is_online {
                        scale_alpha(theme.fg, 0.82)
                    } else {
                        scale_alpha(theme.fg_muted, 0.65)
                    }))
                    .child(
                        text(payload.label)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .into_element();
            }

            view().into_element()
        },
    );

    view()
        .relative()
        .w_full()
        .h_full()
        .bg(move || theme_memo.get().sidebar_bg)
        .on_mouse_leave(move |_ev: &MouseEvent| {
            signals.clear_hovered_row();
            hover_card::schedule_hover_clear(signals, &b_root_leave);
        })
        .on_press_down(move |_ev: &PressEvent| {
            b_dismiss_main.dismiss_overlays(OverlayDismissScope::Main);
        })
        .on_context_menu(move |ev: &ContextMenuEvent| {
            let is_single_mode = snapshot.with_untracked(|snap| {
                snap.runtime_sections.is_empty()
                    || matches!(
                        snap.multi_instance_mode,
                        BotSidebarMultiInstanceMode::Single
                    )
                    || (snap.multi_instance_mode == BotSidebarMultiInstanceMode::Tabs
                        && snap.selected_runtime_section().is_none_or(|s| s.is_focal))
            });
            if !is_single_mode {
                return;
            }
            b_blank_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.cancel_drag();
            signals.filter_menu_open.set(false);
            signals.create_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::BlankArea,
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .on_layout(move |bounds: &Bounds<Points>| {
            signals
                .sidebar_size
                .set((bounds.size.width.0, bounds.size.height.0));
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            if let Some(payload) = signals.drag_payload.get_untracked() {
                if ev.pressed_button != Some(MouseButton::Left) {
                    signals.cancel_drag();
                    return;
                }
                let cx = ev.page_position.x.0;
                let cy = ev.page_position.y.0;
                signals.drag_cursor.set((cx, cy));
                if !signals.drag_active.get_untracked() {
                    let dx = cx - payload.start_x;
                    let dy = cy - payload.start_y;
                    if (dx * dx + dy * dy).sqrt() >= DRAG_ACTIVATION_PX {
                        hover_card::clear_hover_immediately(signals, &b_drag_hover);
                        signals.clear_hovered_row();
                        signals.close_menus();
                        signals.suppress_next_click.set(true);
                        signals.drag_active.set(true);
                    }
                }
                return;
            }
            if let Some(payload) = signals.runtime_drag_payload.get_untracked() {
                if ev.pressed_button != Some(MouseButton::Left) {
                    signals.cancel_drag();
                    return;
                }
                let cx = ev.page_position.x.0;
                let cy = ev.page_position.y.0;
                signals.drag_cursor.set((cx, cy));
                if !signals.runtime_drag_active.get_untracked() {
                    let dx = cx - payload.start_x;
                    let dy = cy - payload.start_y;
                    if (dx * dx + dy * dy).sqrt() >= DRAG_ACTIVATION_PX {
                        hover_card::clear_hover_immediately(signals, &b_drag_hover);
                        signals.clear_hovered_row();
                        signals.close_menus();
                        signals.suppress_next_click.set(true);
                        signals.runtime_drag_active.set(true);
                    }
                }
            }
        })
        .on_mouse_up(move |ev: &MouseEvent| {
            b_drop.dismiss_overlays(OverlayDismissScope::Main);
            if ev.button != Some(MouseButton::Left) {
                return;
            }
            if let Some(payload) = signals.drag_payload.get_untracked() {
                let was_active = signals.drag_active.get_untracked();
                let target = signals.drop_target.get_untracked();
                signals.cancel_drag();
                if was_active && let Some(drop_t) = target {
                    match drop_t {
                        SidebarDropTarget::Group(_) | SidebarDropTarget::Ungrouped => {
                            let group_id = resolve_drop_group_id(&drop_t);
                            for bot_id in payload.bot_ids {
                                b_drop.send(BotSpaceCommand::AssignBotGroup {
                                    bot_id,
                                    group_id: group_id.clone(),
                                });
                            }
                        }
                        SidebarDropTarget::BotRow {
                            target_bot_id,
                            after,
                            assign_group,
                        } => {
                            let new_order = snapshot.with_untracked(|snap| {
                                let rendered = compute_full_rendered_bot_order(snap);
                                compute_reordered_bot_ids(
                                    &rendered,
                                    &snap.bot_order,
                                    &payload.bot_ids,
                                    &target_bot_id,
                                    after,
                                )
                            });
                            b_drop.send(BotSpaceCommand::ReorderBots {
                                bot_order: new_order,
                                moved_bot_ids: payload.bot_ids,
                                target_group_id: assign_group,
                            });
                        }
                    }
                }
                return;
            }
            if let Some(payload) = signals.runtime_drag_payload.get_untracked() {
                let was_active = signals.runtime_drag_active.get_untracked();
                let target = signals.runtime_drop_target.get_untracked();
                signals.cancel_drag();
                if was_active && let Some(drop_t) = target {
                    b_drop.send(BotSpaceCommand::ReorderRuntimeSection {
                        runtime_id: payload.runtime_id,
                        target_runtime_id: drop_t.runtime_id,
                        after: drop_t.after,
                    });
                }
            }
        })
        .child(
            view()
                .w_full()
                .on_mouse_enter(move |_ev: &MouseEvent| signals.clear_hovered_row())
                .child(header::render_sidebar_header(
                    snapshot,
                    sidebar_body_memo,
                    theme_memo,
                    b_header,
                    signals,
                )),
        )
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .on_scroll(move |_ev: &ScrollEvent| {
                    signals.clear_hovered_row();
                    hover_card::clear_hover_immediately(signals, &b_scroll_hover);
                })
                .child(view().w_full().child(favorites_host).child(scroll_body)),
        )
        .child(when(
            move || {
                signals.drag_active.get()
                    && signals
                        .drag_payload
                        .get_untracked()
                        .is_some_and(|p| p.has_grouped_bot)
            },
            move || {
                let theme = theme_memo.get_untracked();
                let locale = snapshot.with_untracked(|s| s.locale);
                let is_hovered = computed(move || {
                    signals.drop_target.get() == Some(SidebarDropTarget::Ungrouped)
                });
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .bg(move || {
                        if is_hovered.get() {
                            with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.12 })
                        } else {
                            theme.sidebar_subtle_surface()
                        }
                    })
                    .on_mouse_enter(move |_ev: &MouseEvent| {
                        if signals.drag_active.get_untracked() {
                            signals.drop_target.set(Some(SidebarDropTarget::Ungrouped));
                        }
                    })
                    .on_mouse_leave(move |_ev: &MouseEvent| {
                        if signals.drop_target.get_untracked() == Some(SidebarDropTarget::Ungrouped)
                        {
                            signals.drop_target.set(None);
                        }
                    })
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(svg(icons::x_mark()).size(px(12.0)).text_color(move || {
                        if is_hovered.get() {
                            theme.primary
                        } else {
                            theme.fg_muted
                        }
                    }))
                    .child(
                        text(locale.tr(
                            "Drop here to remove from group",
                            "拖到此处移出分组",
                            "拖到此處移出分組",
                        ))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if is_hovered.get() {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            }
                        }),
                    )
            },
        ))
        .child(when(
            move || !signals.drag_active.get() && signals.has_active_filters(),
            move || {
                let theme = theme_memo.get_untracked();
                let locale = snapshot.with_untracked(|s| s.locale);
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .bg(theme.sidebar_bg)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        text(locale.tr("Filters active", "已启用筛选", "已啟用篩選"))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    )
                    .child(
                        button()
                            .on_press(move || signals.clear_filters())
                            .h(px(22.0))
                            .px(px(8.0))
                            .rounded_full()
                            .bg(theme.sidebar_subtle_surface())
                            .hover(move |s| s.bg(theme.sidebar_hover_surface()))
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(
                                text(locale.tr("Clear filters", "清除筛选", "清除篩選"))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.primary),
                            ),
                    )
            },
        ))
        .child(drag_ghost)
}

fn render_sidebar_scroll_body(
    snap: &BotSpaceSnapshot,
    now_ms: i64,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> AnyElement {
    if !snap.runtime_sections.is_empty() {
        match snap.multi_instance_mode {
            BotSidebarMultiInstanceMode::Grouped => {
                return render_grouped_multi_instance_body(
                    snap,
                    now_ms,
                    theme,
                    bridge,
                    signals,
                    avatar_clock,
                )
                .into_element();
            }
            BotSidebarMultiInstanceMode::Tabs => {
                if let Some(section) = snap.selected_runtime_section()
                    && !section.is_focal
                {
                    return render_non_focal_tab_body(
                        snap,
                        section,
                        now_ms,
                        snap.locale,
                        theme,
                        bridge,
                        signals,
                        avatar_clock,
                    )
                    .into_element();
                }
            }
            BotSidebarMultiInstanceMode::Single => {}
        }
    }

    render_single_instance_body(snap, now_ms, theme, bridge, signals, avatar_clock).into_element()
}

fn render_category_subbar(
    summary: String,
    action_label: Option<&'static str>,
    theme: SpaceTheme,
    on_action: impl Fn() + 'static,
) -> AnyElement {
    let mut bar = view()
        .w_full()
        .px(px(6.0))
        .pt(px(2.0))
        .pb(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(summary)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if let Some(label) = action_label {
        bar = bar.child(
            button()
                .on_press(on_action)
                .h(px(22.0))
                .px(px(7.0))
                .flex_shrink_0()
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .gap(px(3.5))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.sidebar_hover_surface()))
                .child(svg(icons::plus()).size(px(11.0)).text_color(theme.fg_muted))
                .child(
                    text(label)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                ),
        );
    }

    bar.into_element()
}

fn render_cross_tab_search_empty(
    category: BotSidebarCategory,
    all_hits: usize,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    signals: BotSidebarSignals,
) -> AnyElement {
    let tab_label = category.label(locale).to_string();
    view()
        .w_full()
        .py(px(28.0))
        .px(px(16.0))
        .items_center()
        .gap(px(8.0))
        .child(
            view()
                .size(px(40.0))
                .rounded_full()
                .bg(theme.sidebar_subtle_surface())
                .items_center()
                .justify_center()
                .child(
                    svg(icons::search())
                        .size(px(18.0))
                        .text_color(theme.fg_muted),
                ),
        )
        .child(
            text(locale.tr_fmt(
                "No matches in {tab}",
                "当前「{tab}」无匹配",
                "目前「{tab}」沒有符合結果",
                &[("tab", tab_label)],
            ))
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg),
        )
        .child(
            text(locale.tr_fmt(
                "Found {count} in All",
                "但在「全部」中找到 {count} 个结果",
                "但在「全部」中找到 {count} 個結果",
                &[("count", all_hits.to_string())],
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        )
        .child(pill_button(
            locale.tr("Show all results", "查看全部结果", "查看全部結果"),
            None,
            theme.sidebar_category_pill_active_bg(),
            theme.sidebar_hover_surface(),
            theme.sidebar_category_pill_active_fg(),
            None,
            move || signals.select_category(BotSidebarCategory::All),
        ))
        .into_element()
}

fn render_single_instance_body(
    snap: &BotSpaceSnapshot,
    now_ms: i64,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let query_raw = signals.search_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let tabs = compute_sidebar_category_tabs(snap);
    let active_category = resolve_effective_category(signals.active_category.get(), &tabs);
    let hide_paused = signals.hide_paused.get();
    let active_only = signals.active_only.get();
    let has_extra_filters = hide_paused || active_only;
    let active_sort = snap.sort_mode;
    let multi_select_active = signals.multi_select_mode.get();
    let drag_active = signals.drag_active.get();
    let current_drop_target = signals.drop_target.get();
    let highlighted_hit = active_search_highlight_target(snap, signals);
    let local_bot_total = snap
        .statuses
        .iter()
        .filter(|s| s.bot.backing_kind != vibex_core::BotBackingKind::CloudAssistant)
        .count();

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let valid_selected_ids: Vec<BotId> = signals
        .selected_bot_ids
        .get()
        .into_iter()
        .filter(|id| status_by_id.contains_key(id))
        .collect();
    let selected_set: HashSet<&BotId> = valid_selected_ids.iter().collect();

    let mut matching_bots: Vec<&BotStatusSnapshot> = if !matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Bots | BotSidebarCategory::Cloud
    ) {
        Vec::new()
    } else {
        snap.statuses
            .iter()
            .filter(|s| {
                if !bot_matches_category(s, active_category)
                    || !bot_passes_extra_filters(s, hide_paused, active_only)
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                let tag_hit = snap
                    .bot_tags
                    .get(&s.bot.id)
                    .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                s.bot.name.to_ascii_lowercase().contains(&query)
                    || s.bot.description.to_ascii_lowercase().contains(&query)
                    || tag_hit
            })
            .collect()
    };
    sort_bots(&mut matching_bots, snap, active_sort);

    let mut matching_rooms: Vec<&BotRoomRecord> = if !matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Groups
    ) {
        Vec::new()
    } else {
        snap.rooms
            .iter()
            .filter(|r| {
                let unread = snap.room_unread_counts.get(&r.id).copied().unwrap_or(0);
                room_passes_extra_filters(unread, active_only)
                    && (query.is_empty() || r.title.to_ascii_lowercase().contains(&query))
            })
            .collect()
    };
    sort_rooms(&mut matching_rooms, active_sort);

    let matching_colleagues = if matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Linked
    ) {
        filter_linked_colleagues(snap, &query_raw, hide_paused, active_only)
    } else {
        Vec::new()
    };

    let valid_group_ids: HashSet<&str> = snap.custom_groups.iter().map(|g| g.id.as_str()).collect();
    let mut bots_by_group: HashMap<&str, Vec<&BotStatusSnapshot>> = HashMap::new();
    let mut ungrouped_bots: Vec<&BotStatusSnapshot> = Vec::new();
    let mut cloud_assistant_bots: Vec<&BotStatusSnapshot> = Vec::new();
    for s in &matching_bots {
        if s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant {
            cloud_assistant_bots.push(s);
        } else if let Some(gid) = snap
            .bot_group_assignments
            .get(&s.bot.id)
            .map(|g| g.as_str())
            .filter(|gid| valid_group_ids.contains(gid))
        {
            bots_by_group.entry(gid).or_default().push(s);
        } else {
            ungrouped_bots.push(s);
        }
    }
    let mut visible_order_vec: Vec<BotId> = Vec::with_capacity(matching_bots.len());
    for group in &snap.custom_groups {
        let is_expanded = !group.collapsed || !query.is_empty();
        if is_expanded && let Some(members) = bots_by_group.get(group.id.as_str()) {
            for s in members {
                visible_order_vec.push(s.bot.id.clone());
            }
        }
    }
    for s in &ungrouped_bots {
        visible_order_vec.push(s.bot.id.clone());
    }
    for s in &cloud_assistant_bots {
        visible_order_vec.push(s.bot.id.clone());
    }
    let visible_bot_order = Arc::new(visible_order_vec);
    let full_bot_order = Arc::new(compute_full_rendered_bot_order(snap));

    let has_any_visible = !matching_bots.is_empty()
        || !matching_rooms.is_empty()
        || !matching_colleagues.is_empty()
        || (query.is_empty()
            && !has_extra_filters
            && matches!(
                active_category,
                BotSidebarCategory::All | BotSidebarCategory::Bots
            )
            && !snap.custom_groups.is_empty());

    if !has_any_visible {
        if active_category != BotSidebarCategory::All && !query.is_empty() {
            let all_hits = collect_visible_search_hits(
                snap,
                &query_raw,
                BotSidebarCategory::All,
                hide_paused,
                active_only,
                active_sort,
            )
            .len();
            if all_hits > 0 {
                return view().w_full().px(px(8.0)).pb(px(16.0)).child(
                    render_cross_tab_search_empty(
                        active_category,
                        all_hits,
                        locale,
                        theme,
                        signals,
                    ),
                );
            }
        }

        let b_empty_create = bridge.clone();
        let b_empty_group = bridge.clone();
        let b_empty_cloud = bridge.clone();
        let b_empty_linked = bridge;
        let filtered_empty = !query.is_empty() || has_extra_filters;
        return view().w_full().px(px(8.0)).pb(px(16.0)).child(
            view()
                .w_full()
                .py(px(32.0))
                .px(px(16.0))
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(44.0))
                        .rounded_full()
                        .bg(theme.sidebar_subtle_surface())
                        .items_center()
                        .justify_center()
                        .child(
                            svg(match active_category {
                                BotSidebarCategory::Groups => icons::users(),
                                BotSidebarCategory::Cloud => icons::cloud(),
                                BotSidebarCategory::Linked => icons::link_chain(),
                                BotSidebarCategory::All | BotSidebarCategory::Bots => {
                                    icons::sparkles()
                                }
                            })
                            .size(px(20.0))
                            .text_color(theme.primary),
                        ),
                )
                .child(
                    text(if filtered_empty {
                        locale.tr("No matches", "没有匹配结果", "沒有符合的結果")
                    } else if active_category == BotSidebarCategory::Groups {
                        locale.tr("No groups yet", "还没有群聊", "還沒有群聊")
                    } else {
                        locale.tr("No Bots yet", "还没有 Bot", "還沒有 Bot")
                    })
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(when(
                    move || !filtered_empty,
                    move || match active_category {
                        BotSidebarCategory::Groups => {
                            let b = b_empty_group.clone();
                            view().child(pill_button(
                                locale.tr("New Group Chat", "新建群聊", "新建群聊"),
                                Some(icons::users()),
                                theme.primary,
                                theme.primary,
                                theme.primary_fg,
                                None,
                                move || b.send(BotSpaceCommand::OpenNewGroup),
                            ))
                        }
                        BotSidebarCategory::Cloud => {
                            let b = b_empty_cloud.clone();
                            view().child(pill_button(
                                locale.tr(
                                    "Connect Cloud Assistant",
                                    "接入云端助手",
                                    "接入雲端助手",
                                ),
                                Some(icons::cloud()),
                                theme.primary,
                                theme.primary,
                                theme.primary_fg,
                                None,
                                move || {
                                    b.send(BotSpaceCommand::OpenCloudAssistantDialog {
                                        reconnect_account_id: None,
                                        connector_id: None,
                                    });
                                },
                            ))
                        }
                        BotSidebarCategory::Linked => {
                            let b = b_empty_linked.clone();
                            view().child(pill_button(
                                locale.tr("Bot Link", "Bot 互联", "Bot 互聯"),
                                Some(icons::link_chain()),
                                theme.primary,
                                theme.primary,
                                theme.primary_fg,
                                None,
                                move || b.send(BotSpaceCommand::OpenColleagueLinkDialog),
                            ))
                        }
                        BotSidebarCategory::All | BotSidebarCategory::Bots => {
                            let b = b_empty_create.clone();
                            view().child(pill_button(
                                locale.tr(
                                    "Create your first Bot",
                                    "创建第一个 Bot",
                                    "建立第一個 Bot",
                                ),
                                Some(icons::plus()),
                                theme.primary,
                                theme.primary,
                                theme.primary_fg,
                                None,
                                move || b.send(BotSpaceCommand::OpenCreateBot),
                            ))
                        }
                    },
                )),
        );
    }

    // Dedicated Cloud Assistants view: expanded directly without accordion wrapper.
    if active_category == BotSidebarCategory::Cloud {
        let attention = cloud_bots_attention_count(snap, &cloud_assistant_bots);
        let summary = if attention > 0 {
            locale.tr_fmt(
                "Connected {count} · {attention} need you",
                "已连接 {count} · {attention} 待确认",
                "已連線 {count} · {attention} 待確認",
                &[
                    ("count", cloud_assistant_bots.len().to_string()),
                    ("attention", attention.to_string()),
                ],
            )
        } else {
            locale.tr_fmt(
                "Connected {count}",
                "已连接 {count}",
                "已連線 {count}",
                &[("count", cloud_assistant_bots.len().to_string())],
            )
        };
        let b_add = bridge.clone();
        let mut col =
            view()
                .w_full()
                .px(px(8.0))
                .pb(px(16.0))
                .gap(px(1.5))
                .child(render_category_subbar(
                    summary,
                    Some(locale.tr("Connect", "接入", "接入")),
                    theme,
                    move || {
                        b_add.send(BotSpaceCommand::OpenCloudAssistantDialog {
                            reconnect_account_id: None,
                            connector_id: None,
                        });
                    },
                ));
        for s in &cloud_assistant_bots {
            let is_search_hl = matches!(
                &highlighted_hit,
                Some(SidebarSearchHit::Bot {
                    runtime_id: None,
                    bot_id,
                }) if bot_id == &s.bot.id
            );
            col = col.child(bot_row::render_bot_row(
                s,
                snap,
                now_ms,
                visible_bot_order.clone(),
                full_bot_order.clone(),
                None,
                &valid_group_ids,
                multi_select_active,
                &selected_set,
                is_search_hl,
                false,
                locale,
                theme,
                bridge.clone(),
                signals,
                avatar_clock,
            ));
        }
        return view().w_full().child(col);
    }

    // Dedicated Bot Link view: online peers first, expanded directly without accordion wrapper.
    if active_category == BotSidebarCategory::Linked {
        let online_count = matching_colleagues.iter().filter(|(p, _)| p.online).count();
        let summary = locale.tr_fmt(
            "{online} online · {total} linked",
            "{online} 在线 · {total} 个互联",
            "{online} 在線 · {total} 個互聯",
            &[
                ("online", online_count.to_string()),
                ("total", matching_colleagues.len().to_string()),
            ],
        );
        let b_add = bridge.clone();
        let mut col =
            view()
                .w_full()
                .px(px(8.0))
                .pb(px(16.0))
                .gap(px(5.0))
                .child(render_category_subbar(
                    summary,
                    Some(locale.tr("Link", "添加互联", "新增互聯")),
                    theme,
                    move || {
                        b_add.send(BotSpaceCommand::OpenColleagueLinkDialog);
                    },
                ));
        for card in render_linked_colleague_cards(
            &matching_colleagues,
            snap,
            &highlighted_hit,
            locale,
            theme,
            bridge,
            signals,
            avatar_clock,
        ) {
            col = col.child(card);
        }
        return view().w_full().child(col);
    }

    let mut list_col = view().w_full().px(px(8.0)).pb(px(16.0)).gap(px(1.5));

    if !matching_rooms.is_empty() {
        if active_category == BotSidebarCategory::Groups {
            let available_bot_count =
                snap.statuses.len() + snap.remote_peer_bots.values().map(Vec::len).sum::<usize>();
            let b_new_group = bridge.clone();
            let summary = locale.tr_fmt(
                "{count} groups",
                "{count} 个群聊",
                "{count} 個群聊",
                &[("count", matching_rooms.len().to_string())],
            );
            list_col = list_col.child(render_category_subbar(
                summary,
                (available_bot_count >= 2).then(|| locale.tr("New group", "新建群聊", "新建群聊")),
                theme,
                move || b_new_group.send(BotSpaceCommand::OpenNewGroup),
            ));
        } else {
            list_col = list_col.child(render_section_label(
                locale.tr("Groups", "群聊", "群聊"),
                theme,
            ));
        }
        for r in &matching_rooms {
            let is_search_hl = matches!(
                &highlighted_hit,
                Some(SidebarSearchHit::Room {
                    runtime_id: None,
                    room_id,
                }) if room_id == &r.id
            );
            list_col = list_col.child(bot_row::render_room_row(
                r,
                snap,
                now_ms,
                &status_by_id,
                is_search_hl,
                false,
                locale,
                theme,
                bridge.clone(),
                signals,
            ));
        }
    }

    if matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Bots
    ) {
        let mut rendered_custom_groups = 0usize;
        for group in &snap.custom_groups {
            let members = bots_by_group
                .get(group.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if (!query.is_empty() || has_extra_filters) && members.is_empty() {
                continue;
            }
            rendered_custom_groups += 1;
            let is_expanded = !group.collapsed || !query.is_empty();
            let is_drop_hovered = drag_active
                && current_drop_target.as_ref()
                    == Some(&SidebarDropTarget::Group(group.id.clone()));
            let (needs_you_count, first_needs_you_bot, unread_count) =
                aggregate_group_attention(members);

            let gid_enter = group.id.clone();
            let gid_header_move = group.id.clone();
            let gid_leave = group.id.clone();
            let mut group_zone = view()
                .w_full()
                .rounded(px(10.0))
                .pb(px(2.0))
                .gap(px(1.5))
                .on_mouse_enter(move |_ev: &MouseEvent| {
                    if signals.drag_active.get_untracked()
                        && signals
                            .drag_payload
                            .get_untracked()
                            .is_some_and(|p| !p.is_cloud_assistant)
                    {
                        signals
                            .drop_target
                            .set(Some(SidebarDropTarget::Group(gid_enter.clone())));
                    }
                })
                .on_mouse_leave(move |_ev: &MouseEvent| {
                    let should_clear = match signals.drop_target.get_untracked() {
                        Some(SidebarDropTarget::Group(ref gid)) => gid == &gid_leave,
                        Some(SidebarDropTarget::BotRow {
                            assign_group: Some(Some(ref gid)),
                            ..
                        }) => gid == &gid_leave,
                        _ => false,
                    };
                    if should_clear {
                        signals.drop_target.set(None);
                    }
                });
            if is_drop_hovered {
                group_zone = group_zone.bg(with_alpha(
                    theme.primary,
                    if theme.dark { 0.14 } else { 0.10 },
                ));
            }

            group_zone = group_zone.child(
                view()
                    .w_full()
                    .on_mouse_move(move |_ev: &MouseEvent| {
                        if signals.drag_active.get_untracked()
                            && signals
                                .drag_payload
                                .get_untracked()
                                .is_some_and(|p| !p.is_cloud_assistant)
                        {
                            let next = Some(SidebarDropTarget::Group(gid_header_move.clone()));
                            if signals.drop_target.get_untracked() != next {
                                signals.drop_target.set(next);
                            }
                        }
                    })
                    .child(groups::render_custom_group_header(
                        group,
                        members.len(),
                        needs_you_count,
                        first_needs_you_bot,
                        unread_count,
                        is_expanded,
                        is_drop_hovered,
                        locale,
                        theme,
                        bridge.clone(),
                        signals,
                    )),
            );

            if is_expanded {
                if members.is_empty() {
                    let gid_empty_move = group.id.clone();
                    group_zone = group_zone.child(
                        view()
                            .w_full()
                            .px(px(12.0))
                            .py(px(6.0))
                            .on_mouse_move(move |_ev: &MouseEvent| {
                                if signals.drag_active.get_untracked()
                                    && signals
                                        .drag_payload
                                        .get_untracked()
                                        .is_some_and(|p| !p.is_cloud_assistant)
                                {
                                    let next =
                                        Some(SidebarDropTarget::Group(gid_empty_move.clone()));
                                    if signals.drop_target.get_untracked() != next {
                                        signals.drop_target.set(next);
                                    }
                                }
                            })
                            .child(
                                text(locale.tr(
                                    "Drag Bots here to group",
                                    "拖动 Bot 到此处加入分组",
                                    "拖動 Bot 到此處加入分組",
                                ))
                                .text_size(px(11.0))
                                .text_color(if is_drop_hovered {
                                    theme.primary
                                } else {
                                    theme.fg_muted
                                }),
                            ),
                    );
                } else {
                    for s in members {
                        let is_search_hl = matches!(
                            &highlighted_hit,
                            Some(SidebarSearchHit::Bot {
                                runtime_id: None,
                                bot_id,
                            }) if bot_id == &s.bot.id
                        );
                        group_zone = group_zone.child(bot_row::render_bot_row(
                            s,
                            snap,
                            now_ms,
                            visible_bot_order.clone(),
                            full_bot_order.clone(),
                            Some(Some(group.id.clone())),
                            &valid_group_ids,
                            multi_select_active,
                            &selected_set,
                            is_search_hl,
                            false,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                            avatar_clock,
                        ));
                    }
                }
            }

            list_col = list_col.child(group_zone);
        }

        let dragged_has_grouped = signals
            .drag_payload
            .get_untracked()
            .is_some_and(|p| p.has_grouped_bot);
        let show_ungroup_zone = !ungrouped_bots.is_empty()
            || (drag_active && dragged_has_grouped && rendered_custom_groups > 0);

        if show_ungroup_zone {
            let is_ungroup_hovered =
                drag_active && current_drop_target == Some(SidebarDropTarget::Ungrouped);
            let mut ungroup_zone = view()
                .w_full()
                .rounded(px(10.0))
                .pb(px(4.0))
                .gap(px(1.5))
                .on_mouse_enter(move |_ev: &MouseEvent| {
                    if signals.drag_active.get_untracked()
                        && signals
                            .drag_payload
                            .get_untracked()
                            .is_some_and(|p| !p.is_cloud_assistant && p.has_grouped_bot)
                    {
                        signals.drop_target.set(Some(SidebarDropTarget::Ungrouped));
                    }
                })
                .on_mouse_leave(move |_ev: &MouseEvent| {
                    let should_clear = matches!(
                        signals.drop_target.get_untracked(),
                        Some(SidebarDropTarget::Ungrouped)
                            | Some(SidebarDropTarget::BotRow {
                                assign_group: Some(None),
                                ..
                            })
                    );
                    if should_clear {
                        signals.drop_target.set(None);
                    }
                });
            if is_ungroup_hovered {
                ungroup_zone = ungroup_zone.bg(with_alpha(
                    theme.primary,
                    if theme.dark { 0.14 } else { 0.10 },
                ));
            }

            if rendered_custom_groups > 0 {
                let mut label_row = view()
                    .w_full()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .pb(px(2.0))
                    .on_mouse_move(move |_ev: &MouseEvent| {
                        if signals.drag_active.get_untracked()
                            && signals
                                .drag_payload
                                .get_untracked()
                                .is_some_and(|p| !p.is_cloud_assistant && p.has_grouped_bot)
                        {
                            let next = Some(SidebarDropTarget::Ungrouped);
                            if signals.drop_target.get_untracked() != next {
                                signals.drop_target.set(next);
                            }
                        }
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr("Other Bots", "其他 Bot", "其他 Bot"))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_ungroup_hovered {
                                theme.fg
                            } else {
                                theme.fg_muted
                            }),
                    );
                if is_ungroup_hovered {
                    label_row = label_row.child(
                        view()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded_full()
                            .bg(with_alpha(theme.primary, 0.16))
                            .child(
                                text(locale.tr("Drop to ungroup", "松开移出分组", "放開移出分組"))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.primary),
                            ),
                    );
                }
                ungroup_zone = ungroup_zone.child(label_row);
            } else if !matching_rooms.is_empty() {
                ungroup_zone = ungroup_zone.child(render_section_label(
                    locale.tr("Bots", "Bots", "Bots"),
                    theme,
                ));
            }

            if ungrouped_bots.is_empty() {
                ungroup_zone = ungroup_zone.child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(9.0))
                        .bg(theme.sidebar_subtle_surface())
                        .on_mouse_move(move |_ev: &MouseEvent| {
                            if signals.drag_active.get_untracked()
                                && signals
                                    .drag_payload
                                    .get_untracked()
                                    .is_some_and(|p| !p.is_cloud_assistant && p.has_grouped_bot)
                            {
                                let next = Some(SidebarDropTarget::Ungrouped);
                                if signals.drop_target.get_untracked() != next {
                                    signals.drop_target.set(next);
                                }
                            }
                        })
                        .items_center()
                        .child(
                            text(locale.tr(
                                "Drop here to remove from group",
                                "拖到此处移出分组",
                                "拖到此處移出分組",
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_ungroup_hovered {
                                theme.primary
                            } else {
                                theme.fg_muted
                            }),
                        ),
                );
            } else {
                for s in &ungrouped_bots {
                    let is_search_hl = matches!(
                        &highlighted_hit,
                        Some(SidebarSearchHit::Bot {
                            runtime_id: None,
                            bot_id,
                        }) if bot_id == &s.bot.id
                    );
                    ungroup_zone = ungroup_zone.child(bot_row::render_bot_row(
                        s,
                        snap,
                        now_ms,
                        visible_bot_order.clone(),
                        full_bot_order.clone(),
                        Some(None),
                        &valid_group_ids,
                        multi_select_active,
                        &selected_set,
                        is_search_hl,
                        false,
                        locale,
                        theme,
                        bridge.clone(),
                        signals,
                        avatar_clock,
                    ));
                }
            }

            list_col = list_col.child(ungroup_zone);
        }
    }

    if active_category != BotSidebarCategory::All {
        return view().w_full().child(list_col);
    }

    let searching = !query.is_empty();
    let cloud_section = render_cloud_assistants_section(
        &cloud_assistant_bots,
        local_bot_total,
        searching,
        snap,
        now_ms,
        visible_bot_order.clone(),
        full_bot_order,
        &valid_group_ids,
        multi_select_active,
        &selected_set,
        &highlighted_hit,
        locale,
        theme,
        bridge.clone(),
        signals,
        avatar_clock,
    );

    let colleagues_section = render_linked_colleagues_section(
        &matching_colleagues,
        local_bot_total,
        searching,
        snap,
        &highlighted_hit,
        locale,
        theme,
        bridge,
        signals,
        avatar_clock,
    );

    let has_primary_list_items = !matching_rooms.is_empty()
        || !ungrouped_bots.is_empty()
        || !bots_by_group.is_empty()
        || (query.is_empty() && !has_extra_filters && !snap.custom_groups.is_empty());

    let mut root = view().w_full();
    if has_primary_list_items {
        root = root.child(list_col);
    }
    root.child(cloud_section).child(colleagues_section)
}

/// Renders the collapsible `云端助手` (`Cloud Assistants`) section in the `All` view.
/// Hidden completely until at least one Cloud Assistant account is connected.
#[allow(clippy::too_many_arguments)]
fn render_cloud_assistants_section(
    cloud_bots: &[&BotStatusSnapshot],
    local_bot_total: usize,
    searching: bool,
    snap: &BotSpaceSnapshot,
    now_ms: i64,
    visible_bot_order: Arc<Vec<BotId>>,
    full_bot_order: Arc<Vec<BotId>>,
    valid_group_ids: &HashSet<&str>,
    multi_select_active: bool,
    selected_set: &HashSet<&BotId>,
    highlighted_hit: &Option<SidebarSearchHit>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> AnyElement {
    if cloud_bots.is_empty() {
        return view().into_element();
    }
    let collapsed = !searching && signals.is_cloud_section_collapsed(local_bot_total);
    let header_title = locale.tr_fmt(
        "Cloud Assistants · {count}",
        "云端助手 · {count}",
        "雲端助手 · {count}",
        &[("count", cloud_bots.len().to_string())],
    );
    let b_add = bridge.clone();
    let mut section = view()
        .w_full()
        .px(px(8.0))
        .pt(px(6.0))
        .pb(px(6.0))
        .gap(px(2.0))
        .child(
            view()
                .w_full()
                .px(px(4.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .child(
                    button()
                        .on_press(move || {
                            signals.cloud_assistants_collapsed.set(Some(!collapsed));
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(24.0))
                        .px(px(4.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.sidebar_hover_surface()))
                        .child(
                            svg(if collapsed {
                                icons::chevron_right()
                            } else {
                                icons::chevron_down()
                            })
                            .size(px(11.0))
                            .text_color(theme.fg_muted),
                        )
                        .child(svg(icons::cloud()).size(px(11.5)).text_color(theme.primary))
                        .child(
                            text(header_title)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(
                    button()
                        .on_press(move || {
                            b_add.send(BotSpaceCommand::OpenCloudAssistantDialog {
                                reconnect_account_id: None,
                                connector_id: None,
                            });
                        })
                        .size(px(22.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.sidebar_hover_surface()))
                        .child(svg(icons::plus()).size(px(11.5)).text_color(theme.fg_muted)),
                ),
        );

    if !collapsed {
        for s in cloud_bots {
            let is_search_hl = matches!(
                highlighted_hit,
                Some(SidebarSearchHit::Bot {
                    runtime_id: None,
                    bot_id,
                }) if bot_id == &s.bot.id
            );
            section = section.child(bot_row::render_bot_row(
                s,
                snap,
                now_ms,
                visible_bot_order.clone(),
                full_bot_order.clone(),
                None,
                valid_group_ids,
                multi_select_active,
                selected_set,
                is_search_hl,
                false,
                locale,
                theme,
                bridge.clone(),
                signals,
                avatar_clock,
            ));
        }
    }

    section.into_element()
}

/// Renders the collapsible `Bot 互联` (`Linked Bots`) section at the bottom of
/// `All` view. Hidden completely when zero linked peers match.
#[allow(clippy::too_many_arguments)]
fn render_linked_colleagues_section(
    colleagues: &[(
        &vibex_core::PeerInstanceSummary,
        Vec<&vibex_core::DiscoverablePeerBotSummary>,
    )],
    local_bot_total: usize,
    searching: bool,
    snap: &BotSpaceSnapshot,
    highlighted_hit: &Option<SidebarSearchHit>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> AnyElement {
    if colleagues.is_empty() {
        return view().into_element();
    }

    let online_count = colleagues.iter().filter(|(p, _)| p.online).count();
    let collapsed = !searching && signals.is_colleagues_section_collapsed(local_bot_total);

    let header_title = locale.tr_fmt(
        "Linked Bots · {online} online",
        "Bot 互联 · {online} 在线",
        "Bot 互聯 · {online} 在線",
        &[("online", online_count.to_string())],
    );

    let b_add = bridge.clone();
    let mut section = view()
        .w_full()
        .px(px(8.0))
        .pt(px(6.0))
        .pb(px(12.0))
        .gap(px(5.0))
        .child(
            view()
                .w_full()
                .px(px(4.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .child(
                    button()
                        .on_press(move || {
                            signals.colleagues_collapsed.set(Some(!collapsed));
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(24.0))
                        .px(px(4.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.sidebar_hover_surface()))
                        .child(
                            svg(if collapsed {
                                icons::chevron_right()
                            } else {
                                icons::chevron_down()
                            })
                            .size(px(11.0))
                            .text_color(theme.fg_muted),
                        )
                        .child(
                            text(header_title)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(
                    button()
                        .on_press(move || {
                            b_add.send(BotSpaceCommand::OpenColleagueLinkDialog);
                        })
                        .size(px(20.0))
                        .rounded(px(5.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.sidebar_hover_surface()))
                        .child(svg(icons::plus()).size(px(11.0)).text_color(theme.fg_muted)),
                ),
        );

    if !collapsed {
        for card in render_linked_colleague_cards(
            colleagues,
            snap,
            highlighted_hit,
            locale,
            theme,
            bridge,
            signals,
            avatar_clock,
        ) {
            section = section.child(card);
        }
    }

    section.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_linked_colleague_cards(
    colleagues: &[(
        &vibex_core::PeerInstanceSummary,
        Vec<&vibex_core::DiscoverablePeerBotSummary>,
    )],
    snap: &BotSpaceSnapshot,
    highlighted_hit: &Option<SidebarSearchHit>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> Vec<AnyElement> {
    let armed_disconnect = signals.colleague_disconnect_armed.get();
    let active_peer_bot = match &snap.target {
        crate::bridge::BotSpaceViewTarget::PeerBot {
            instance_id,
            bot_id,
        } => Some((instance_id.as_str(), bot_id)),
        _ => None,
    };

    let mut cards = Vec::with_capacity(colleagues.len());
    for (peer, bots) in colleagues {
        let status_text = if peer.online {
            locale.tr("Online", "在线", "在線")
        } else {
            locale.tr("Offline", "离线", "離線")
        };
        let meta_line = status_text.to_string();
        let is_armed = armed_disconnect.as_deref() == Some(peer.instance_id.as_str());
        let initial_char = peer
            .display_name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "?".to_string());

        let iid_arm = peer.instance_id.clone();
        let mut peer_card = view()
            .w_full()
            .px(px(4.0))
            .py(px(5.0))
            .rounded(px(10.0))
            .bg(theme.sidebar_subtle_surface())
            .gap(px(4.0))
            .child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .py(px(2.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                view()
                                    .size(px(24.0))
                                    .rounded_full()
                                    .bg(theme.sidebar_selected_card())
                                    .border_1()
                                    .border_color(theme.sidebar_glass_border())
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        text(initial_char)
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg_secondary),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap(px(1.0))
                                    .child(
                                        text(peer.display_name.clone())
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(view().size(px(5.5)).rounded_full().bg(
                                                if peer.online {
                                                    theme.success
                                                } else {
                                                    theme.fg_muted
                                                },
                                            ))
                                            .child(
                                                text(meta_line)
                                                    .text_size(px(10.0))
                                                    .text_color(theme.fg_muted)
                                                    .truncate(),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        button()
                            .on_press(move || {
                                signals.colleague_disconnect_armed.set(if is_armed {
                                    None
                                } else {
                                    Some(iid_arm.clone())
                                });
                            })
                            .size(px(20.0))
                            .rounded(px(5.0))
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.sidebar_hover_surface()))
                            .child(
                                svg(icons::more_horizontal())
                                    .size(px(11.5))
                                    .text_color(theme.fg_muted),
                            ),
                    ),
            );

        if is_armed {
            let b_disc = bridge.clone();
            let iid_disc = peer.instance_id.clone();
            let prompt = locale.tr_fmt(
                "Disconnect from \"{name}\"?",
                "断开与「{name}」的互联？",
                "中斷與「{name}」的互聯？",
                &[("name", peer.display_name.clone())],
            );
            peer_card = peer_card.child(
                view()
                    .w_full()
                    .p(px(7.0))
                    .rounded(px(7.0))
                    .bg(with_alpha(theme.danger, 0.09))
                    .border_1()
                    .border_color(with_alpha(theme.danger, 0.28))
                    .gap(px(5.0))
                    .child(
                        text(prompt)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(locale.tr(
                            "Active Bot Link collaborations will cancel and this peer will lose access to your Bots.",
                            "正在进行的 Bot 互联协作将被取消，对方将无法再访问你的 Bot。",
                            "正在進行的 Bot 互聯協作將被取消，對方將無法再存取你的 Bot。",
                        ))
                        .text_size(px(10.0))
                        .text_color(theme.fg_secondary),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(5.0))
                            .child(pill_button(
                                locale.tr("Cancel", "取消", "取消"),
                                None,
                                theme.sidebar_selected_card(),
                                theme.sidebar_hover_surface(),
                                theme.fg_secondary,
                                None,
                                move || signals.colleague_disconnect_armed.set(None),
                            ))
                            .child(pill_button(
                                locale.tr("Disconnect", "断开互联", "中斷互聯"),
                                None,
                                theme.danger,
                                with_alpha(theme.danger, 0.85),
                                theme.danger_fg,
                                None,
                                move || {
                                    signals.colleague_disconnect_armed.set(None);
                                    b_disc.send(BotSpaceCommand::DisconnectColleague {
                                        instance_id: iid_disc.clone(),
                                    });
                                },
                            )),
                    ),
            );
        } else if !bots.is_empty() {
            let mut bots_col = view().w_full().gap(px(2.0));
            for remote_bot in bots {
                let b_row = bridge.clone();
                let peer_iid_row = peer.instance_id.clone();
                let rbot_id_row = remote_bot.bot_id.clone();
                let is_active_peer_bot = active_peer_bot.is_some_and(|(inst, bid)| {
                    inst == peer.instance_id.as_str() && bid == &remote_bot.bot_id
                });
                let is_search_hl = matches!(
                    highlighted_hit,
                    Some(SidebarSearchHit::PeerBot {
                        instance_id,
                        bot_id,
                    }) if instance_id == &peer.instance_id && bot_id == &remote_bot.bot_id
                );
                let remote_avatar = crate::avatar::resolve_peer_bot_avatar(
                    &format!("peer:{}:{}", peer.instance_id, remote_bot.bot_id.as_str()),
                    Some(remote_bot),
                );
                let mut bot_btn =
                    button()
                        .on_press(move || {
                            signals.close_menus();
                            signals.colleague_disconnect_armed.set(None);
                            b_row.send(BotSpaceCommand::OpenPeerBotChat {
                                instance_id: peer_iid_row.clone(),
                                bot_id: rbot_id_row.clone(),
                            });
                        })
                        .w_full()
                        .px(px(6.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(if is_active_peer_bot {
                            theme.sidebar_glass_border()
                        } else {
                            Hsla::transparent_black()
                        })
                        .bg(if is_active_peer_bot {
                            theme.sidebar_selected_card()
                        } else if is_search_hl {
                            theme.sidebar_hover_surface()
                        } else {
                            Hsla::transparent_black()
                        })
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .ease_out()
                        .active(|s| s.scale(0.99))
                        .hover(move |s| {
                            s.bg(if is_active_peer_bot {
                                theme.sidebar_selected_card()
                            } else {
                                theme.sidebar_hover_surface()
                            })
                        })
                        .child(view().flex_shrink_0().child(
                            crate::avatar::bot_avatar_live_passive(
                                &format!(
                                    "sidebar-peer:{}:{}",
                                    peer.instance_id,
                                    remote_bot.bot_id.as_str()
                                ),
                                &remote_avatar,
                                if !peer.online || remote_bot.paused {
                                    vibex_core::BotExpressionState::Paused
                                } else {
                                    vibex_core::BotExpressionState::Idle
                                },
                                24.0,
                                theme.dark,
                                false,
                                avatar_clock,
                            ),
                        ))
                        .child(
                            text(remote_bot.name.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .font_weight(if is_active_peer_bot {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_active_peer_bot {
                                    theme.fg
                                } else {
                                    theme.fg_secondary
                                })
                                .truncate(),
                        );

                if !peer.online || remote_bot.paused {
                    bot_btn = bot_btn.opacity(0.68);
                }
                if remote_bot.paused {
                    bot_btn = bot_btn.child(
                        view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(3.0))
                            .child(
                                svg(icons::pause())
                                    .size(px(10.0))
                                    .text_color(theme.fg_muted),
                            )
                            .child(
                                text(locale.tr("Paused", "已暂停", "已暫停"))
                                    .text_size(px(10.0))
                                    .text_color(theme.fg_muted),
                            ),
                    );
                }

                bots_col = bots_col.child(bot_btn);
            }
            peer_card = peer_card.child(bots_col);
        } else if peer.online {
            peer_card = peer_card.child(
                view().w_full().px(px(6.0)).py(px(3.0)).child(
                    text(locale.tr(
                        "No Bots enabled for Bot Link yet",
                        "对方暂未开启互联 Bot",
                        "對方暫未開啟互聯 Bot",
                    ))
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted),
                ),
            );
        }

        cards.push(peer_card.into_element());
    }
    cards
}

#[allow(clippy::too_many_arguments)]
fn render_non_focal_tab_body(
    snap: &BotSpaceSnapshot,
    section: &BotRuntimeSectionSnapshot,
    now_ms: i64,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let query_raw = signals.search_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let tabs = compute_sidebar_category_tabs(snap);
    let active_category = resolve_effective_category(signals.active_category.get(), &tabs);
    let hide_paused = signals.hide_paused.get();
    let active_only = signals.active_only.get();
    let has_extra_filters = hide_paused || active_only;
    let active_sort = snap.sort_mode;
    let highlighted_hit = active_search_highlight_target(snap, signals);

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        section.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let mut matching_bots: Vec<&BotStatusSnapshot> = if !matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Bots | BotSidebarCategory::Cloud
    ) {
        Vec::new()
    } else {
        section
            .statuses
            .iter()
            .filter(|s| {
                if !bot_matches_category(s, active_category)
                    || !bot_passes_extra_filters(s, hide_paused, active_only)
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                let tag_hit = section
                    .bot_tags
                    .get(&s.bot.id)
                    .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                s.bot.name.to_ascii_lowercase().contains(&query)
                    || s.bot.description.to_ascii_lowercase().contains(&query)
                    || tag_hit
            })
            .collect()
    };
    sort_section_bots(&mut matching_bots, section, active_sort);

    let mut matching_rooms: Vec<&BotRoomRecord> = if !matches!(
        active_category,
        BotSidebarCategory::All | BotSidebarCategory::Groups
    ) {
        Vec::new()
    } else {
        section
            .rooms
            .iter()
            .filter(|r| {
                let unread = if section.is_online {
                    section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
                } else {
                    0
                };
                room_passes_extra_filters(unread, active_only)
                    && (query.is_empty() || r.title.to_ascii_lowercase().contains(&query))
            })
            .collect()
    };
    sort_rooms(&mut matching_rooms, active_sort);

    let valid_group_ids: HashSet<&str> = section
        .custom_groups
        .iter()
        .map(|g| g.id.as_str())
        .collect();
    let mut bots_by_group: HashMap<&str, Vec<&BotStatusSnapshot>> = HashMap::new();
    let mut ungrouped_bots: Vec<&BotStatusSnapshot> = Vec::new();
    for s in &matching_bots {
        if let Some(gid) = section
            .bot_group_assignments
            .get(&s.bot.id)
            .map(|g| g.as_str())
            .filter(|gid| valid_group_ids.contains(gid))
        {
            bots_by_group.entry(gid).or_default().push(s);
        } else {
            ungrouped_bots.push(s);
        }
    }

    let mut list_col = view().w_full().px(px(8.0)).pb(px(16.0)).gap(px(3.0));
    if let Some(banner) =
        groups::render_runtime_status_banner(section, locale, theme, bridge.clone())
    {
        list_col = list_col.child(view().w_full().pb(px(4.0)).child(banner));
    }

    let has_any_visible = !matching_bots.is_empty()
        || !matching_rooms.is_empty()
        || (query.is_empty()
            && !has_extra_filters
            && matches!(
                active_category,
                BotSidebarCategory::All | BotSidebarCategory::Bots
            )
            && !section.custom_groups.is_empty());

    if !has_any_visible {
        if active_category != BotSidebarCategory::All && !query.is_empty() {
            let all_hits = collect_visible_search_hits(
                snap,
                &query_raw,
                BotSidebarCategory::All,
                hide_paused,
                active_only,
                active_sort,
            )
            .len();
            if all_hits > 0 {
                list_col = list_col.child(render_cross_tab_search_empty(
                    active_category,
                    all_hits,
                    locale,
                    theme,
                    signals,
                ));
                return view().w_full().child(list_col);
            }
        }
        let rt_empty = section.runtime_id.clone();
        let b_empty = bridge;
        let can_create = section.is_online && query.is_empty();
        let mut empty = view()
            .w_full()
            .py(px(32.0))
            .px(px(16.0))
            .items_center()
            .gap(px(10.0))
            .child(
                view()
                    .size(px(44.0))
                    .rounded_full()
                    .bg(theme.sidebar_subtle_surface())
                    .items_center()
                    .justify_center()
                    .child(
                        svg(if active_category == BotSidebarCategory::Groups {
                            icons::users()
                        } else {
                            icons::sparkles()
                        })
                        .size(px(20.0))
                        .text_color(theme.primary),
                    ),
            )
            .child(
                text(if !query.is_empty() || has_extra_filters {
                    locale.tr("No matches", "没有匹配结果", "沒有符合的結果")
                } else if active_category == BotSidebarCategory::Groups {
                    locale.tr("No groups yet", "还没有群聊", "還沒有群聊")
                } else {
                    locale.tr("No Bots yet", "还没有 Bot", "還沒有 Bot")
                })
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
            );
        if can_create {
            if active_category == BotSidebarCategory::Groups {
                empty = empty.child(pill_button(
                    locale.tr("New Group Chat", "新建群聊", "新建群聊"),
                    Some(icons::users()),
                    theme.primary,
                    theme.primary,
                    theme.primary_fg,
                    None,
                    move || {
                        b_empty.send(BotSpaceCommand::OpenNewGroupForRuntime {
                            runtime_id: rt_empty.clone(),
                        });
                    },
                ));
            } else {
                empty = empty.child(pill_button(
                    locale.tr("New Bot", "新建 Bot", "新建 Bot"),
                    Some(icons::plus()),
                    theme.primary,
                    theme.primary,
                    theme.primary_fg,
                    None,
                    move || {
                        b_empty.send(BotSpaceCommand::OpenCreateBotForRuntime {
                            runtime_id: rt_empty.clone(),
                        });
                    },
                ));
            }
        }
        list_col = list_col.child(empty);
    } else {
        if !matching_rooms.is_empty() {
            if active_category == BotSidebarCategory::Groups {
                let rt_group = section.runtime_id.clone();
                let b_group = bridge.clone();
                let summary = locale.tr_fmt(
                    "{count} groups",
                    "{count} 个群聊",
                    "{count} 個群聊",
                    &[("count", matching_rooms.len().to_string())],
                );
                list_col = list_col.child(render_category_subbar(
                    summary,
                    (section.is_online && section.statuses.len() >= 2)
                        .then(|| locale.tr("New group", "新建群聊", "新建群聊")),
                    theme,
                    move || {
                        b_group.send(BotSpaceCommand::OpenNewGroupForRuntime {
                            runtime_id: rt_group.clone(),
                        });
                    },
                ));
            } else {
                list_col = list_col.child(render_section_label(
                    locale.tr("Groups", "群聊", "群聊"),
                    theme,
                ));
            }
            for r in &matching_rooms {
                let is_search_hl = matches!(
                    &highlighted_hit,
                    Some(SidebarSearchHit::Room {
                        runtime_id: Some(rt),
                        room_id,
                    }) if rt == &section.runtime_id && room_id == &r.id
                );
                list_col = list_col.child(bot_row::render_mirrored_room_row(
                    &section.runtime_id,
                    r,
                    section,
                    now_ms,
                    &status_by_id,
                    is_search_hl,
                    false,
                    locale,
                    theme,
                    bridge.clone(),
                    signals,
                ));
            }
        }
        if matches!(
            active_category,
            BotSidebarCategory::All | BotSidebarCategory::Bots | BotSidebarCategory::Cloud
        ) {
            let mut rendered_custom_groups = 0usize;
            for group in &section.custom_groups {
                let members = bots_by_group
                    .get(group.id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if (!query.is_empty() || has_extra_filters) && members.is_empty() {
                    continue;
                }
                rendered_custom_groups += 1;
                let is_expanded = !group.collapsed || !query.is_empty();
                let mut group_zone = view().w_full().pb(px(2.0)).gap(px(1.5)).child(
                    groups::render_mirrored_custom_group_header(
                        group,
                        members.len(),
                        is_expanded,
                        section.is_online,
                        theme,
                    ),
                );
                if is_expanded {
                    for s in members {
                        let is_search_hl = matches!(
                            &highlighted_hit,
                            Some(SidebarSearchHit::Bot {
                                runtime_id: Some(rt),
                                bot_id,
                            }) if rt == &section.runtime_id && bot_id == &s.bot.id
                        );
                        group_zone = group_zone.child(bot_row::render_mirrored_bot_row(
                            &section.runtime_id,
                            s,
                            section,
                            snap.topic_sort_mode,
                            now_ms,
                            is_search_hl,
                            false,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                            avatar_clock,
                        ));
                    }
                }
                list_col = list_col.child(group_zone);
            }

            if !ungrouped_bots.is_empty() {
                if rendered_custom_groups > 0 {
                    list_col = list_col.child(render_section_label(
                        locale.tr("Other Bots", "其他 Bot", "其他 Bot"),
                        theme,
                    ));
                } else if !matching_rooms.is_empty() {
                    list_col = list_col.child(render_section_label(
                        locale.tr("Bots", "Bots", "Bots"),
                        theme,
                    ));
                }
                for s in &ungrouped_bots {
                    let is_search_hl = matches!(
                        &highlighted_hit,
                        Some(SidebarSearchHit::Bot {
                            runtime_id: Some(rt),
                            bot_id,
                        }) if rt == &section.runtime_id && bot_id == &s.bot.id
                    );
                    list_col = list_col.child(bot_row::render_mirrored_bot_row(
                        &section.runtime_id,
                        s,
                        section,
                        snap.topic_sort_mode,
                        now_ms,
                        is_search_hl,
                        false,
                        locale,
                        theme,
                        bridge.clone(),
                        signals,
                        avatar_clock,
                    ));
                }
            }
        }
    }

    view().w_full().child(list_col)
}

fn render_grouped_multi_instance_body(
    snap: &BotSpaceSnapshot,
    now_ms: i64,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let query_raw = signals.search_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let tabs = compute_sidebar_category_tabs(snap);
    let active_category = resolve_effective_category(signals.active_category.get(), &tabs);
    let hide_paused = signals.hide_paused.get();
    let active_only = signals.active_only.get();
    let active_sort = snap.sort_mode;
    let highlighted_hit = active_search_highlight_target(snap, signals);

    let focal_status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let valid_group_ids: HashSet<&str> = snap.custom_groups.iter().map(|g| g.id.as_str()).collect();
    let empty_selected: HashSet<&BotId> = HashSet::new();

    let runtime_drag_active = signals.runtime_drag_active.get();
    let dragging_runtime_id = runtime_drag_active
        .then(|| {
            signals
                .runtime_drag_payload
                .get_untracked()
                .map(|p| p.runtime_id)
        })
        .flatten();
    let current_runtime_drop = runtime_drag_active
        .then(|| signals.runtime_drop_target.get())
        .flatten();

    let mut sections_col = view().w_full().px(px(8.0)).pb(px(16.0)).gap(px(8.0));
    let mut visible_runtime_ids: Vec<String> = Vec::new();
    let mut prepared_sections = Vec::new();

    for section in &snap.runtime_sections {
        let mut matching_bots: Vec<&BotStatusSnapshot> = if !matches!(
            active_category,
            BotSidebarCategory::All | BotSidebarCategory::Bots | BotSidebarCategory::Cloud
        ) {
            Vec::new()
        } else {
            let source: &[BotStatusSnapshot] = if section.is_focal {
                snap.statuses.as_slice()
            } else {
                section.statuses.as_slice()
            };
            source
                .iter()
                .filter(|s| {
                    if !bot_matches_category(s, active_category)
                        || !bot_passes_extra_filters(s, hide_paused, active_only)
                    {
                        return false;
                    }
                    if query.is_empty() {
                        return true;
                    }
                    let tag_hit = if section.is_focal {
                        snap.bot_tags.get(&s.bot.id)
                    } else {
                        section.bot_tags.get(&s.bot.id)
                    }
                    .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                    s.bot.name.to_ascii_lowercase().contains(&query)
                        || s.bot.description.to_ascii_lowercase().contains(&query)
                        || tag_hit
                })
                .collect()
        };
        if section.is_focal {
            sort_bots(&mut matching_bots, snap, active_sort);
        } else {
            sort_section_bots(&mut matching_bots, section, active_sort);
        }

        let mut matching_rooms: Vec<&BotRoomRecord> = if !matches!(
            active_category,
            BotSidebarCategory::All | BotSidebarCategory::Groups
        ) {
            Vec::new()
        } else {
            let source: &[BotRoomRecord] = if section.is_focal {
                snap.rooms.as_slice()
            } else {
                section.rooms.as_slice()
            };
            source
                .iter()
                .filter(|r| {
                    let unread = if section.is_focal {
                        snap.room_unread_counts.get(&r.id).copied().unwrap_or(0)
                    } else if section.is_online {
                        section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
                    } else {
                        0
                    };
                    room_passes_extra_filters(unread, active_only)
                        && (query.is_empty() || r.title.to_ascii_lowercase().contains(&query))
                })
                .collect()
        };
        sort_rooms(&mut matching_rooms, active_sort);

        if (!query.is_empty()
            || hide_paused
            || active_only
            || active_category != BotSidebarCategory::All)
            && matching_bots.is_empty()
            && matching_rooms.is_empty()
        {
            continue;
        }
        visible_runtime_ids.push(section.runtime_id.clone());
        prepared_sections.push((section, matching_bots, matching_rooms));
    }

    let can_reorder = visible_runtime_ids.len() > 1 && query.is_empty();
    let any_rendered = !prepared_sections.is_empty();

    for (section, matching_bots, matching_rooms) in prepared_sections {
        let total_items = if section.is_focal {
            snap.statuses.len() + snap.rooms.len()
        } else {
            section.statuses.len() + section.rooms.len()
        };
        let is_expanded = !section.collapsed || !query.is_empty();
        let is_dragging_self = dragging_runtime_id.as_deref() == Some(section.runtime_id.as_str());
        let drop_after = current_runtime_drop
            .as_ref()
            .filter(|t| t.runtime_id == section.runtime_id)
            .map(|t| t.after);

        let mut section_box =
            view()
                .relative()
                .w_full()
                .gap(px(5.0))
                .child(
                    view()
                        .w_full()
                        .px(px(4.0))
                        .child(groups::render_runtime_section_header(
                            section,
                            total_items,
                            is_expanded,
                            can_reorder,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                        )),
                );
        if is_dragging_self {
            section_box = section_box.opacity(0.45);
        }
        if can_reorder {
            let visible_for_move = visible_runtime_ids.clone();
            let target_rt_id = section.runtime_id.clone();
            section_box = section_box.on_mouse_move(move |ev: &MouseEvent| {
                if !signals.runtime_drag_active.get_untracked() {
                    return;
                }
                let Some(payload) = signals.runtime_drag_payload.get_untracked() else {
                    return;
                };
                let in_header = ev.position.y.0 < 30.0;
                let prefer_after = if in_header {
                    ev.position.y.0 >= 15.0
                } else {
                    true
                };
                let next = resolve_runtime_section_drop_target(
                    &visible_for_move,
                    &payload.runtime_id,
                    &target_rt_id,
                    prefer_after,
                    in_header,
                );
                if signals.runtime_drop_target.get_untracked() != next {
                    signals.runtime_drop_target.set(next);
                }
            });
        }
        if let Some(after) = drop_after {
            let mut line = view()
                .absolute()
                .left(px(4.0))
                .right(px(4.0))
                .h(px(2.0))
                .rounded_full()
                .bg(theme.primary)
                .pointer_events(PointerEvents::None);
            line = if after {
                line.bottom(px(-2.0))
            } else {
                line.top(px(-2.0))
            };
            section_box = section_box.child(line);
        }

        if is_expanded {
            let mut body = view().w_full().gap(px(1.5));
            if let Some(banner) =
                groups::render_runtime_status_banner(section, locale, theme, bridge.clone())
            {
                body = body.child(banner);
            }

            if matching_rooms.is_empty() && matching_bots.is_empty() {
                if section.is_online {
                    let rt_create = section.runtime_id.clone();
                    let b_create_empty = bridge.clone();
                    body = body.child(
                        view()
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr("No Bots yet", "暂无 Bot", "尚無 Bot"))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_muted),
                            )
                            .child(
                                button()
                                    .on_press(move || {
                                        b_create_empty.send(
                                            BotSpaceCommand::OpenCreateBotForRuntime {
                                                runtime_id: rt_create.clone(),
                                            },
                                        );
                                    })
                                    .h(px(22.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(theme.sidebar_subtle_surface())
                                    .hover(move |s| s.bg(theme.sidebar_hover_surface()))
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .child(
                                        text(locale.tr("New Bot", "新建 Bot", "新建 Bot"))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg_secondary),
                                    ),
                            ),
                    );
                }
            } else if section.is_focal {
                let visible_order = Arc::new(
                    matching_bots
                        .iter()
                        .map(|s| s.bot.id.clone())
                        .collect::<Vec<_>>(),
                );
                let full_bot_order = Arc::new(compute_full_rendered_bot_order(snap));
                if !matching_rooms.is_empty() {
                    body = body.child(render_section_label(
                        locale.tr("Groups", "群聊", "群聊"),
                        theme,
                    ));
                    for r in &matching_rooms {
                        let is_search_hl = matches!(
                            &highlighted_hit,
                            Some(SidebarSearchHit::Room {
                                runtime_id: None,
                                room_id,
                            }) if room_id == &r.id
                        );
                        let is_pinned = snap
                            .pinned_keys
                            .iter()
                            .any(|k| k.strip_prefix("room:") == Some(r.id.as_str()));
                        body = body.child(bot_row::render_room_row(
                            r,
                            snap,
                            now_ms,
                            &focal_status_by_id,
                            is_search_hl,
                            is_pinned,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                        ));
                    }
                }
                if !matching_bots.is_empty() {
                    if !matching_rooms.is_empty() {
                        body = body.child(render_section_label(
                            locale.tr("Bots", "Bots", "Bots"),
                            theme,
                        ));
                    }
                    for s in &matching_bots {
                        let is_search_hl = matches!(
                            &highlighted_hit,
                            Some(SidebarSearchHit::Bot {
                                runtime_id: None,
                                bot_id,
                            }) if bot_id == &s.bot.id
                        );
                        let is_pinned = snap
                            .pinned_keys
                            .iter()
                            .any(|k| k.strip_prefix("bot:") == Some(s.bot.id.as_str()));
                        body = body.child(bot_row::render_bot_row(
                            s,
                            snap,
                            now_ms,
                            visible_order.clone(),
                            full_bot_order.clone(),
                            None,
                            &valid_group_ids,
                            false,
                            &empty_selected,
                            is_search_hl,
                            is_pinned,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                            avatar_clock,
                        ));
                    }
                }
            } else {
                let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
                    section.statuses.iter().map(|s| (&s.bot.id, s)).collect();
                if !matching_rooms.is_empty() {
                    body = body.child(render_section_label(
                        locale.tr("Groups", "群聊", "群聊"),
                        theme,
                    ));
                    for r in &matching_rooms {
                        let is_search_hl = matches!(
                            &highlighted_hit,
                            Some(SidebarSearchHit::Room {
                                runtime_id: Some(rt),
                                room_id,
                            }) if rt == &section.runtime_id && room_id == &r.id
                        );
                        let is_pinned = section
                            .pinned_keys
                            .iter()
                            .any(|k| k.strip_prefix("room:") == Some(r.id.as_str()));
                        body = body.child(bot_row::render_mirrored_room_row(
                            &section.runtime_id,
                            r,
                            section,
                            now_ms,
                            &status_by_id,
                            is_search_hl,
                            is_pinned,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                        ));
                    }
                }
                if !matching_bots.is_empty() {
                    if !matching_rooms.is_empty() {
                        body = body.child(render_section_label(
                            locale.tr("Bots", "Bots", "Bots"),
                            theme,
                        ));
                    }
                    for s in &matching_bots {
                        let is_search_hl = matches!(
                            &highlighted_hit,
                            Some(SidebarSearchHit::Bot {
                                runtime_id: Some(rt),
                                bot_id,
                            }) if rt == &section.runtime_id && bot_id == &s.bot.id
                        );
                        let is_pinned = section
                            .pinned_keys
                            .iter()
                            .any(|k| k.strip_prefix("bot:") == Some(s.bot.id.as_str()));
                        body = body.child(bot_row::render_mirrored_bot_row(
                            &section.runtime_id,
                            s,
                            section,
                            snap.topic_sort_mode,
                            now_ms,
                            is_search_hl,
                            is_pinned,
                            locale,
                            theme,
                            bridge.clone(),
                            signals,
                            avatar_clock,
                        ));
                    }
                }
            }

            section_box = section_box.child(body);
        }

        sections_col = sections_col.child(section_box);
    }

    if can_reorder
        && runtime_drag_active
        && let Some(last_rt_id) = visible_runtime_ids.last().cloned()
    {
        let visible_trailing = visible_runtime_ids.clone();
        sections_col = sections_col.child(view().w_full().min_h(px(28.0)).on_mouse_move(
            move |_ev: &MouseEvent| {
                if !signals.runtime_drag_active.get_untracked() {
                    return;
                }
                let Some(payload) = signals.runtime_drag_payload.get_untracked() else {
                    return;
                };
                let next = resolve_runtime_section_drop_target(
                    &visible_trailing,
                    &payload.runtime_id,
                    &last_rt_id,
                    true,
                    false,
                );
                if signals.runtime_drop_target.get_untracked() != next {
                    signals.runtime_drop_target.set(next);
                }
            },
        ));
    }

    if !any_rendered {
        if active_category != BotSidebarCategory::All && !query.is_empty() {
            let all_hits = collect_visible_search_hits(
                snap,
                &query_raw,
                BotSidebarCategory::All,
                hide_paused,
                active_only,
                active_sort,
            )
            .len();
            if all_hits > 0 {
                sections_col = sections_col.child(render_cross_tab_search_empty(
                    active_category,
                    all_hits,
                    locale,
                    theme,
                    signals,
                ));
                return sections_col;
            }
        }
        sections_col = sections_col.child(
            view()
                .w_full()
                .py(px(32.0))
                .px(px(16.0))
                .items_center()
                .gap(px(8.0))
                .child(
                    text(locale.tr("No matches", "没有匹配结果", "沒有符合的結果"))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted),
                ),
        );
    }

    sections_col
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentDelegationId, AgentSessionSafety, AgentSessionState, BotAutonomyPreset, BotAvatar,
        BotExecutionPolicy, BotExpressionState, BotLookAroundConfig, BotManagedSessionOrigin,
        BotManagedSessionState, BotManagedSessionSummary, BotMemoryConfig, BotNeedsYouEntry,
        BotRecord, BotReplyStyle, BotWait, BotWaitId, BotWaitKind, BotWaitStatus, BotWorkerSummary,
        ProjectId, SessionToolSettings, WorkspaceId, WorkspaceMode,
    };

    fn bid(s: &str) -> BotId {
        BotId::parse(format!("bot_{s}")).expect("valid bot id")
    }

    fn make_bot_status(id: &str, name: &str, updated_at_ms: i64) -> BotStatusSnapshot {
        let bot = BotRecord {
            id: bid(id),
            slug: format!("bot-{id}"),
            name: name.to_string(),
            description: String::new(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::default(),
            soul: String::new(),
            soul_sha256: String::new(),
            paused: false,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::default(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::default(),
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: None,
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
            created_at_ms: updated_at_ms,
            updated_at_ms,
            archived_at_ms: None,
        };
        BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            pending_offers: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: String::new(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            managed_sessions: Vec::new(),
        }
    }

    fn make_bot_status_with_times(
        id: &str,
        name: &str,
        created_at_ms: i64,
        updated_at_ms: i64,
    ) -> BotStatusSnapshot {
        let mut status = make_bot_status(id, name, updated_at_ms);
        status.bot.created_at_ms = created_at_ms;
        status
    }

    fn make_room(id: &str, title: &str, created_at_ms: i64, updated_at_ms: i64) -> BotRoomRecord {
        BotRoomRecord {
            id: id.to_string(),
            group_id: None,
            title: title.to_string(),
            member_bot_ids: vec![bid("b1"), bid("b2")],
            member_refs: Vec::new(),
            lead_bot_id: bid("b1"),
            reply_mode: vibex_core::BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: None,
            created_at_ms,
            updated_at_ms,
        }
    }

    #[test]
    fn sort_bots_defaults_to_created_ascending_and_ignores_activity_jumps() {
        let b1 = make_bot_status_with_times("b1", "Alpha", 1_000, 1_000);
        let b2 = make_bot_status_with_times("b2", "Beta", 2_000, 9_000);
        let b3 = make_bot_status_with_times("b3", "Gamma", 3_000, 5_000);

        let mut snap = BotSpaceSnapshot::default();
        snap.bot_last_activity_ms.insert(bid("b3"), 50_000);

        let mut list = vec![&b3, &b1, &b2];
        sort_bots(&mut list, &snap, BotSidebarSort::default());
        let ids: Vec<&str> = list.iter().map(|s| s.bot.id.as_str()).collect();
        assert_eq!(ids, vec!["bot_b1", "bot_b2", "bot_b3"]);
    }

    #[test]
    fn sort_bots_supports_manual_name_and_updated_modes() {
        let b1 = make_bot_status_with_times("b1", "zeta", 1_000, 1_000);
        let b2 = make_bot_status_with_times("b2", "Alpha", 2_000, 8_000);
        let b3 = make_bot_status_with_times("b3", "beta", 3_000, 3_000);
        let b4 = make_bot_status_with_times("b4", "Delta", 4_000, 2_000);

        let mut snap = BotSpaceSnapshot::default();
        snap.bot_last_activity_ms.insert(bid("b3"), 20_000);
        snap.bot_order = vec![bid("b4"), bid("b2")];

        // Manual: listed bots first in persisted order, unknown/new bots follow by created ASC.
        let mut manual = vec![&b1, &b2, &b3, &b4];
        sort_bots(&mut manual, &snap, BotSidebarSort::Manual);
        assert_eq!(
            manual.iter().map(|s| s.bot.id.as_str()).collect::<Vec<_>>(),
            vec!["bot_b4", "bot_b2", "bot_b1", "bot_b3"]
        );

        // Name: case-insensitive ASC -> created_at_ms ASC -> id ASC.
        let mut by_name = vec![&b1, &b2, &b3, &b4];
        sort_bots(&mut by_name, &snap, BotSidebarSort::Name);
        assert_eq!(
            by_name
                .iter()
                .map(|s| s.bot.id.as_str())
                .collect::<Vec<_>>(),
            vec!["bot_b2", "bot_b3", "bot_b4", "bot_b1"]
        );

        // Updated: latest activity timestamp DESC -> name ASC -> id ASC.
        let mut by_updated = vec![&b1, &b2, &b3, &b4];
        sort_bots(&mut by_updated, &snap, BotSidebarSort::Updated);
        assert_eq!(
            by_updated
                .iter()
                .map(|s| s.bot.id.as_str())
                .collect::<Vec<_>>(),
            vec!["bot_b3", "bot_b2", "bot_b4", "bot_b1"]
        );
    }

    #[test]
    fn sort_rooms_supports_created_manual_fallback_name_and_updated() {
        let r1 = make_room("r1", "zeta room", 1_000, 2_000);
        let r2 = make_room("r2", "Alpha room", 2_000, 9_000);
        let r3 = make_room("r3", "beta room", 3_000, 5_000);

        let mut created = vec![&r3, &r1, &r2];
        sort_rooms(&mut created, BotSidebarSort::Created);
        assert_eq!(
            created.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["r1", "r2", "r3"]
        );

        // Manual falls back cleanly to Created ASC.
        let mut manual = vec![&r3, &r1, &r2];
        sort_rooms(&mut manual, BotSidebarSort::Manual);
        assert_eq!(
            manual.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["r1", "r2", "r3"]
        );

        let mut by_name = vec![&r1, &r2, &r3];
        sort_rooms(&mut by_name, BotSidebarSort::Name);
        assert_eq!(
            by_name.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["r2", "r3", "r1"]
        );

        let mut by_updated = vec![&r1, &r2, &r3];
        sort_rooms(&mut by_updated, BotSidebarSort::Updated);
        assert_eq!(
            by_updated.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["r2", "r3", "r1"]
        );
    }

    #[test]
    fn sort_bot_topics_pins_home_folds_archived_and_supports_all_modes() {
        let mut main = make_topic("session_main", "Alpha Home", true, None);
        main.created_at_ms = 100;
        main.updated_at_ms = 100;

        let mut active_old = make_topic("session_a", "Zebra task", false, None);
        active_old.created_at_ms = 200;
        active_old.updated_at_ms = 9_000;

        let mut active_new = make_topic("session_b", "alpha task", false, None);
        active_new.created_at_ms = 500;
        active_new.updated_at_ms = 500;

        let mut arch_old = make_topic("session_c", "Old archive", false, Some(800));
        arch_old.created_at_ms = 150;
        arch_old.updated_at_ms = 9_500;

        let mut arch_new = make_topic("session_d", "Beta archive", false, Some(900));
        arch_new.created_at_ms = 400;
        arch_new.updated_at_ms = 400;

        let base = vec![arch_old, active_old, main, arch_new, active_new];

        // Default Created DESC: main pinned first, newest active subtopic first
        // (immune to older topic receiving a newer reply), archived sorted at bottom.
        let mut created = base.clone();
        sort_bot_topics(
            &mut created,
            "Alpha",
            BotSpaceLocale::En,
            BotTopicSort::Created,
        );
        assert_eq!(
            created
                .iter()
                .map(|t| t.session_id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "session_main",
                "session_b",
                "session_a",
                "session_d",
                "session_c"
            ]
        );

        // Updated DESC: main still first, active sorted by updated_at_ms DESC, archived at bottom.
        let mut updated = base.clone();
        sort_bot_topics(
            &mut updated,
            "Alpha",
            BotSpaceLocale::En,
            BotTopicSort::Updated,
        );
        assert_eq!(
            updated
                .iter()
                .map(|t| t.session_id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "session_main",
                "session_a",
                "session_b",
                "session_c",
                "session_d"
            ]
        );

        // Name ASC: main still first, active & archived sorted by resolved display title.
        let mut by_name = base.clone();
        sort_bot_topics(
            &mut by_name,
            "Alpha",
            BotSpaceLocale::En,
            BotTopicSort::Name,
        );
        assert_eq!(
            by_name
                .iter()
                .map(|t| t.session_id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "session_main",
                "session_b",
                "session_a",
                "session_d",
                "session_c"
            ]
        );

        // BotSpaceSnapshot::sorted_topics_for_bot (used by collapsed-sidebar Topics popover)
        // matches sort_bot_topics across all modes.
        let bot_id = bid("alpha");
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::En,
            topic_sort_mode: BotTopicSort::Created,
            ..Default::default()
        };
        snap.bot_topics.insert(bot_id.clone(), base);
        assert_eq!(
            snap.sorted_topics_for_bot(&bot_id, "Alpha")
                .iter()
                .map(|t| t.session_id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "session_main",
                "session_b",
                "session_a",
                "session_d",
                "session_c"
            ]
        );
        snap.topic_sort_mode = BotTopicSort::Updated;
        assert_eq!(
            snap.sorted_topics_for_bot(&bot_id, "Alpha")
                .iter()
                .map(|t| t.session_id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "session_main",
                "session_a",
                "session_b",
                "session_c",
                "session_d"
            ]
        );
    }

    #[test]
    fn compute_reordered_bot_ids_and_drop_target_handle_single_multi_and_cross_group() {
        let rendered = vec![bid("b1"), bid("b2"), bid("b3"), bid("b4")];
        let existing = vec![bid("b1"), bid("b_hidden")];

        // Move b4 before b2: anchors b1, b2, b3 in place and preserves b_hidden at tail.
        let moved =
            compute_reordered_bot_ids(&rendered, &existing, &[bid("b4")], &bid("b2"), false);
        assert_eq!(
            moved,
            vec![bid("b1"), bid("b4"), bid("b2"), bid("b3"), bid("b_hidden")]
        );

        // Multi-select drag [b4, b2] after b1 preserves visual order [b2, b4].
        let moved_multi =
            compute_reordered_bot_ids(&rendered, &[], &[bid("b4"), bid("b2")], &bid("b1"), true);
        assert_eq!(
            moved_multi,
            vec![bid("b1"), bid("b2"), bid("b4"), bid("b3")]
        );

        // Self-drop is rejected.
        assert_eq!(
            resolve_bot_row_drop_target(
                &rendered,
                &[],
                &[bid("b2")],
                &bid("b2"),
                Some(None),
                true,
                false,
                true,
            ),
            None
        );

        // Same-group adjacent no-op edge flips to the active edge when allow_flip is true.
        assert_eq!(
            resolve_bot_row_drop_target(
                &rendered,
                &[],
                &[bid("b1")],
                &bid("b2"),
                Some(Some("grp-1".to_string())),
                true,
                false,
                true,
            ),
            Some(SidebarDropTarget::BotRow {
                target_bot_id: bid("b2"),
                after: true,
                assign_group: Some(Some("grp-1".to_string())),
            })
        );

        // Cross-group drop onto adjacent row keeps prefer_after because it reassigns group.
        assert_eq!(
            resolve_bot_row_drop_target(
                &rendered,
                &[],
                &[bid("b1")],
                &bid("b2"),
                Some(Some("grp-2".to_string())),
                false,
                false,
                true,
            ),
            Some(SidebarDropTarget::BotRow {
                target_bot_id: bid("b2"),
                after: false,
                assign_group: Some(Some("grp-2".to_string())),
            })
        );
    }

    #[test]
    fn compute_full_rendered_bot_order_uses_flat_order_in_grouped_multi_instance_mode() {
        let b_ungrouped = make_bot_status_with_times("u1", "EarlyUngrouped", 1_000, 1_000);
        let mut b_cloud = make_bot_status_with_times("c1", "MidCloud", 2_000, 2_000);
        b_cloud.bot.backing_kind = vibex_core::BotBackingKind::CloudAssistant;
        let b_grouped = make_bot_status_with_times("g1", "LateGrouped", 3_000, 3_000);

        let mut snap = BotSpaceSnapshot {
            statuses: vec![b_grouped.clone(), b_cloud.clone(), b_ungrouped.clone()],
            sort_mode: BotSidebarSort::Created,
            custom_groups: vec![crate::bridge::BotSidebarGroup {
                id: "grp-1".to_string(),
                name: "Team".to_string(),
                collapsed: false,
            }],
            bot_group_assignments: HashMap::from([(b_grouped.bot.id.clone(), "grp-1".to_string())]),
            ..Default::default()
        };

        // Single-instance mode partitions: custom_groups -> ungrouped -> cloud.
        assert_eq!(
            compute_full_rendered_bot_order(&snap),
            vec![bid("g1"), bid("u1"), bid("c1")]
        );

        // Multi-instance Grouped mode renders focal Bots as one flat sorted list.
        snap.multi_instance_mode = BotSidebarMultiInstanceMode::Grouped;
        snap.runtime_sections = vec![BotRuntimeSectionSnapshot {
            runtime_id: "local".to_string(),
            display_name: "Local".to_string(),
            is_local: true,
            is_focal: true,
            is_online: true,
            statuses: snap.statuses.clone(),
            ..Default::default()
        }];
        assert_eq!(
            compute_full_rendered_bot_order(&snap),
            vec![bid("u1"), bid("c1"), bid("g1")]
        );
    }

    #[test]
    fn drag_payload_bot_ids_for_partition_splits_mixed_regular_and_cloud_selection() {
        let selected = vec![bid("r1"), bid("c1"), bid("r2"), bid("c2")];
        let cloud_ids: HashSet<BotId> = [bid("c1"), bid("c2")].into_iter().collect();

        // Partitioned layout: dragging a regular Bot excludes Cloud Assistants.
        assert_eq!(
            drag_payload_bot_ids_for_partition(&bid("r1"), true, &selected, &cloud_ids, true),
            vec![bid("r1"), bid("r2")]
        );
        // Partitioned layout: dragging a Cloud Assistant excludes regular Bots.
        assert_eq!(
            drag_payload_bot_ids_for_partition(&bid("c1"), true, &selected, &cloud_ids, true),
            vec![bid("c1"), bid("c2")]
        );
        // Flat grouped layout: mixed selection is preserved together.
        assert_eq!(
            drag_payload_bot_ids_for_partition(&bid("r1"), true, &selected, &cloud_ids, false),
            selected
        );
    }

    #[test]
    fn multi_select_toggle_range_and_drag_payload() {
        let order = vec![bid("b1"), bid("b2"), bid("b3"), bid("b4")];
        let range = select_bot_range(&order, &bid("b4"), &bid("b2"));
        assert_eq!(range, vec![bid("b2"), bid("b3"), bid("b4")]);

        let toggled = toggle_bot_selection(&range, &bid("b3"));
        assert_eq!(toggled, vec![bid("b2"), bid("b4")]);

        assert_eq!(
            drag_payload_bot_ids(&bid("b2"), true, &toggled),
            vec![bid("b2"), bid("b4")]
        );
        assert_eq!(
            drag_payload_bot_ids(&bid("b1"), true, &toggled),
            vec![bid("b1")]
        );
    }

    #[test]
    fn create_room_command_builds_deduplicated_members_with_first_as_lead() {
        assert!(create_room_command_for_selection(&[]).is_none());

        let selected = vec![bid("b2"), bid("b1"), bid("b2")];
        match create_room_command_for_selection(&selected) {
            Some(BotSpaceCommand::CreateRoom {
                title,
                member_bot_ids,
                member_refs,
                lead_bot_id,
                reply_mode,
            }) => {
                assert!(title.is_empty());
                assert_eq!(member_bot_ids, vec![bid("b2"), bid("b1")]);
                assert!(member_refs.is_none());
                assert_eq!(lead_bot_id, Some(bid("b2")));
                assert_eq!(reply_mode, None);
            }
            other => panic!("expected CreateRoom command, got {other:?}"),
        }
    }

    #[test]
    fn drop_target_maps_into_and_out_of_groups() {
        assert_eq!(
            resolve_drop_group_id(&SidebarDropTarget::Group("grp-1".to_string())),
            Some("grp-1".to_string())
        );
        assert_eq!(resolve_drop_group_id(&SidebarDropTarget::Ungrouped), None);
        assert_eq!(
            resolve_drop_group_id(&SidebarDropTarget::BotRow {
                target_bot_id: bid("b1"),
                after: true,
                assign_group: Some(Some("grp-2".to_string())),
            }),
            Some("grp-2".to_string())
        );
        assert_eq!(
            resolve_drop_group_id(&SidebarDropTarget::BotRow {
                target_bot_id: bid("b1"),
                after: false,
                assign_group: Some(None),
            }),
            None
        );
    }

    #[test]
    fn context_menu_clamps_within_sidebar_bounds() {
        let (x, y) = clamp_menu_position(250.0, 660.0, 196.0, 220.0, 260.0, 680.0);
        assert!(x >= 8.0 && x + 196.0 <= 260.0 - 8.0 + 0.01);
        assert!(y >= 8.0 && y + 220.0 <= 680.0 - 8.0 + 0.01);
    }

    fn make_topic(
        id: &str,
        title: &str,
        is_home: bool,
        archived_at_ms: Option<i64>,
    ) -> BotHomeSessionSummary {
        BotHomeSessionSummary {
            bot_id: bid("alpha"),
            session_id: VibexSessionId::parse(id).unwrap(),
            title: title.to_string(),
            created_at_ms: 100,
            updated_at_ms: 200,
            is_home,
            state: AgentSessionState::Idle,
            unread_count: 0,
            pending_attention_count: 0,
            message_count: 0,
            preview: None,
            archived_at_ms,
            pending_context_reset_at_ms: None,
        }
    }

    #[test]
    fn partition_bot_topics_splits_main_active_and_archived() {
        let topics = vec![
            make_topic("session_main", "Main", true, None),
            make_topic("session_a", "Auth", false, None),
            make_topic("session_old", "Old", false, Some(999)),
        ];
        let (main, active, archived) = partition_bot_topics(&topics);
        assert_eq!(main.map(|t| t.session_id.as_str()), Some("session_main"));
        assert_eq!(
            active
                .iter()
                .map(|t| t.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["session_a"]
        );
        assert_eq!(
            archived
                .iter()
                .map(|t| t.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["session_old"]
        );
    }

    #[test]
    fn bot_topics_expand_rules_respect_explicit_override_and_subtopics() {
        let bot = bid("alpha");
        let main_only = vec![make_topic("session_main", "", true, None)];
        let with_subtopic = vec![
            make_topic("session_main", "", true, None),
            make_topic("session_sub", "PR review", false, None),
        ];
        let empty = HashSet::new();
        let mut expanded = HashSet::new();
        expanded.insert(bot.clone());
        let mut collapsed = HashSet::new();
        collapsed.insert(bot.clone());

        let main_sid = VibexSessionId::parse("session_main").unwrap();
        let sub_sid = VibexSessionId::parse("session_sub").unwrap();

        assert!(!is_bot_topics_expanded(
            &bot,
            &main_only,
            Some(&main_sid),
            &empty,
            &empty
        ));
        assert!(is_bot_topics_expanded(
            &bot,
            &main_only,
            Some(&main_sid),
            &expanded,
            &empty
        ));
        assert!(is_bot_topics_expanded(
            &bot,
            &with_subtopic,
            Some(&main_sid),
            &empty,
            &empty
        ));
        assert!(!is_bot_topics_expanded(
            &bot,
            &with_subtopic,
            Some(&sub_sid),
            &expanded,
            &collapsed
        ));
    }

    #[test]
    fn resolve_runtime_section_drop_target_matches_projects_reorder_semantics() {
        let order = vec![
            "local".to_string(),
            "dev-home".to_string(),
            "txy".to_string(),
        ];

        assert_eq!(
            resolve_runtime_section_drop_target(&order, "local", "local", false, true),
            None
        );
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "local", "dev-home", false, true),
            Some(RuntimeSectionDropTarget {
                runtime_id: "dev-home".to_string(),
                after: true,
            })
        );
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "local", "dev-home", false, false),
            None
        );
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "txy", "local", false, true),
            Some(RuntimeSectionDropTarget {
                runtime_id: "local".to_string(),
                after: false,
            })
        );
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "local", "txy", true, false),
            Some(RuntimeSectionDropTarget {
                runtime_id: "txy".to_string(),
                after: true,
            })
        );
        assert_eq!(
            resolve_runtime_section_drop_target(&order, "txy", "txy", true, false),
            None
        );
    }

    #[test]
    fn search_bar_visibility_defaults_collapsed_under_six_and_auto_shows_at_six_unless_dismissed() {
        // Default collapsed below threshold
        assert!(!should_show_search_bar(5, false, false, false));
        // Auto-shows at 6+ items unless dismissed
        assert!(should_show_search_bar(6, false, false, false));
        assert!(!should_show_search_bar(6, false, false, true));
        // Explicitly opening or having a query always shows search
        assert!(should_show_search_bar(2, true, false, true));
        assert!(should_show_search_bar(2, false, true, true));
    }

    #[test]
    fn bot_second_line_summary_respects_five_tier_priority() {
        let mut status = make_bot_status("alpha", "Alpha", 1_000);
        // Tier 5 fallback when description and preview are empty
        let (txt, tone) = resolve_bot_second_line_summary(&status, None, BotSpaceLocale::ZhCn);
        assert_eq!(txt, "随时可以对话");
        assert_eq!(tone, BotSecondLineTone::Muted);

        // Tier 5 description
        status.bot.description = "Frontend reviewer".to_string();
        let (txt, tone) = resolve_bot_second_line_summary(&status, None, BotSpaceLocale::En);
        assert_eq!(txt, "Frontend reviewer");
        assert_eq!(tone, BotSecondLineTone::Muted);

        // Tier 4 chat preview overrides description
        let (txt, tone) = resolve_bot_second_line_summary(
            &status,
            Some("Merged PR #42 cleanly"),
            BotSpaceLocale::En,
        );
        assert_eq!(txt, "Merged PR #42 cleanly");
        assert_eq!(tone, BotSecondLineTone::Muted);

        // Tier 3 soonest pending wait overrides preview
        status.pending_waits.push(BotWait {
            id: BotWaitId::new(),
            bot_id: status.bot.id.clone(),
            session_id: VibexSessionId::parse("session_main").unwrap(),
            item_id: None,
            kind: BotWaitKind::WatchPr,
            trigger: serde_json::Value::Null,
            prompt: "CI check on PR #88".to_string(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms: 5_000,
            status: BotWaitStatus::Pending,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        });
        status.pending_waits.push(BotWait {
            id: BotWaitId::new(),
            bot_id: status.bot.id.clone(),
            session_id: VibexSessionId::parse("session_main").unwrap(),
            item_id: None,
            kind: BotWaitKind::CheckBack,
            trigger: serde_json::Value::Null,
            prompt: "Deploy health check".to_string(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms: 2_000,
            status: BotWaitStatus::Pending,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        });
        let (txt, tone) =
            resolve_bot_second_line_summary(&status, Some("Merged PR #42"), BotSpaceLocale::ZhCn);
        assert_eq!(txt, "等待中 · Deploy health check");
        assert_eq!(tone, BotSecondLineTone::Muted);

        // Tier 2b managed session overrides wait
        status.managed_sessions.push(BotManagedSessionSummary {
            bot_id: status.bot.id.clone(),
            bot_name: status.bot.name.clone(),
            bot_avatar: status.bot.avatar.clone(),
            session_id: VibexSessionId::parse("session_m1").unwrap(),
            project_id: ProjectId::new(),
            project_name: "vibex".to_string(),
            workspace_id: WorkspaceId::new(),
            workspace_mode: WorkspaceMode::VibexWorktree,
            branch_name: None,
            title: "Build UI".to_string(),
            session_state: AgentSessionState::Running,
            origin: BotManagedSessionOrigin::Created,
            custody_state: BotManagedSessionState::Controlled,
            keep_open: false,
            needs_attention: false,
            item_id: None,
            item_number: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        });
        let (txt, tone) = resolve_bot_second_line_summary(&status, None, BotSpaceLocale::ZhCn);
        assert_eq!(txt, "1 个托管会话进行中");
        assert_eq!(tone, BotSecondLineTone::Accent);

        // Tier 2a active worker overrides managed session
        status.active_workers.push(BotWorkerSummary {
            delegation_id: AgentDelegationId::new(),
            bot_id: status.bot.id.clone(),
            parent_session_id: None,
            item_id: None,
            item_number: None,
            child_session_id: None,
            project_id: None,
            workspace_id: None,
            title: "Run tests".to_string(),
            status: "running".to_string(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: 1_500,
        });
        let (txt, tone) = resolve_bot_second_line_summary(&status, None, BotSpaceLocale::En);
        assert_eq!(txt, "Running 1 background task");
        assert_eq!(tone, BotSecondLineTone::Accent);

        // Tier 1 NeedsYou overrides everything
        status.needs_you.push(BotNeedsYouEntry {
            id: "ny-1".to_string(),
            bot_id: status.bot.id.clone(),
            bot_name: status.bot.name.clone(),
            item_id: None,
            item_number: None,
            session_id: VibexSessionId::parse("session_main").unwrap(),
            worker_session_id: None,
            title: "Approve release tag".to_string(),
            detail: String::new(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: None,
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms: 2_000,
        });
        let (txt, tone) = resolve_bot_second_line_summary(&status, None, BotSpaceLocale::ZhCn);
        assert_eq!(txt, "待确认 · Approve release tag");
        assert_eq!(tone, BotSecondLineTone::Warning);
    }

    #[test]
    fn split_recent_and_older_subtopics_folds_inactive_topics_beyond_four_but_preserves_urgent_and_selected()
     {
        let now_ms = 10 * 86_400 * 1000_i64;
        let old_ts = now_ms - 48 * 3600 * 1000;
        let recent_ts = now_ms - 2 * 3600 * 1000;

        let mut topics: Vec<BotHomeSessionSummary> = (0..7)
            .map(|i| {
                let mut t =
                    make_topic(&format!("session_t{i}"), &format!("Topic {i}"), false, None);
                t.updated_at_ms = if i < 2 { recent_ts } else { old_ts };
                t
            })
            .collect();
        // Topic 5 is old but currently selected -> must stay visible
        let selected_sid = topics[5].session_id.clone();
        // Topic 6 is old but needs attention -> must stay visible
        topics[6].pending_attention_count = 1;

        let refs: Vec<&BotHomeSessionSummary> = topics.iter().collect();
        let (recent, older) = split_recent_and_older_subtopics(&refs, Some(&selected_sid), now_ms);
        let recent_ids: Vec<&str> = recent.iter().map(|t| t.session_id.as_str()).collect();
        let older_ids: Vec<&str> = older.iter().map(|t| t.session_id.as_str()).collect();

        // Top 4 (0..=3) + selected (5) + urgent (6) stay visible; only 4 folds into older
        assert_eq!(
            recent_ids,
            vec![
                "session_t0",
                "session_t1",
                "session_t2",
                "session_t3",
                "session_t5",
                "session_t6"
            ]
        );
        assert_eq!(older_ids, vec!["session_t4"]);
    }

    #[test]
    fn collapsed_subtopics_status_prioritizes_needs_you_over_running() {
        let mut t1 = make_topic("session_t1", "Build", false, None);
        t1.state = AgentSessionState::Running;
        let mut t2 = make_topic("session_t2", "Review", false, None);
        t2.pending_attention_count = 1;
        let archived = make_topic("session_arch", "Archived", false, Some(100));

        assert_eq!(
            topics::collapsed_subtopics_status(&[t1.clone()], true, |_| false),
            topics::CollapsedSubtopicStatus::Running
        );
        assert_eq!(
            topics::collapsed_subtopics_status(&[t1.clone(), t2], true, |_| false),
            topics::CollapsedSubtopicStatus::NeedsYou
        );
        assert_eq!(
            topics::collapsed_subtopics_status(&[t1, archived], false, |_| false),
            topics::CollapsedSubtopicStatus::None
        );
    }

    #[test]
    fn sidebar_search_hits_order_rooms_before_bots() {
        let mut snap = BotSpaceSnapshot::default();
        snap.statuses.push(make_bot_status("b1", "Alpha", 2_000));
        snap.statuses.push(make_bot_status("b2", "Beta", 5_000));
        snap.rooms.push(BotRoomRecord {
            id: "room_1".to_string(),
            group_id: None,
            title: "Alpha Team".to_string(),
            member_bot_ids: vec![bid("b1"), bid("b2")],
            member_refs: Vec::new(),
            lead_bot_id: bid("b1"),
            reply_mode: vibex_core::BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 3_000,
        });

        let hits = collect_visible_search_hits(
            &snap,
            "alpha",
            BotSidebarCategory::All,
            false,
            false,
            BotSidebarSort::Updated,
        );
        assert_eq!(
            hits,
            vec![
                SidebarSearchHit::Room {
                    runtime_id: None,
                    room_id: "room_1".to_string(),
                },
                SidebarSearchHit::Bot {
                    runtime_id: None,
                    bot_id: bid("b1"),
                },
            ]
        );
    }

    #[test]
    fn extra_filters_hide_paused_and_active_only_work() {
        let mut paused_bot = make_bot_status("paused", "Paused", 5_000);
        paused_bot.bot.paused = true;
        let idle_bot = make_bot_status("idle", "Idle", 4_000);
        let mut active_bot = make_bot_status("active", "Active", 3_000);
        active_bot.expression = BotExpressionState::Working;
        let mut unread_bot = make_bot_status("unread", "Unread", 2_000);
        unread_bot.unread_count = 2;

        assert!(!bot_passes_extra_filters(&paused_bot, true, false));
        assert!(bot_passes_extra_filters(&idle_bot, true, false));
        assert!(!bot_passes_extra_filters(&idle_bot, false, true));
        assert!(bot_passes_extra_filters(&active_bot, false, true));
        assert!(bot_passes_extra_filters(&unread_bot, false, true));

        assert!(!room_passes_extra_filters(0, true));
        assert!(room_passes_extra_filters(1, true));
        assert!(room_passes_extra_filters(0, false));
    }

    #[test]
    fn aggregate_group_attention_counts_needs_you_and_unread() {
        let mut b1 = make_bot_status("b1", "One", 1_000);
        b1.unread_count = 2;
        let mut b2 = make_bot_status("b2", "Two", 2_000);
        b2.unread_count = 3;
        b2.needs_you.push(BotNeedsYouEntry {
            id: "ny-1".to_string(),
            bot_id: b2.bot.id.clone(),
            bot_name: b2.bot.name.clone(),
            item_id: None,
            item_number: None,
            session_id: VibexSessionId::parse("session_main").unwrap(),
            worker_session_id: None,
            title: "Review PR".to_string(),
            detail: String::new(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: None,
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms: 2_000,
        });

        let (ny, first_bot, unread) = aggregate_group_attention(&[&b1, &b2]);
        assert_eq!(ny, 1);
        assert_eq!(first_bot, Some(bid("b2")));
        assert_eq!(unread, 5);
    }

    #[test]
    fn clamp_hover_card_top_keeps_card_within_stage_bounds() {
        assert_eq!(clamp_hover_card_top(5.0, 200.0, 600.0), 12.0);
        assert_eq!(clamp_hover_card_top(590.0, 200.0, 600.0), 388.0);
        assert_eq!(clamp_hover_card_top(240.0, 200.0, 600.0), 140.0);
    }

    #[test]
    fn sidebar_scroll_container_survives_search_and_menu_toggles() {
        use std::{
            cell::RefCell,
            sync::atomic::{AtomicUsize, Ordering},
        };

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{Root, component},
        };

        struct DummyTextEngine;
        impl TextEngine for DummyTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 7.0),
                    height: Points(14.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        type SidebarSetup = (BotSpaceSnapshot, Arc<BotSpaceBridge>, Arc<AtomicUsize>);
        thread_local! {
            static SIDEBAR_SETUP: RefCell<Option<SidebarSetup>> = const { RefCell::new(None) };
        }

        #[component]
        fn SidebarHarness() -> impl IntoElement {
            let (initial_snap, bridge, step_counter) = SIDEBAR_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("sidebar setup populated");
            let snapshot = signal(Arc::new(initial_snap));
            let signals = BotSidebarSignals::new();
            let avatar_clock = crate::avatar::use_avatar_clock();

            view()
                .relative()
                .size_full()
                .on_press(move || match step_counter.fetch_add(1, Ordering::SeqCst) {
                    0 => signals.search_open.set(true),
                    1 => signals.search_query.set("alpha".to_string()),
                    2 => signals.create_menu_open.set(true),
                    _ => {
                        signals.close_menus();
                        signals.dismiss_search();
                    }
                })
                .child(render_sidebar_root(
                    snapshot,
                    bridge.clone(),
                    signals,
                    avatar_clock,
                ))
                .child(render_sidebar_overlays(snapshot, bridge, signals))
        }

        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..Default::default()
        };
        snap.statuses.push(make_bot_status("b1", "Alpha", 2_000));
        snap.statuses.push(make_bot_status("b2", "Beta", 5_000));
        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());
        let step_counter = Arc::new(AtomicUsize::new(0));

        SIDEBAR_SETUP.with(|slot| {
            *slot.borrow_mut() = Some((snap, bridge, step_counter));
        });

        let mut core = Core::new(
            DummyTextEngine,
            Size {
                width: Points(240.0),
                height: Points(640.0),
            },
        );
        let root = Root::new::<SidebarHarness>(|| ());
        core.mount_root(&root);

        let mut trigger_id: Option<NodeId> = None;
        let mut scroll_ids: Vec<NodeId> = Vec::new();
        for _ in 0..4 {
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::Create { id, kind } = item {
                        if trigger_id.is_none() && kind == nsh_core::ViewKind::View {
                            trigger_id = Some(id);
                        }
                        if format!("{kind:?}").contains("Scroll") {
                            scroll_ids.push(id);
                        }
                    }
                }
            }
        }
        let trigger_id = trigger_id.expect("root view mounted");
        assert_eq!(
            scroll_ids.len(),
            1,
            "expected exactly one persistent scroll viewport in sidebar"
        );
        let initial_scroll_id = scroll_ids[0];

        for step in ["search_open", "search_query", "create_menu_open", "dismiss"] {
            core.component_event(trigger_id, EventKind::Press, &EventPayload::None);
            if let Some(batch) = core.commit() {
                for op in batch.items {
                    match op {
                        MountItem::Remove { id, .. } | MountItem::Delete { id } => {
                            assert_ne!(
                                id, initial_scroll_id,
                                "scroll viewport must never unmount during {step}"
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    #[test]
    fn select_visible_bot_sidebar_work_caps_and_deduplicates_managed_sessions() {
        let mut status = make_bot_status("b1", "Fangfang", 10_000);
        let shared_sid = VibexSessionId::parse("session_shared_worker").unwrap();
        let make_worker =
            |id: &str, child_sid: Option<VibexSessionId>| vibex_core::BotWorkerSummary {
                delegation_id: vibex_core::AgentDelegationId::parse(id).unwrap(),
                bot_id: status.bot.id.clone(),
                parent_session_id: status.bot.home_session_id.clone(),
                item_id: None,
                item_number: None,
                child_session_id: child_sid,
                project_id: None,
                workspace_id: None,
                title: id.to_string(),
                status: "running".to_string(),
                needs_attention: false,
                human_controlled: false,
                updated_at_ms: 10_000,
            };
        let make_managed =
            |sid: VibexSessionId, custody: BotManagedSessionState, state: AgentSessionState| {
                vibex_core::BotManagedSessionSummary {
                    bot_id: status.bot.id.clone(),
                    bot_name: status.bot.name.clone(),
                    bot_avatar: status.bot.avatar.clone(),
                    session_id: sid,
                    project_id: vibex_core::ProjectId::parse("project_test").unwrap(),
                    project_name: "vibex".to_string(),
                    workspace_id: vibex_core::WorkspaceId::parse("workspace_test").unwrap(),
                    workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                    branch_name: None,
                    title: "Managed task".to_string(),
                    session_state: state,
                    origin: vibex_core::BotManagedSessionOrigin::Created,
                    custody_state: custody,
                    keep_open: false,
                    needs_attention: false,
                    item_id: None,
                    item_number: None,
                    created_at_ms: 9_000,
                    updated_at_ms: 10_000,
                }
            };

        status.active_workers = vec![
            make_worker("delegation_1", Some(shared_sid.clone())),
            make_worker("delegation_2", None),
            make_worker("delegation_3", None),
            make_worker("delegation_4", None),
        ];
        status.managed_sessions = vec![
            // Duplicate of delegation_1's child session: must be filtered out.
            make_managed(
                shared_sid,
                BotManagedSessionState::Controlled,
                AgentSessionState::Idle,
            ),
            // Paused & idle: not eligible.
            make_managed(
                VibexSessionId::parse("session_paused_idle").unwrap(),
                BotManagedSessionState::PausedByHuman,
                AgentSessionState::Idle,
            ),
            // Eligible #1 (controlled idle).
            make_managed(
                VibexSessionId::parse("session_managed_1").unwrap(),
                BotManagedSessionState::Controlled,
                AgentSessionState::Idle,
            ),
            // Eligible #2 (paused by human, but running).
            make_managed(
                VibexSessionId::parse("session_managed_2").unwrap(),
                BotManagedSessionState::PausedByHuman,
                AgentSessionState::Running,
            ),
            // Eligible #3 (capped beyond limit 2).
            make_managed(
                VibexSessionId::parse("session_managed_3").unwrap(),
                BotManagedSessionState::Controlled,
                AgentSessionState::Idle,
            ),
        ];

        let work = topics::select_visible_bot_sidebar_work(&status);
        assert_eq!(work.total_workers, 4);
        assert_eq!(work.workers.len(), 3);
        assert_eq!(work.total_managed_sessions, 3);
        assert_eq!(work.managed_sessions.len(), 2);
        assert_eq!(
            work.managed_sessions
                .iter()
                .map(|ms| ms.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["session_managed_1", "session_managed_2"]
        );
        assert_eq!(topics::format_work_section_count(3, 4), "3/4");
        assert_eq!(topics::format_work_section_count(2, 2), "2");
    }

    #[test]
    fn archiving_last_subtopic_stays_expanded_when_bot_was_pinned_open() {
        let bot = BotId::parse("bot_archive_keep_open").unwrap();
        let main_sid = VibexSessionId::parse("session_main").unwrap();
        let sub_sid = VibexSessionId::parse("session_sub").unwrap();

        let after_archive = vec![
            make_topic("session_main", "Main", true, None),
            make_topic("session_sub", "Archived topic", false, Some(2_000)),
        ];

        // Without explicit expansion, dropping from 2 -> 1 active topic collapses.
        let empty = HashSet::new();
        assert!(!is_bot_topics_expanded(
            &bot,
            &after_archive,
            Some(&main_sid),
            &empty,
            &empty
        ));

        // Recording expansion before archive keeps the topic tree (and Archived drawer) open.
        let mut expanded = HashSet::new();
        expanded.insert(bot.clone());
        assert!(is_bot_topics_expanded(
            &bot,
            &after_archive,
            Some(&main_sid),
            &expanded,
            &empty
        ));
        assert!(is_bot_topics_expanded(
            &bot,
            &after_archive,
            Some(&sub_sid),
            &expanded,
            &empty
        ));
    }

    #[test]
    fn sidebar_hovered_row_persists_and_clears_only_matching_row() {
        use std::sync::atomic::{AtomicBool, Ordering};

        use nsh_core::{
            AttributedText, Core, Points, Size, TextEngine, TextLayout,
            element::{Root, component},
        };

        struct DummyTextEngine;
        impl TextEngine for DummyTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 7.0),
                    height: Points(14.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        static VERIFIED: AtomicBool = AtomicBool::new(false);

        #[component]
        fn HoverHarness() -> impl IntoElement {
            let bot_a = BotId::parse("bot_hover_a").unwrap();
            let bot_b = BotId::parse("bot_hover_b").unwrap();
            let sid_1 = VibexSessionId::parse("session_hover_1").unwrap();
            let signals = BotSidebarSignals::new();

            let key_a = SidebarHoveredRow::Bot(bot_a.clone());
            let key_b = SidebarHoveredRow::Bot(bot_b);
            let key_topic = SidebarHoveredRow::Topic {
                bot_id: bot_a,
                session_id: sid_1,
            };

            signals.set_hovered_row(key_a.clone());
            assert!(signals.is_row_hovered(&key_a));
            assert!(!signals.is_row_hovered(&key_b));

            // Moving directly from row A to row B and receiving a delayed leave from A must not clobber B.
            signals.set_hovered_row(key_b.clone());
            signals.clear_hovered_row_if(&key_a);
            assert!(signals.is_row_hovered(&key_b));

            // Moving to a topic row replaces the Bot row cleanly.
            signals.set_hovered_row(key_topic.clone());
            assert!(signals.is_row_hovered(&key_topic));
            assert!(!signals.is_row_hovered(&key_b));

            signals.clear_hovered_row_if(&key_topic);
            assert!(!signals.is_row_hovered(&key_topic));
            VERIFIED.store(true, Ordering::SeqCst);
            view()
        }

        VERIFIED.store(false, Ordering::SeqCst);
        let mut core = Core::new(
            DummyTextEngine,
            Size {
                width: Points(240.0),
                height: Points(400.0),
            },
        );
        let root = Root::new::<HoverHarness>(|| ());
        core.mount_root(&root);
        let _ = core.commit();
        assert!(VERIFIED.load(Ordering::SeqCst));
    }

    #[test]
    fn bot_second_line_replaces_legacy_generic_description_with_preset_bio() {
        let mut status = make_bot_status("orb", "团子", 1_000);
        status.bot.description = "Persistent engineering Bot".to_string();
        let (txt, tone) = resolve_bot_second_line_summary(&status, None, BotSpaceLocale::ZhCn);
        assert_eq!(tone, BotSecondLineTone::Muted);
        assert!(!txt.is_empty());
        assert_ne!(txt, "Persistent engineering Bot");
        assert_ne!(txt, "随时可以对话");
    }

    #[test]
    fn multi_instance_search_matches_non_focal_tags_and_walks_mirrored_groups() {
        let local_bot = make_bot_status("local-bot", "LocalOne", 2_000);
        let remote_grouped = make_bot_status("remote-grouped", "Alpha", 1_000);
        let remote_collapsed = make_bot_status("remote-collapsed", "Beta", 3_000);
        let remote_ungrouped = make_bot_status("remote-ungrouped", "Gamma", 4_000);

        let local_section = BotRuntimeSectionSnapshot {
            runtime_id: "local".to_string(),
            display_name: "Local".to_string(),
            is_local: true,
            is_focal: true,
            is_online: true,
            statuses: vec![local_bot.clone()],
            bot_tags: HashMap::from([(local_bot.bot.id.clone(), "LocalOnly".to_string())]),
            ..Default::default()
        };
        let remote_section = BotRuntimeSectionSnapshot {
            runtime_id: "remote-a".to_string(),
            display_name: "Remote A".to_string(),
            is_local: false,
            is_focal: false,
            is_online: false,
            statuses: vec![
                remote_grouped.clone(),
                remote_collapsed.clone(),
                remote_ungrouped.clone(),
            ],
            pinned_keys: vec![format!("bot:{}", remote_grouped.bot.id.as_str())],
            custom_groups: vec![
                crate::bridge::BotSidebarGroup {
                    id: "grp-open".to_string(),
                    name: "Core".to_string(),
                    collapsed: false,
                },
                crate::bridge::BotSidebarGroup {
                    id: "grp-closed".to_string(),
                    name: "Ops".to_string(),
                    collapsed: true,
                },
            ],
            bot_group_assignments: HashMap::from([
                (remote_grouped.bot.id.clone(), "grp-open".to_string()),
                (remote_collapsed.bot.id.clone(), "grp-closed".to_string()),
            ]),
            bot_tags: HashMap::from([
                (remote_grouped.bot.id.clone(), "Release".to_string()),
                (remote_collapsed.bot.id.clone(), "OnCall".to_string()),
            ]),
            ..Default::default()
        };

        // 1. Grouped view: searching a non-focal Bot's tag finds only that non-focal Bot.
        let mut snap = BotSpaceSnapshot {
            statuses: vec![local_bot.clone()],
            bot_tags: HashMap::from([(local_bot.bot.id.clone(), "LocalOnly".to_string())]),
            multi_instance_mode: BotSidebarMultiInstanceMode::Grouped,
            runtime_sections: vec![local_section.clone(), remote_section.clone()],
            ..Default::default()
        };
        let grouped_hits = collect_visible_search_hits(
            &snap,
            "release",
            BotSidebarCategory::All,
            false,
            false,
            BotSidebarSort::Created,
        );
        assert_eq!(
            grouped_hits,
            vec![SidebarSearchHit::Bot {
                runtime_id: Some("remote-a".to_string()),
                bot_id: remote_grouped.bot.id.clone(),
            }]
        );

        // Searching the focal Bot's tag must not leak onto non-focal Bots.
        let focal_only_hits = collect_visible_search_hits(
            &snap,
            "localonly",
            BotSidebarCategory::All,
            false,
            false,
            BotSidebarSort::Created,
        );
        assert_eq!(
            focal_only_hits,
            vec![SidebarSearchHit::Bot {
                runtime_id: None,
                bot_id: local_bot.bot.id.clone(),
            }]
        );

        // 2. Tabs view (non-focal offline tab): empty query walks expanded custom groups then ungrouped.
        snap.multi_instance_mode = BotSidebarMultiInstanceMode::Tabs;
        snap.selected_runtime_id = Some("remote-a".to_string());
        let tab_empty_hits = collect_visible_search_hits(
            &snap,
            "",
            BotSidebarCategory::All,
            false,
            false,
            BotSidebarSort::Created,
        );
        assert_eq!(
            tab_empty_hits,
            vec![
                SidebarSearchHit::Bot {
                    runtime_id: Some("remote-a".to_string()),
                    bot_id: remote_grouped.bot.id.clone(),
                },
                SidebarSearchHit::Bot {
                    runtime_id: Some("remote-a".to_string()),
                    bot_id: remote_ungrouped.bot.id.clone(),
                },
            ]
        );

        // Searching by tag inside a collapsed mirrored custom group reveals it.
        let tab_tag_hits = collect_visible_search_hits(
            &snap,
            "oncall",
            BotSidebarCategory::All,
            false,
            false,
            BotSidebarSort::Created,
        );
        assert_eq!(
            tab_tag_hits,
            vec![SidebarSearchHit::Bot {
                runtime_id: Some("remote-a".to_string()),
                bot_id: remote_collapsed.bot.id.clone(),
            }]
        );
    }

    #[test]
    fn sidebar_body_and_favorites_horizontal_scroll_persist_across_streaming_and_updates() {
        use std::{cell::RefCell, sync::Mutex};

        use crate::bridge::BotSpaceViewTarget;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{Root, component},
        };

        struct DummyTextEngine;
        impl TextEngine for DummyTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 7.0),
                    height: Points(14.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        type HarnessSetup = (
            BotSpaceSnapshot,
            Arc<BotSpaceBridge>,
            Arc<Mutex<Option<BotSpaceSnapshot>>>,
        );
        thread_local! {
            static FAV_HARNESS_SETUP: RefCell<Option<HarnessSetup>> = const { RefCell::new(None) };
        }

        #[component]
        fn FavoritesPersistHarness() -> impl IntoElement {
            let (initial_snap, bridge, pending_snap) = FAV_HARNESS_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("favorites harness setup");
            let snapshot = signal(Arc::new(initial_snap));
            let signals = BotSidebarSignals::new();
            let avatar_clock = crate::avatar::use_avatar_clock();

            view()
                .relative()
                .size_full()
                .on_press(move || {
                    if let Some(next) = pending_snap.lock().unwrap().take() {
                        snapshot.set(Arc::new(next));
                    }
                })
                .child(render_sidebar_root(
                    snapshot,
                    bridge.clone(),
                    signals,
                    avatar_clock,
                ))
        }

        let mut snap = BotSpaceSnapshot {
            revision: 1,
            locale: BotSpaceLocale::ZhCn,
            ..Default::default()
        };
        for (idx, (id, name)) in [
            ("b1", "Alpha"),
            ("b2", "Beta"),
            ("b3", "Gamma"),
            ("b4", "Delta"),
        ]
        .into_iter()
        .enumerate()
        {
            let st = make_bot_status(id, name, 2_000 + (idx as i64) * 100);
            snap.pinned_keys.push(format!("bot:{}", st.bot.id.as_str()));
            snap.statuses.push(st);
        }
        snap.target = BotSpaceViewTarget::Bot(snap.statuses[0].bot.id.clone());

        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());
        let pending_snap: Arc<Mutex<Option<BotSpaceSnapshot>>> = Arc::new(Mutex::new(None));
        FAV_HARNESS_SETUP.with(|slot| {
            *slot.borrow_mut() = Some((snap.clone(), bridge, pending_snap.clone()));
        });

        let mut core = Core::new(
            DummyTextEngine,
            Size {
                width: Points(240.0),
                height: Points(640.0),
            },
        );
        let root = Root::new::<FavoritesPersistHarness>(|| ());
        core.mount_root(&root);

        let mut trigger_id: Option<NodeId> = None;
        let mut scroll_ids: Vec<NodeId> = Vec::new();
        for _ in 0..4 {
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::Create { id, kind } = item {
                        if trigger_id.is_none() && kind == nsh_core::ViewKind::View {
                            trigger_id = Some(id);
                        }
                        if format!("{kind:?}").contains("Scroll") {
                            scroll_ids.push(id);
                        }
                    }
                }
            }
        }
        let trigger_id = trigger_id.expect("root view mounted");
        assert_eq!(
            scroll_ids.len(),
            2,
            "4+ pinned favorites must mount one outer vertical scroll and one persistent horizontal favorites scroll"
        );
        let outer_scroll_id = scroll_ids[0];
        let fav_horizontal_scroll_id = scroll_ids[1];

        // 1. Streaming timeline deltas & composer draft edits must cause ZERO node churn in sidebar.
        let mut stream_snap = snap.clone();
        stream_snap.revision = 2;
        stream_snap.direct_session_running = Some(true);
        stream_snap.composer_drafts.insert(
            format!("bot:{}", stream_snap.statuses[0].bot.id.as_str()),
            "draft keystroke".to_string(),
        );
        stream_snap.direct_timeline.push(vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: vibex_core::VibexSessionId::new(),
            sequence: 1,
            timestamp_ms: 3_000,
            source: vibex_core::TimelineSource::Agent,
            kind: vibex_core::TimelineItemKind::AgentMessageDelta,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Summary,
            payload: vibex_core::TimelinePayload::AgentMessageDelta(
                vibex_core::AgentMessageDeltaPayload {
                    text_delta: "token delta".to_string(),
                    chunk_index: 0,
                    phase: Some(vibex_core::AgentMessagePhase::FinalAnswer),
                },
            ),
        });
        *pending_snap.lock().unwrap() = Some(stream_snap.clone());
        core.component_event(trigger_id, EventKind::Press, &EventPayload::None);
        if let Some(batch) = core.commit() {
            let churn = batch
                .items
                .iter()
                .filter(|item| {
                    matches!(
                        item,
                        MountItem::Create { .. }
                            | MountItem::Remove { .. }
                            | MountItem::Delete { .. }
                    )
                })
                .count();
            assert_eq!(
                churn, 0,
                "chat timeline deltas and composer draft edits must not rebuild any sidebar nodes"
            );
        }

        // 2. Updating list activity timestamp, preview, unread badge, expression, and selection
        //    must NEVER unmount either the outer vertical scroll or the favorites horizontal scroll.
        let mut activity_snap = stream_snap.clone();
        activity_snap.revision = 3;
        activity_snap
            .bot_last_activity_ms
            .insert(activity_snap.statuses[3].bot.id.clone(), 9_000);
        activity_snap.bot_previews.insert(
            activity_snap.statuses[3].bot.id.clone(),
            "New reply".to_string(),
        );
        activity_snap.statuses[3].unread_count = 2;
        activity_snap.statuses[1].expression = BotExpressionState::Working;
        activity_snap.target = BotSpaceViewTarget::Bot(activity_snap.statuses[2].bot.id.clone());
        *pending_snap.lock().unwrap() = Some(activity_snap);
        core.component_event(trigger_id, EventKind::Press, &EventPayload::None);

        let mut removed_or_deleted = Vec::new();
        let mut created_scrolls = Vec::new();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::Remove { id, .. } | MountItem::Delete { id } => {
                        removed_or_deleted.push(id);
                    }
                    MountItem::Create { id, kind } if format!("{kind:?}").contains("Scroll") => {
                        created_scrolls.push(id);
                    }
                    _ => {}
                }
            }
        }
        assert!(
            !removed_or_deleted.contains(&outer_scroll_id),
            "outer vertical scroll must remain mounted across activity and badge updates"
        );
        assert!(
            !removed_or_deleted.contains(&fav_horizontal_scroll_id),
            "favorites horizontal scroll must remain mounted across activity, expression, unread, and target updates"
        );
        assert!(
            created_scrolls.is_empty(),
            "must not recreate horizontal favorites scroll container on routine updates"
        );
    }

    #[test]
    fn linked_colleagues_sidebar_omits_ask_and_room_buttons_and_opens_peer_chat_on_row_press() {
        use std::cell::RefCell;

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{Root, component},
        };

        struct DummyTextEngine;
        impl TextEngine for DummyTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 7.0),
                    height: Points(14.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        type LinkedSetup = (BotSpaceSnapshot, Arc<BotSpaceBridge>);
        thread_local! {
            static LINKED_SETUP: RefCell<Option<LinkedSetup>> = const { RefCell::new(None) };
        }

        #[component]
        fn LinkedColleaguesHarness() -> impl IntoElement {
            let (initial_snap, bridge) = LINKED_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("linked colleagues harness setup");
            let snapshot = signal(Arc::new(initial_snap));
            let signals = BotSidebarSignals::new();
            let avatar_clock = crate::avatar::use_avatar_clock();

            view().relative().size_full().child(render_sidebar_root(
                snapshot,
                bridge,
                signals,
                avatar_clock,
            ))
        }

        let peer_bot_id = BotId::parse("bot_peer_plugin").unwrap();
        let mut snap = BotSpaceSnapshot {
            locale: BotSpaceLocale::ZhCn,
            ..Default::default()
        };
        snap.peer_instances.push(vibex_core::PeerInstanceSummary {
            instance_id: "peer-dev-home".to_string(),
            server_id: "srv-dev-home".to_string(),
            display_name: "dev-home".to_string(),
            transport_kind: Default::default(),
            trust_tier: vibex_core::PeerTrustTier::RestrictedPeer,
            default_peer_link_preset: Default::default(),
            confirm_before_autonomous_ask: true,
            online: true,
            capabilities: Vec::new(),
            last_seen_at_ms: None,
        });
        snap.remote_peer_bots.insert(
            "peer-dev-home".to_string(),
            vec![vibex_core::DiscoverablePeerBotSummary {
                bot_id: peer_bot_id.clone(),
                slug: "plugin-king".to_string(),
                name: "插件制作王".to_string(),
                description: String::new(),
                avatar: None,
                avatar_id: None,
                avatar_color: None,
                paused: false,
                autonomy_preset: Default::default(),
                execution_policy: Default::default(),
            }],
        );

        let (bridge, mut cmd_rx) = BotSpaceBridge::new(snap.clone());
        LINKED_SETUP.with(|slot| {
            *slot.borrow_mut() = Some((snap, bridge));
        });

        let mut core = Core::new(
            DummyTextEngine,
            Size {
                width: Points(260.0),
                height: Points(640.0),
            },
        );
        let root = Root::new::<LinkedColleaguesHarness>(|| ());
        core.mount_root(&root);

        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut pressable: HashSet<NodeId> = HashSet::new();
        let mut ordered_texts: Vec<(NodeId, String)> = Vec::new();
        for _ in 0..4 {
            let Some(batch) = core.commit() else {
                break;
            };
            for item in batch.items {
                match item {
                    MountItem::Insert { parent, child, .. } => {
                        parents.insert(child, parent);
                    }
                    MountItem::Text { id, text, .. } => {
                        ordered_texts.push((id, text.text.to_string()));
                    }
                    MountItem::Events { id, events } => {
                        if events.contains(EventKind::Press) {
                            pressable.insert(id);
                        } else {
                            pressable.remove(&id);
                        }
                    }
                    _ => {}
                }
            }
        }

        let texts: Vec<&str> = ordered_texts.iter().map(|(_, t)| t.as_str()).collect();
        assert!(
            texts.contains(&"插件制作王"),
            "expected linked peer Bot row text to render"
        );
        for forbidden in ["提问", "拉群", "Ask", "Room"] {
            assert!(
                !texts.contains(&forbidden),
                "unexpected inline action button label {forbidden:?} in linked bots sidebar"
            );
        }

        let mut cur = ordered_texts
            .iter()
            .find_map(|(id, text)| (text == "插件制作王").then_some(*id))
            .expect("peer Bot label node present");
        while !pressable.contains(&cur) {
            cur = *parents
                .get(&cur)
                .expect("peer Bot label should live inside a pressable row button");
        }
        core.component_event(cur, EventKind::Press, &EventPayload::None);
        let _ = core.commit();

        let cmd = cmd_rx
            .try_recv()
            .expect("pressing linked peer Bot row should emit OpenPeerBotChat");
        assert!(matches!(
            cmd,
            BotSpaceCommand::OpenPeerBotChat { instance_id, bot_id }
                if instance_id == "peer-dev-home" && bot_id == peer_bot_id
        ));
    }

    fn make_cloud_bot_status(id: &str, name: &str, updated_at_ms: i64) -> BotStatusSnapshot {
        let mut status = make_bot_status(id, name, updated_at_ms);
        status.bot.backing_kind = vibex_core::BotBackingKind::CloudAssistant;
        status
    }

    fn make_peer_instance(
        instance_id: &str,
        display_name: &str,
        online: bool,
    ) -> vibex_core::PeerInstanceSummary {
        vibex_core::PeerInstanceSummary {
            instance_id: instance_id.to_string(),
            server_id: format!("srv-{instance_id}"),
            display_name: display_name.to_string(),
            transport_kind: Default::default(),
            trust_tier: vibex_core::PeerTrustTier::RestrictedPeer,
            default_peer_link_preset: Default::default(),
            confirm_before_autonomous_ask: true,
            online,
            capabilities: Vec::new(),
            last_seen_at_ms: None,
        }
    }

    fn make_peer_bot(id: &str, name: &str, paused: bool) -> vibex_core::DiscoverablePeerBotSummary {
        vibex_core::DiscoverablePeerBotSummary {
            bot_id: bid(id),
            slug: format!("peer-{id}"),
            name: name.to_string(),
            description: String::new(),
            avatar: None,
            avatar_id: None,
            avatar_color: None,
            paused,
            autonomy_preset: Default::default(),
            execution_policy: Default::default(),
        }
    }

    #[test]
    fn category_tabs_follow_zero_clutter_progressive_disclosure_and_aggregate_attention() {
        // 0 items -> hidden.
        let mut snap = BotSpaceSnapshot::default();
        assert!(compute_sidebar_category_tabs(&snap).is_empty());

        // Local Bots only (1 concrete category) -> still hidden.
        let mut b1 = make_bot_status("b1", "Local One", 1_000);
        b1.unread_count = 3;
        snap.statuses.push(b1);
        snap.statuses
            .push(make_bot_status("b2", "Local Two", 2_000));
        assert!(compute_sidebar_category_tabs(&snap).is_empty());

        // Add a Group Room -> 2 concrete categories -> [All, Bots, Groups].
        snap.rooms.push(make_room("room-1", "Team", 1_500, 2_500));
        snap.room_unread_counts.insert("room-1".to_string(), 2);
        let tabs = compute_sidebar_category_tabs(&snap);
        assert_eq!(
            tabs,
            vec![
                BotSidebarCategoryTab {
                    category: BotSidebarCategory::All,
                    needs_attention: 0,
                    unread_count: 0,
                },
                BotSidebarCategoryTab {
                    category: BotSidebarCategory::Bots,
                    needs_attention: 0,
                    unread_count: 3,
                },
                BotSidebarCategoryTab {
                    category: BotSidebarCategory::Groups,
                    needs_attention: 0,
                    unread_count: 2,
                },
            ]
        );

        // Add Cloud Assistant (1 needs_you + 1 SignedOut account) and Linked Peer -> all 5 tabs.
        let mut cloud = make_cloud_bot_status("cloud-1", "Manus", 3_000);
        cloud.unread_count = 1;
        cloud.needs_you.push(BotNeedsYouEntry {
            id: "ny-cloud".to_string(),
            bot_id: cloud.bot.id.clone(),
            bot_name: cloud.bot.name.clone(),
            item_id: None,
            item_number: None,
            session_id: VibexSessionId::parse("session_cloud_home").unwrap(),
            worker_session_id: None,
            title: "Approve email".to_string(),
            detail: String::new(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: None,
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms: 3_000,
        });
        snap.cloud_assistant_accounts
            .push(vibex_core::CloudAssistantAccountView {
                account_id: vibex_core::CloudAssistantAccountId::parse("ca_manus").unwrap(),
                connector_id: vibex_core::CloudAssistantConnectorId::parse("builtin:manus")
                    .unwrap(),
                connector_display_name: "Manus".to_string(),
                bot_id: cloud.bot.id.clone(),
                remote_account_id: "remote-acct-1".to_string(),
                display_name: Some("Manus".to_string()),
                account_email: None,
                accent_color: None,
                connection_state: vibex_core::CloudAssistantConnectionState::SignedOut,
                state_detail: None,
                receive_proactive: true,
                last_synced_at_ms: None,
                capabilities: Default::default(),
                service_home_url: None,
                active_handoff_count: 0,
                pending_approval_count: 0,
                plugin_id: None,
                plugin_version: None,
                created_at_ms: 3_000,
                updated_at_ms: 3_000,
            });
        snap.statuses.push(cloud);
        snap.peer_instances
            .push(make_peer_instance("peer-a", "Alex", true));

        let full_tabs = compute_sidebar_category_tabs(&snap);
        assert_eq!(
            full_tabs.iter().map(|t| t.category).collect::<Vec<_>>(),
            vec![
                BotSidebarCategory::All,
                BotSidebarCategory::Bots,
                BotSidebarCategory::Groups,
                BotSidebarCategory::Cloud,
                BotSidebarCategory::Linked,
            ]
        );
        let cloud_tab = full_tabs
            .iter()
            .find(|t| t.category == BotSidebarCategory::Cloud)
            .expect("Cloud tab present");
        assert_eq!(cloud_tab.needs_attention, 2);
        assert_eq!(cloud_tab.unread_count, 1);

        // Non-focal offline runtime in Tabs mode omits Linked and suppresses unread/attention.
        let mut remote_bot = make_bot_status("rb1", "Remote Bot", 1_000);
        remote_bot.unread_count = 4;
        snap.multi_instance_mode = BotSidebarMultiInstanceMode::Tabs;
        snap.selected_runtime_id = Some("remote-1".to_string());
        snap.runtime_sections = vec![BotRuntimeSectionSnapshot {
            runtime_id: "remote-1".to_string(),
            display_name: "Remote".to_string(),
            is_local: false,
            is_focal: false,
            is_online: false,
            statuses: vec![remote_bot],
            rooms: vec![make_room("r-rem", "Remote Room", 1_000, 1_000)],
            room_unread_counts: HashMap::from([("r-rem".to_string(), 5)]),
            ..Default::default()
        }];
        let remote_tabs = compute_sidebar_category_tabs(&snap);
        assert_eq!(
            remote_tabs,
            vec![
                BotSidebarCategoryTab {
                    category: BotSidebarCategory::All,
                    needs_attention: 0,
                    unread_count: 0,
                },
                BotSidebarCategoryTab {
                    category: BotSidebarCategory::Bots,
                    needs_attention: 0,
                    unread_count: 0,
                },
                BotSidebarCategoryTab {
                    category: BotSidebarCategory::Groups,
                    needs_attention: 0,
                    unread_count: 0,
                },
            ]
        );
    }

    #[test]
    fn resolve_effective_category_and_target_mapping_cover_all_targets() {
        let local_bot = make_bot_status("local-1", "Local", 1_000);
        let cloud_bot = make_cloud_bot_status("cloud-1", "Manus", 2_000);
        let mut snap = BotSpaceSnapshot::default();
        snap.statuses.push(local_bot.clone());
        snap.statuses.push(cloud_bot.clone());

        assert_eq!(
            category_for_view_target(
                &crate::bridge::BotSpaceViewTarget::Bot(local_bot.bot.id.clone()),
                &snap
            ),
            Some(BotSidebarCategory::Bots)
        );
        assert_eq!(
            category_for_view_target(
                &crate::bridge::BotSpaceViewTarget::Bot(cloud_bot.bot.id.clone()),
                &snap
            ),
            Some(BotSidebarCategory::Cloud)
        );
        assert_eq!(
            category_for_view_target(
                &crate::bridge::BotSpaceViewTarget::Room("room-1".to_string()),
                &snap
            ),
            Some(BotSidebarCategory::Groups)
        );
        assert_eq!(
            category_for_view_target(
                &crate::bridge::BotSpaceViewTarget::PeerBot {
                    instance_id: "peer-1".to_string(),
                    bot_id: bid("p1"),
                },
                &snap
            ),
            Some(BotSidebarCategory::Linked)
        );
        assert_eq!(
            category_for_view_target(&crate::bridge::BotSpaceViewTarget::CreateBot, &snap),
            None
        );

        let tabs = vec![
            BotSidebarCategoryTab {
                category: BotSidebarCategory::All,
                needs_attention: 0,
                unread_count: 0,
            },
            BotSidebarCategoryTab {
                category: BotSidebarCategory::Bots,
                needs_attention: 0,
                unread_count: 0,
            },
            BotSidebarCategoryTab {
                category: BotSidebarCategory::Groups,
                needs_attention: 0,
                unread_count: 0,
            },
        ];
        assert_eq!(
            resolve_effective_category(BotSidebarCategory::Groups, &tabs),
            BotSidebarCategory::Groups
        );
        assert_eq!(
            resolve_effective_category(BotSidebarCategory::Cloud, &tabs),
            BotSidebarCategory::All
        );
        assert_eq!(
            resolve_effective_category(BotSidebarCategory::Bots, &[]),
            BotSidebarCategory::All
        );
    }

    #[test]
    fn filter_linked_colleagues_sorts_online_first_and_filters_by_query_and_status() {
        let mut snap = BotSpaceSnapshot::default();
        snap.peer_instances
            .push(make_peer_instance("peer-z", "Zoe", false));
        snap.peer_instances
            .push(make_peer_instance("peer-b", "Bob", true));
        snap.peer_instances
            .push(make_peer_instance("peer-a", "Alex", true));
        snap.remote_peer_bots.insert(
            "peer-a".to_string(),
            vec![
                make_peer_bot("pa1", "Backend Helper", false),
                make_peer_bot("pa2", "Paused Helper", true),
            ],
        );
        snap.remote_peer_bots.insert(
            "peer-b".to_string(),
            vec![make_peer_bot("pb1", "Design", false)],
        );
        snap.remote_peer_bots.insert(
            "peer-z".to_string(),
            vec![make_peer_bot("pz1", "Ops Bot", false)],
        );

        // Online peers come first (Alex, Bob), then offline (Zoe).
        let all = filter_linked_colleagues(&snap, "", false, false);
        assert_eq!(
            all.iter()
                .map(|(p, _)| p.display_name.as_str())
                .collect::<Vec<_>>(),
            vec!["Alex", "Bob", "Zoe"]
        );

        // `active_only` hides offline peers; `hide_paused` hides paused remote bots.
        let active_no_paused = filter_linked_colleagues(&snap, "", true, true);
        assert_eq!(
            active_no_paused
                .iter()
                .map(|(p, _)| p.display_name.as_str())
                .collect::<Vec<_>>(),
            vec!["Alex", "Bob"]
        );
        assert_eq!(active_no_paused[0].1.len(), 1);
        assert_eq!(active_no_paused[0].1[0].name, "Backend Helper");

        // Query matching a remote bot name isolates that peer and matching bot only.
        let by_bot = filter_linked_colleagues(&snap, "backend", false, false);
        assert_eq!(by_bot.len(), 1);
        assert_eq!(by_bot[0].0.display_name, "Alex");
        assert_eq!(by_bot[0].1.len(), 1);
        assert_eq!(by_bot[0].1[0].name, "Backend Helper");

        // Query matching a peer's display name keeps its eligible bots.
        let by_peer = filter_linked_colleagues(&snap, "zoe", false, false);
        assert_eq!(by_peer.len(), 1);
        assert_eq!(by_peer[0].0.display_name, "Zoe");
        assert_eq!(by_peer[0].1.len(), 1);
    }

    #[test]
    fn collect_visible_search_hits_isolates_all_five_categories() {
        let mut snap = BotSpaceSnapshot::default();
        snap.statuses
            .push(make_bot_status("local-1", "Alpha Local", 1_000));
        snap.statuses
            .push(make_cloud_bot_status("cloud-1", "Alpha Manus", 2_000));
        snap.rooms
            .push(make_room("room-1", "Alpha Group", 1_500, 1_500));
        snap.peer_instances
            .push(make_peer_instance("peer-1", "Alex", true));
        snap.remote_peer_bots.insert(
            "peer-1".to_string(),
            vec![make_peer_bot("pb-1", "Alpha Remote", false)],
        );

        assert_eq!(
            collect_visible_search_hits(
                &snap,
                "alpha",
                BotSidebarCategory::Bots,
                false,
                false,
                BotSidebarSort::Created
            ),
            vec![SidebarSearchHit::Bot {
                runtime_id: None,
                bot_id: bid("local-1"),
            }]
        );
        assert_eq!(
            collect_visible_search_hits(
                &snap,
                "alpha",
                BotSidebarCategory::Groups,
                false,
                false,
                BotSidebarSort::Created
            ),
            vec![SidebarSearchHit::Room {
                runtime_id: None,
                room_id: "room-1".to_string(),
            }]
        );
        assert_eq!(
            collect_visible_search_hits(
                &snap,
                "alpha",
                BotSidebarCategory::Cloud,
                false,
                false,
                BotSidebarSort::Created
            ),
            vec![SidebarSearchHit::Bot {
                runtime_id: None,
                bot_id: bid("cloud-1"),
            }]
        );
        assert_eq!(
            collect_visible_search_hits(
                &snap,
                "alpha",
                BotSidebarCategory::Linked,
                false,
                false,
                BotSidebarSort::Created
            ),
            vec![SidebarSearchHit::PeerBot {
                instance_id: "peer-1".to_string(),
                bot_id: bid("pb-1"),
            }]
        );
        assert_eq!(
            collect_visible_search_hits(
                &snap,
                "alpha",
                BotSidebarCategory::All,
                false,
                false,
                BotSidebarSort::Created
            )
            .len(),
            4
        );
    }

    #[test]
    fn sidebar_category_pills_switch_views_auto_collapse_and_rescue_cross_tab_search() {
        use std::{cell::RefCell, sync::Mutex};

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{Root, component},
        };

        struct DummyTextEngine;
        impl TextEngine for DummyTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 7.0),
                    height: Points(14.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        enum HarnessAction {
            SetSearch(String),
            SetTarget(crate::bridge::BotSpaceViewTarget),
        }

        type CategorySetup = (
            BotSpaceSnapshot,
            Arc<BotSpaceBridge>,
            Arc<Mutex<Option<HarnessAction>>>,
        );
        thread_local! {
            static CAT_SETUP: RefCell<Option<CategorySetup>> = const { RefCell::new(None) };
        }

        #[component]
        fn CategoryHarness() -> impl IntoElement {
            let (initial_snap, bridge, action_slot) = CAT_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("category harness setup");
            let snapshot = signal(Arc::new(initial_snap));
            let signals = BotSidebarSignals::new();
            let avatar_clock = crate::avatar::use_avatar_clock();

            view()
                .relative()
                .size_full()
                .on_press(move || {
                    if let Some(action) = action_slot.lock().unwrap().take() {
                        match action {
                            HarnessAction::SetSearch(q) => {
                                signals.search_open.set(true);
                                signals.search_query.set(q);
                            }
                            HarnessAction::SetTarget(target) => {
                                let mut next = (*snapshot.get_untracked()).clone();
                                next.revision += 1;
                                next.target = target;
                                snapshot.set(Arc::new(next));
                            }
                        }
                    }
                })
                .child(render_sidebar_root(snapshot, bridge, signals, avatar_clock))
        }

        let mut snap = BotSpaceSnapshot {
            revision: 1,
            locale: BotSpaceLocale::ZhCn,
            ..Default::default()
        };
        // 6 local Bots trigger default collapse for Cloud/Linked sections in `All`.
        for idx in 1..=6 {
            snap.statuses.push(make_bot_status(
                &format!("local-{idx}"),
                &format!("本地助手{idx}"),
                1_000 + (idx as i64) * 100,
            ));
        }
        snap.rooms
            .push(make_room("room-test", "发布群", 2_000, 2_000));
        snap.room_unread_counts.insert("room-test".to_string(), 2);

        let cloud_bot = make_cloud_bot_status("cloud-manus", "Manus", 3_000);
        let cloud_bot_id = cloud_bot.bot.id.clone();
        snap.statuses.push(cloud_bot);

        snap.peer_instances
            .push(make_peer_instance("peer-alex", "Alex", true));
        snap.remote_peer_bots.insert(
            "peer-alex".to_string(),
            vec![make_peer_bot("peer-be", "后端架构 Bot", false)],
        );
        snap.target = crate::bridge::BotSpaceViewTarget::Bot(snap.statuses[0].bot.id.clone());

        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());
        let action_slot: Arc<Mutex<Option<HarnessAction>>> = Arc::new(Mutex::new(None));
        CAT_SETUP.with(|slot| {
            *slot.borrow_mut() = Some((snap, bridge, action_slot.clone()));
        });

        let mut core = Core::new(
            DummyTextEngine,
            Size {
                width: Points(256.0),
                height: Points(640.0),
            },
        );
        let root = Root::new::<CategoryHarness>(|| ());
        core.mount_root(&root);

        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut pressable: HashSet<NodeId> = HashSet::new();
        let mut live_texts: HashMap<NodeId, String> = HashMap::new();
        let mut trigger_id: Option<NodeId> = None;

        fn drain(
            core: &mut Core<DummyTextEngine>,
            parents: &mut HashMap<NodeId, NodeId>,
            pressable: &mut HashSet<NodeId>,
            live_texts: &mut HashMap<NodeId, String>,
            trigger_id: &mut Option<NodeId>,
        ) {
            for _ in 0..4 {
                let Some(batch) = core.commit() else {
                    break;
                };
                for item in batch.items {
                    match item {
                        MountItem::Create { id, kind } => {
                            if trigger_id.is_none() && kind == nsh_core::ViewKind::View {
                                *trigger_id = Some(id);
                            }
                        }
                        MountItem::Insert { parent, child, .. } => {
                            parents.insert(child, parent);
                        }
                        MountItem::Text { id, text, .. } => {
                            live_texts.insert(id, text.text.to_string());
                        }
                        MountItem::Events { id, events } => {
                            if events.contains(EventKind::Press) {
                                pressable.insert(id);
                            } else {
                                pressable.remove(&id);
                            }
                        }
                        MountItem::Remove { id, .. } | MountItem::Delete { id } => {
                            parents.remove(&id);
                            pressable.remove(&id);
                            live_texts.remove(&id);
                        }
                        _ => {}
                    }
                }
            }
        }

        let press_label = |core: &mut Core<DummyTextEngine>,
                           label: &str,
                           trigger_id: NodeId,
                           live_texts: &HashMap<NodeId, String>,
                           parents: &HashMap<NodeId, NodeId>,
                           pressable: &HashSet<NodeId>| {
            let target_btn = live_texts
                .iter()
                .filter(|(_, text)| text.as_str() == label)
                .find_map(|(id, _)| {
                    let mut cur = *id;
                    loop {
                        if cur == trigger_id {
                            return None;
                        }
                        if pressable.contains(&cur) {
                            return Some(cur);
                        }
                        cur = *parents.get(&cur)?;
                    }
                })
                .unwrap_or_else(|| {
                    panic!("expected pressable sidebar control with text {label:?}")
                });
            core.component_event(target_btn, EventKind::Press, &EventPayload::None);
        };

        drain(
            &mut core,
            &mut parents,
            &mut pressable,
            &mut live_texts,
            &mut trigger_id,
        );
        let trigger_id = trigger_id.expect("root view mounted");
        let mut ignored_trigger = Some(trigger_id);

        // All 5 category pills render; secondary sections auto-collapse with >= 6 local Bots.
        for pill in ["全部", "Bots", "群聊", "云端", "互联"] {
            assert!(
                live_texts.values().any(|t| t == pill),
                "expected top category pill {pill:?}"
            );
        }
        assert!(live_texts.values().any(|t| t == "本地助手1"));
        assert!(live_texts.values().any(|t| t == "发布群"));
        assert!(
            !live_texts.values().any(|t| t == "Manus"),
            "Cloud Assistants should auto-collapse in All when local Bots >= 6"
        );
        assert!(
            !live_texts.values().any(|t| t == "后端架构 Bot"),
            "Linked Bots should auto-collapse in All when local Bots >= 6"
        );

        // Switch to Cloud tab: Manus is directly expanded, local Bots & rooms hidden, no "清除筛选" bar.
        press_label(
            &mut core,
            "云端",
            trigger_id,
            &live_texts,
            &parents,
            &pressable,
        );
        drain(
            &mut core,
            &mut parents,
            &mut pressable,
            &mut live_texts,
            &mut ignored_trigger,
        );
        assert!(live_texts.values().any(|t| t == "Manus"));
        assert!(!live_texts.values().any(|t| t == "本地助手1"));
        assert!(!live_texts.values().any(|t| t == "发布群"));
        assert!(
            !live_texts.values().any(|t| t == "清除筛选"),
            "category switching must not trigger status filter footer"
        );

        // Switch to Linked tab: peer Bot is directly expanded and Manus is hidden.
        press_label(
            &mut core,
            "互联",
            trigger_id,
            &live_texts,
            &parents,
            &pressable,
        );
        drain(
            &mut core,
            &mut parents,
            &mut pressable,
            &mut live_texts,
            &mut ignored_trigger,
        );
        assert!(live_texts.values().any(|t| t == "Alex"));
        assert!(live_texts.values().any(|t| t == "后端架构 Bot"));
        assert!(!live_texts.values().any(|t| t == "Manus"));

        // Switch to Groups tab: only room renders (no Linked peer leakage).
        press_label(
            &mut core,
            "群聊",
            trigger_id,
            &live_texts,
            &parents,
            &pressable,
        );
        drain(
            &mut core,
            &mut parents,
            &mut pressable,
            &mut live_texts,
            &mut ignored_trigger,
        );
        assert!(live_texts.values().any(|t| t == "发布群"));
        assert!(!live_texts.values().any(|t| t == "Alex"));
        assert!(!live_texts.values().any(|t| t == "本地助手1"));

        // Search "Manus" while inside Groups tab -> cross-tab rescue -> click "查看全部结果".
        *action_slot.lock().unwrap() = Some(HarnessAction::SetSearch("Manus".to_string()));
        core.component_event(trigger_id, EventKind::Press, &EventPayload::None);
        drain(
            &mut core,
            &mut parents,
            &mut pressable,
            &mut live_texts,
            &mut ignored_trigger,
        );
        assert!(live_texts.values().any(|t| t == "当前「群聊」无匹配"));
        assert!(
            live_texts
                .values()
                .any(|t| t == "但在「全部」中找到 1 个结果")
        );
        press_label(
            &mut core,
            "查看全部结果",
            trigger_id,
            &live_texts,
            &parents,
            &pressable,
        );
        drain(
            &mut core,
            &mut parents,
            &mut pressable,
            &mut live_texts,
            &mut ignored_trigger,
        );
        assert!(
            live_texts.values().any(|t| t == "Manus"),
            "clicking Show all results should reveal Manus with query preserved"
        );

        // Clear search, switch to Bots tab, then open Manus via target change -> auto-syncs to Cloud tab.
        *action_slot.lock().unwrap() = Some(HarnessAction::SetSearch(String::new()));
        core.component_event(trigger_id, EventKind::Press, &EventPayload::None);
        drain(
            &mut core,
            &mut parents,
            &mut pressable,
            &mut live_texts,
            &mut ignored_trigger,
        );
        press_label(
            &mut core,
            "Bots",
            trigger_id,
            &live_texts,
            &parents,
            &pressable,
        );
        drain(
            &mut core,
            &mut parents,
            &mut pressable,
            &mut live_texts,
            &mut ignored_trigger,
        );
        assert!(live_texts.values().any(|t| t == "本地助手1"));
        assert!(
            !live_texts.values().any(|t| t == "发布群"),
            "Bots tab must hide Group Rooms"
        );
        assert!(!live_texts.values().any(|t| t == "Manus"));

        *action_slot.lock().unwrap() = Some(HarnessAction::SetTarget(
            crate::bridge::BotSpaceViewTarget::Bot(cloud_bot_id),
        ));
        core.component_event(trigger_id, EventKind::Press, &EventPayload::None);
        drain(
            &mut core,
            &mut parents,
            &mut pressable,
            &mut live_texts,
            &mut ignored_trigger,
        );
        assert!(
            live_texts.values().any(|t| t == "Manus"),
            "target switch to Cloud Assistant while on Bots tab should auto-switch to Cloud tab"
        );
    }
}
