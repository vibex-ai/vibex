//! Native Shell (`nsh`) Global Search / Command Palette surface.
//!
//! 100% borderless tonal color-block design with instant scope filtering
//! (`All` / `Sessions` / `Agents` / `Settings` / `Actions`), full keyboard
//! navigation (`↑`/`↓`/`Enter`/`Esc`/`Tab`), multi-span match highlights,
//! `vibex-brands` agent marks, and live full-text indexing status.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures_util::StreamExt as _;
use nsh_base::{button, input};
use nsh_core::{
    RevealOptions, ScrollAlignment,
    element::ImageSrc,
    keymap::{OverFocused, When},
    prelude::*,
};

use crate::{
    controls::{
        SegmentOption, empty_state, highlighted_inline_text, icon_btn, keycap, neutral_badge,
        segmented_control, tonal_tooltip,
    },
    icons,
    theme::{
        TopbarAppearance, TopbarLocale, TopbarTheme, TopbarThemePalette, apply_ui_font, with_alpha,
    },
};

/// Category filter tabs inside Global Search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlobalSearchScope {
    #[default]
    All,
    Sessions,
    Agents,
    Settings,
    Actions,
}

impl GlobalSearchScope {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Sessions,
        Self::Agents,
        Self::Settings,
        Self::Actions,
    ];

    pub fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Sessions => 1,
            Self::Agents => 2,
            Self::Settings => 3,
            Self::Actions => 4,
        }
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(Self::All)
    }

    pub fn next(self) -> Self {
        Self::from_index((self.index() + 1) % Self::ALL.len())
    }

    pub fn prev(self) -> Self {
        Self::from_index((self.index() + Self::ALL.len() - 1) % Self::ALL.len())
    }
}

/// One projected row inside a Global Search section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalSearchEntry {
    Session {
        section_index: usize,
        row_index: usize,
        session_id: String,
        /// Owning runtime id (`"local"` or remote runtime id).
        runtime_id: Option<String>,
        /// Non-local remote host pill label; `None` for local sessions (remote denoising).
        host_badge: Option<String>,
        agent_id: String,
        agent_label: String,
        title: String,
        title_highlights: Vec<(usize, usize)>,
        project_name: Option<String>,
        excerpt: Option<String>,
        excerpt_highlights: Vec<(usize, usize)>,
        relative_time: String,
    },
    Agent {
        section_index: usize,
        row_index: usize,
        agent_id: String,
        label: String,
        label_highlights: Vec<(usize, usize)>,
        hint: String,
    },
    Setting {
        section_index: usize,
        row_index: usize,
        title: String,
        title_highlights: Vec<(usize, usize)>,
        section_label: String,
    },
    Action {
        section_index: usize,
        row_index: usize,
        action_id: String,
        label: String,
        icon_kind: String,
        icon_data_uri: Option<String>,
        shortcut: Option<String>,
        enabled: bool,
    },
}

impl GlobalSearchEntry {
    pub fn coordinates(&self) -> (usize, usize) {
        match self {
            Self::Session {
                section_index,
                row_index,
                ..
            }
            | Self::Agent {
                section_index,
                row_index,
                ..
            }
            | Self::Setting {
                section_index,
                row_index,
                ..
            }
            | Self::Action {
                section_index,
                row_index,
                ..
            } => (*section_index, *row_index),
        }
    }

    pub fn is_enabled(&self) -> bool {
        match self {
            Self::Action { enabled, .. } => *enabled,
            _ => true,
        }
    }
}

/// Host filter chip for cross-instance Global Search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalSearchHostFilter {
    /// `None` represents "All hosts"; `Some(runtime_id)` narrows to one host.
    pub id: Option<String>,
    pub label: String,
    pub is_local: bool,
    pub is_online: bool,
}

/// Grouped search results section projected from the desktop workbench.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalSearchSection {
    pub scope: GlobalSearchScope,
    pub heading: String,
    pub entries: Vec<GlobalSearchEntry>,
}

/// Localized labels supplied by the host desktop locale table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalSearchLabels {
    pub placeholder: String,
    pub no_results: String,
    pub loading: String,
    pub hint: String,
    pub close: String,
    pub scope_all: String,
    pub scope_sessions: String,
    pub scope_agents: String,
    pub scope_settings: String,
    pub scope_actions: String,
}

impl Default for GlobalSearchLabels {
    fn default() -> Self {
        Self {
            placeholder: "Search sessions, agents, settings, and actions".to_string(),
            no_results: "No matching sessions, agents, settings, or actions".to_string(),
            loading: "Indexing session content…".to_string(),
            hint: "↑↓ to navigate · ↵ to open · Esc to close".to_string(),
            close: "Close search".to_string(),
            scope_all: "All".to_string(),
            scope_sessions: "Sessions".to_string(),
            scope_agents: "Agents".to_string(),
            scope_settings: "Settings".to_string(),
            scope_actions: "Actions".to_string(),
        }
    }
}

/// Complete immutable snapshot pushed from `VibexWorkbench` to `GlobalSearchRoot`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GlobalSearchSnapshot {
    pub revision: u64,
    pub locale: TopbarLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<TopbarThemePalette>,
    pub appearance: TopbarAppearance,
    pub query: String,
    pub index_loading: bool,
    pub scanning: bool,
    pub host_filters: Arc<[GlobalSearchHostFilter]>,
    pub active_host_filter: Option<String>,
    pub sections: Arc<[GlobalSearchSection]>,
    pub labels: GlobalSearchLabels,
}

/// User intents emitted from `GlobalSearchRoot` back to `VibexWorkbench`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalSearchCommand {
    QueryChanged(String),
    SelectHostFilter(Option<String>),
    Activate { section: usize, row: usize },
    Close,
}

/// Typed bidirectional bridge between GPUI and `GlobalSearchRoot`.
pub struct GlobalSearchBridge {
    latest: Mutex<Arc<GlobalSearchSnapshot>>,
    subscribers: Mutex<Vec<UnboundedSender<Arc<GlobalSearchSnapshot>>>>,
    command_tx: UnboundedSender<GlobalSearchCommand>,
    reduced_motion: AtomicBool,
}

impl GlobalSearchBridge {
    pub fn new(
        initial: Arc<GlobalSearchSnapshot>,
    ) -> (Arc<Self>, UnboundedReceiver<GlobalSearchCommand>) {
        let (command_tx, command_rx) = mpsc::unbounded();
        let reduced = initial.appearance.reduced_motion;
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            subscribers: Mutex::new(Vec::new()),
            command_tx,
            reduced_motion: AtomicBool::new(reduced),
        });
        (bridge, command_rx)
    }

    pub fn latest_snapshot(&self) -> Arc<GlobalSearchSnapshot> {
        self.latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn push_snapshot(&self, snapshot: Arc<GlobalSearchSnapshot>) {
        self.reduced_motion
            .store(snapshot.appearance.reduced_motion, Ordering::Relaxed);
        *self
            .latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Arc::clone(&snapshot);
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(Arc::clone(&snapshot)).is_ok());
    }

    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<Arc<GlobalSearchSnapshot>> {
        let (tx, rx) = mpsc::unbounded();
        let current = self.latest_snapshot();
        let _ = tx.unbounded_send(current);
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    pub fn send(&self, cmd: GlobalSearchCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        self.reduced_motion.store(reduced, Ordering::Relaxed);
    }
}

fn use_search_bridge() -> (Arc<GlobalSearchBridge>, Signal<Arc<GlobalSearchSnapshot>>) {
    let bridge: Arc<GlobalSearchBridge> = engine_context::<Arc<GlobalSearchBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| GlobalSearchBridge::new(Arc::new(GlobalSearchSnapshot::default())).0);

    let snapshot = signal(bridge.latest_snapshot());
    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });

    (bridge, snapshot)
}

/// Flatten selectable `(section_index, row_index)` pairs visible under `scope`.
fn visible_selectable_coords(
    sections: &[GlobalSearchSection],
    scope: GlobalSearchScope,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for section in sections {
        if scope != GlobalSearchScope::All && section.scope != scope {
            continue;
        }
        for entry in &section.entries {
            if entry.is_enabled() {
                out.push(entry.coordinates());
            }
        }
    }
    out
}

fn scope_count(sections: &[GlobalSearchSection], scope: GlobalSearchScope) -> usize {
    sections
        .iter()
        .filter(|s| scope == GlobalSearchScope::All || s.scope == scope)
        .map(|s| s.entries.len())
        .sum()
}

fn step_selection(
    selectable: &[(usize, usize)],
    current: Option<(usize, usize)>,
    delta: isize,
) -> Option<(usize, usize)> {
    if selectable.is_empty() {
        return None;
    }
    let next = match current.and_then(|cur| selectable.iter().position(|item| item == &cur)) {
        Some(pos) => {
            let len = selectable.len() as isize;
            ((pos as isize + delta).rem_euclid(len)) as usize
        }
        None => {
            if delta < 0 {
                selectable.len() - 1
            } else {
                0
            }
        }
    };
    Some(selectable[next])
}

/// Root NSH component mounted inside the desktop Global Search overlay.
#[component]
pub fn GlobalSearchRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_search_bridge();

    let query_signal = signal(snapshot.get_untracked().query.clone());
    let active_scope = signal(GlobalSearchScope::All);
    let selected_coord = signal(None::<(usize, usize)>);
    let last_query_seen = signal(String::new());
    let scroll_ref = element_ref();
    let row_refs: Stored<HashMap<(usize, usize), ElementRef>> = stored(HashMap::new());

    // Keep local query & default selection aligned when snapshot refreshes.
    effect(move || {
        let snap = snapshot.get();
        let scope = active_scope.get();
        let selectable = visible_selectable_coords(&snap.sections, scope);
        let prev_q = last_query_seen.get_untracked();
        if snap.query != prev_q {
            last_query_seen.set(snap.query.clone());
            if query_signal.get_untracked() != snap.query {
                query_signal.set(snap.query.clone());
            }
            selected_coord.set(selectable.first().copied());
            scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), false);
        } else {
            let cur = selected_coord.get_untracked();
            if cur.is_none_or(|c| !selectable.contains(&c)) {
                selected_coord.set(selectable.first().copied());
            }
        }
    });

    let theme_memo = computed(move || {
        snapshot.with(|s| TopbarTheme::from_optional(s.theme_palette, s.dark_mode))
    });

    let move_selection = move |delta: isize| {
        let snap = snapshot.get_untracked();
        let scope = active_scope.get_untracked();
        let selectable = visible_selectable_coords(&snap.sections, scope);
        let next = step_selection(&selectable, selected_coord.get_untracked(), delta);
        selected_coord.set(next);
        if let Some(coord) = next {
            if selectable.first().copied() == Some(coord) {
                // Bring the first section heading back into view together with row 0.
                scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), false);
            } else if let Some(row_ref) = row_refs.with(|map| map.get(&coord).copied()) {
                row_ref.reveal(
                    RevealOptions::default()
                        .vertical(ScrollAlignment::Nearest)
                        .horizontal(ScrollAlignment::Nearest)
                        .animated(false),
                );
            }
        }
    };

    let switch_scope = move |next: GlobalSearchScope| {
        active_scope.set(next);
        let snap = snapshot.get_untracked();
        let first = visible_selectable_coords(&snap.sections, next)
            .first()
            .copied();
        selected_coord.set(first);
        scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), false);
    };

    let b_enter = bridge.clone();
    let activate_selected = move || {
        let snap = snapshot.get_untracked();
        let scope = active_scope.get_untracked();
        let selectable = visible_selectable_coords(&snap.sections, scope);
        let target = selected_coord
            .get_untracked()
            .filter(|c| selectable.contains(c))
            .or_else(|| selectable.first().copied());
        if let Some((section, row)) = target {
            b_enter.send(GlobalSearchCommand::Activate { section, row });
        }
    };

    // Authoritative keyboard bindings active even while the search text input
    // has focus (`OverFocused::Always`). `input().on_key_press` only reports
    // text-editing keys (typed chars / Backspace / Enter) and never fires for
    // arrow keys, Tab, or Escape. Left/Right arrows are intentionally left
    // unbound so users can move the text caret inside the search input; scope
    // tabs switch via `Tab` / `Shift+Tab`.
    on_key_with(
        "up",
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Always,
            repeat: true,
            pass_through: false,
            ..Default::default()
        },
        move |_| move_selection(-1),
    );

    on_key_with(
        "down",
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Always,
            repeat: true,
            pass_through: false,
            ..Default::default()
        },
        move |_| move_selection(1),
    );

    let b_keys_esc = bridge.clone();
    on_key_with(
        "escape",
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Always,
            repeat: false,
            pass_through: false,
            ..Default::default()
        },
        move |_| {
            let cur_q = query_signal.get_untracked();
            if !cur_q.is_empty() {
                query_signal.set(String::new());
                b_keys_esc.send(GlobalSearchCommand::QueryChanged(String::new()));
            } else {
                b_keys_esc.send(GlobalSearchCommand::Close);
            }
        },
    );

    on_key_with(
        "tab",
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Always,
            repeat: false,
            pass_through: false,
            ..Default::default()
        },
        move |_| switch_scope(active_scope.get_untracked().next()),
    );

    on_key_with(
        "shift+tab",
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Always,
            repeat: false,
            pass_through: false,
            ..Default::default()
        },
        move |_| switch_scope(active_scope.get_untracked().prev()),
    );

    // Fallback Enter activation when focus has moved away from the text input
    // (when the input is focused, `input().on_submit` handles Enter cleanly
    // without interfering with IME candidate confirmation).
    let activate_on_key = activate_selected.clone();
    on_key_with(
        "enter",
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Never,
            repeat: false,
            pass_through: false,
            ..Default::default()
        },
        move |_| activate_on_key(),
    );

    // Header: full-width search bar row + subtle hairline + scope/host filter controls.
    let b_input_change = bridge.clone();
    let activate_on_submit = activate_selected;
    let search_header = {
        let b_clear = bridge.clone();
        let b_host_filter = bridge.clone();
        view()
            .flex_col()
            .w_full()
            .flex_shrink_0()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .w_full()
                    .h(px(50.0))
                    .px(px(16.0))
                    .child(
                        svg(icons::search())
                            .size(px(18.0))
                            .flex_shrink_0()
                            .text_color(move || theme_memo.get().fg_muted),
                    )
                    .child(
                        view().flex_1().min_w(px(0.0)).child(
                            input()
                                .w_full()
                                .auto_focus(true)
                                .value(move || query_signal.get())
                                .placeholder(move || {
                                    snapshot.with(|s| s.labels.placeholder.clone())
                                })
                                .placeholder_color(move || theme_memo.get().fg_muted)
                                .caret_color(move || theme_memo.get().primary)
                                .text_size(px(15.0))
                                .text_color(move || theme_memo.get().fg)
                                .on_change(move |val: &str| {
                                    let next = val.to_string();
                                    query_signal.set(next.clone());
                                    b_input_change.send(GlobalSearchCommand::QueryChanged(next));
                                })
                                .on_submit(move |_: &str| {
                                    activate_on_submit();
                                }),
                        ),
                    )
                    .child(dynamic(move || {
                        let theme = theme_memo.get();
                        let has_query = !query_signal.get().is_empty();
                        let b_clear = b_clear.clone();
                        let mut trailing = view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0();
                        if has_query {
                            trailing = trailing.child(icon_btn(
                                icons::x_mark(),
                                22.0,
                                12.5,
                                theme.fg_secondary,
                                Some(theme.surface_subtle),
                                false,
                                theme,
                                move || {
                                    query_signal.set(String::new());
                                    b_clear.send(GlobalSearchCommand::QueryChanged(String::new()));
                                },
                            ));
                        }
                        trailing.child(keycap("Esc", theme)).into_element()
                    })),
            )
            // Subtle full-width hairline separating the search bar from filter controls
            .child(view().w_full().h(px(1.0)).flex_shrink_0().bg(move || {
                let theme = theme_memo.get();
                with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.07 })
            }))
            // Scope filter segmented pills + optional cross-instance host filter strip
            .child(
                view()
                    .flex_col()
                    .w_full()
                    .px(px(14.0))
                    .pt(px(10.0))
                    .pb(px(10.0))
                    .child(dynamic(move || {
                        let snap = snapshot.get();
                        let theme = TopbarTheme::from_optional(snap.theme_palette, snap.dark_mode);
                        let cur_scope = active_scope.get();
                        let all_n = scope_count(&snap.sections, GlobalSearchScope::All);
                        let sess_n = scope_count(&snap.sections, GlobalSearchScope::Sessions);
                        let agent_n = scope_count(&snap.sections, GlobalSearchScope::Agents);
                        let set_n = scope_count(&snap.sections, GlobalSearchScope::Settings);
                        let act_n = scope_count(&snap.sections, GlobalSearchScope::Actions);

                        let count_opt = |n: usize| (n > 0).then(|| n.to_string());
                        let options = vec![
                            SegmentOption {
                                label: snap.labels.scope_all.clone(),
                                badge: count_opt(all_n),
                                icon: None,
                            },
                            SegmentOption {
                                label: snap.labels.scope_sessions.clone(),
                                badge: count_opt(sess_n),
                                icon: Some(icons::message_square()),
                            },
                            SegmentOption {
                                label: snap.labels.scope_agents.clone(),
                                badge: count_opt(agent_n),
                                icon: Some(icons::bot()),
                            },
                            SegmentOption {
                                label: snap.labels.scope_settings.clone(),
                                badge: count_opt(set_n),
                                icon: Some(icons::settings()),
                            },
                            SegmentOption {
                                label: snap.labels.scope_actions.clone(),
                                badge: count_opt(act_n),
                                icon: Some(icons::sparkles()),
                            },
                        ];

                        segmented_control(
                            options,
                            cur_scope.index(),
                            false,
                            false,
                            false,
                            30.0,
                            theme,
                            move |idx| {
                                switch_scope(GlobalSearchScope::from_index(idx));
                            },
                        )
                        .into_element()
                    }))
                    // Optional cross-instance host filter strip (hidden in single-host mode)
                    .child(dynamic(move || {
                        let snap = snapshot.get();
                        if snap.host_filters.len() <= 1 {
                            return view().h(px(0.0)).into_element();
                        }
                        let theme = TopbarTheme::from_optional(snap.theme_palette, snap.dark_mode);
                        let mut strip = view()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .pt(px(8.0))
                            .w_full();
                        for filter in snap.host_filters.iter() {
                            let active = snap.active_host_filter == filter.id;
                            let target_id = filter.id.clone();
                            let b_click = b_host_filter.clone();
                            let bg = if active {
                                with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
                            } else {
                                theme.card_bg()
                            };
                            let hover_bg = if active {
                                with_alpha(theme.primary, if theme.dark { 0.28 } else { 0.19 })
                            } else {
                                theme.tile_bg()
                            };
                            let fg = if active {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            };
                            let mut chip = button()
                                .on_press(move || {
                                    b_click.send(GlobalSearchCommand::SelectHostFilter(
                                        target_id.clone(),
                                    ));
                                })
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(bg)
                                .hover(move |s| s.bg(hover_bg));
                            if filter.id.is_some() && !filter.is_local {
                                let dot_color = if filter.is_online {
                                    theme.success
                                } else {
                                    theme.fg_muted
                                };
                                chip = chip.child(
                                    view()
                                        .size(px(5.5))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(dot_color),
                                );
                            }
                            chip = chip.child(
                                text(filter.label.clone())
                                    .text_size(px(11.0))
                                    .font_weight(if active {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(fg),
                            );
                            strip = strip.child(chip);
                        }
                        strip.into_element()
                    })),
            )
    };

    // Scrollable results body (rebuilds only on snapshot/scope changes so
    // row `ElementRef`s stay mounted across ↑/↓ keyboard navigation).
    let b_rows = bridge.clone();
    let results_body = dynamic(move || {
        let snap = snapshot.get();
        let theme = TopbarTheme::from_optional(snap.theme_palette, snap.dark_mode);
        let cur_scope = active_scope.get();

        let filtered_sections: Vec<&GlobalSearchSection> = snap
            .sections
            .iter()
            .filter(|s| cur_scope == GlobalSearchScope::All || s.scope == cur_scope)
            .filter(|s| !s.entries.is_empty())
            .collect();

        row_refs.with(|map| map.clear());

        if filtered_sections.is_empty() {
            if snap.index_loading {
                return render_search_skeleton(theme).into_element();
            }
            return empty_state(icons::search(), snap.labels.no_results.clone(), None, theme)
                .into_element();
        }

        let mut list = view()
            .flex_col()
            .w_full()
            .px(px(10.0))
            .pb(px(12.0))
            .gap(px(12.0));

        for section in filtered_sections {
            let mut group = view().flex_col().w_full().gap(px(3.0));
            group = group.child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(3.0))
                    .child(
                        text(section.heading.clone())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_muted),
                    )
                    .child(neutral_badge(
                        section.entries.len().to_string(),
                        false,
                        theme,
                    )),
            );

            for entry in &section.entries {
                let coords = entry.coordinates();
                let row_ref = element_ref();
                row_refs.with(|map| {
                    map.insert(coords, row_ref);
                });
                let b_click = b_rows.clone();
                group = group.child(render_search_row(
                    entry,
                    &row_ref,
                    theme,
                    selected_coord,
                    b_click,
                ));
            }
            list = list.child(group);
        }

        list.into_element()
    });

    // Tonal footer
    let b_footer_close = bridge.clone();
    let footer = dynamic(move || {
        let snap = snapshot.get();
        let theme = TopbarTheme::from_optional(snap.theme_palette, snap.dark_mode);
        let b_close = b_footer_close.clone();

        let left_status = if snap.scanning || snap.index_loading {
            view()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(view().size(px(7.0)).rounded_full().bg(theme.primary))
                .child(
                    text(snap.labels.loading.clone())
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                )
        } else {
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(keycap("↑↓", theme))
                        .child(
                            text(snap.locale.tr("Navigate", "选择", "選擇"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(keycap("↵", theme))
                        .child(
                            text(snap.locale.tr("Open", "打开", "開啟"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(keycap("Tab", theme))
                        .child(
                            text(snap.locale.tr("Filter", "切换分组", "切換分組"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                )
        };

        let close_tip = snap.labels.close.clone();
        apply_ui_font(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .h(px(38.0))
                .px(px(14.0))
                .flex_shrink_0()
                .bg(theme.footer_bg())
                .child(left_status)
                .child(
                    icon_btn(
                        icons::x_mark(),
                        24.0,
                        13.0,
                        theme.fg_muted,
                        None,
                        false,
                        theme,
                        move || b_close.send(GlobalSearchCommand::Close),
                    )
                    .tooltip(tonal_tooltip(close_tip, theme)),
                ),
            &snap.appearance,
        )
        .into_element()
    });

    view()
        .flex_col()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bg(move || theme_memo.get().shell_bg())
        .child(search_header)
        .child(
            scroll()
                .element_ref(&scroll_ref)
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .smooth_wheel(true)
                .child(results_body),
        )
        .child(footer)
}

fn render_search_row(
    entry: &GlobalSearchEntry,
    row_ref: &ElementRef,
    theme: TopbarTheme,
    selected_coord: Signal<Option<(usize, usize)>>,
    bridge: Arc<GlobalSearchBridge>,
) -> impl IntoElement {
    let coords = entry.coordinates();
    let enabled = entry.is_enabled();
    let selected_bg = theme.selected_row_bg();
    let hover_bg = theme.hover_row_bg();
    let transparent: Hsla = rgba(0x00000000).into();

    let mut content = view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .bg(move || {
            if selected_coord.get() == Some(coords) {
                selected_bg
            } else {
                transparent
            }
        })
        .transition_all()
        .duration(90.0)
        .ease_out();

    // Left tonal accent indicator bar for the keyboard-selected row.
    content = content.child(
        view()
            .w(px(3.0))
            .h(px(20.0))
            .rounded_full()
            .flex_shrink_0()
            .bg(move || {
                if selected_coord.get() == Some(coords) {
                    theme.primary
                } else {
                    transparent
                }
            }),
    );

    match entry {
        GlobalSearchEntry::Session {
            agent_id,
            agent_label,
            title,
            title_highlights,
            host_badge,
            project_name,
            excerpt,
            excerpt_highlights,
            relative_time,
            ..
        } => {
            let brand = icons::agent_brand_src(agent_id, agent_label);

            let mut meta_row = view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .w_full()
                .min_w(px(0.0));

            if let Some(host) = host_badge.as_deref().filter(|h| !h.is_empty()) {
                meta_row = meta_row.child(remote_host_pill(host.to_string(), theme));
            }
            if let Some(project) = project_name.as_deref().filter(|p| !p.is_empty()) {
                meta_row = meta_row.child(neutral_badge(project.to_string(), false, theme));
            }
            if let Some(snippet) = excerpt.as_deref().filter(|s| !s.is_empty()) {
                meta_row = meta_row.child(highlighted_inline_text(
                    snippet,
                    excerpt_highlights,
                    11.5,
                    FontWeight::NORMAL,
                    theme.fg_muted,
                    theme,
                ));
            }

            content = content
                .child(search_row_icon(brand, 24.0, theme.fg))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(3.0))
                        .child(highlighted_inline_text(
                            title,
                            title_highlights,
                            13.0,
                            FontWeight::MEDIUM,
                            theme.fg,
                            theme,
                        ))
                        .child(meta_row),
                )
                .child(
                    text(relative_time.clone())
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                );
        }
        GlobalSearchEntry::Agent {
            agent_id,
            label,
            label_highlights,
            hint,
            ..
        } => {
            let brand = icons::agent_brand_src(agent_id, label);
            content = content
                .child(search_row_icon(brand, 24.0, theme.fg))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.0))
                        .child(highlighted_inline_text(
                            label,
                            label_highlights,
                            13.0,
                            FontWeight::MEDIUM,
                            theme.fg,
                            theme,
                        ))
                        .child(
                            text(hint.clone())
                                .text_size(px(11.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                );
        }
        GlobalSearchEntry::Setting {
            title,
            title_highlights,
            section_label,
            ..
        } => {
            content = content
                .child(search_row_icon(icons::sliders(), 20.0, move || {
                    if selected_coord.get() == Some(coords) {
                        theme.primary
                    } else {
                        theme.fg_secondary
                    }
                }))
                .child(highlighted_inline_text(
                    title,
                    title_highlights,
                    13.0,
                    FontWeight::MEDIUM,
                    theme.fg,
                    theme,
                ))
                .child(neutral_badge(section_label.clone(), false, theme));
        }
        GlobalSearchEntry::Action {
            label,
            icon_kind,
            icon_data_uri,
            shortcut,
            ..
        } => {
            let leading_icon = if let Some(uri) = icon_data_uri.as_deref().filter(|s| !s.is_empty())
            {
                if let Some(mono_svg) = vibex_nsh_ui::icons::decode_monochrome_svg_data_uri(uri) {
                    search_row_icon(ImageSrc::svg_markup(&mono_svg), 20.0, move || {
                        if selected_coord.get() == Some(coords) {
                            theme.primary
                        } else {
                            theme.fg_secondary
                        }
                    })
                    .into_element()
                } else {
                    view()
                        .size(px(20.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(
                            image(ImageSrc::from(uri.to_string()))
                                .size(px(16.0))
                                .rounded(px(4.0)),
                        )
                        .into_element()
                }
            } else {
                search_row_icon(icons::action_icon(icon_kind), 20.0, move || {
                    if selected_coord.get() == Some(coords) {
                        theme.primary
                    } else {
                        theme.fg_secondary
                    }
                })
                .into_element()
            };
            content = content.child(leading_icon).child(
                text(label.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            );
            if let Some(sc) = shortcut.as_deref().filter(|s| !s.is_empty()) {
                content = content.child(keycap(sc.to_string(), theme));
            }
        }
    }

    let row = button()
        .disabled(!enabled)
        .on_press(move || {
            if enabled {
                bridge.send(GlobalSearchCommand::Activate {
                    section: coords.0,
                    row: coords.1,
                });
            }
        })
        .on_mouse_enter(move |_: &MouseEvent| {
            if enabled {
                selected_coord.set(Some(coords));
            }
        })
        .w_full()
        .rounded(px(10.0))
        .opacity(if enabled { 1.0 } else { 0.44 })
        .hover(move |s| s.bg(hover_bg))
        .child(content);

    view().w_full().element_ref(row_ref).child(row)
}

fn search_row_icon(icon: ImageSrc, icon_px: f32, color: impl IntoReactive<AdaptiveColor>) -> View {
    view()
        .size(px(24.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            svg(icon)
                .size(px(icon_px))
                .flex_shrink_0()
                .text_color(color),
        )
}

fn remote_host_pill(label: String, theme: TopbarTheme) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(5.0))
        .flex_shrink_0()
        .bg(with_alpha(
            theme.primary,
            if theme.dark { 0.16 } else { 0.11 },
        ))
        .child(
            text(label)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.primary),
        )
}

fn render_search_skeleton(theme: TopbarTheme) -> View {
    let mut list = view()
        .flex_col()
        .w_full()
        .px(px(14.0))
        .py(px(8.0))
        .gap(px(8.0));

    for idx in 0..6 {
        let title_w = match idx % 3 {
            0 => 220.0,
            1 => 176.0,
            _ => 256.0,
        };
        let meta_w = match idx % 2 {
            0 => 320.0,
            _ => 240.0,
        };
        list = list.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .w_full()
                .px(px(10.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .bg(theme.card_bg())
                .child(
                    view()
                        .size(px(24.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(theme.tile_bg()),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            view()
                                .w(px(title_w))
                                .h(px(12.0))
                                .rounded_full()
                                .bg(theme.tile_bg()),
                        )
                        .child(
                            view()
                                .w(px(meta_w))
                                .h(px(10.0))
                                .rounded_full()
                                .bg(theme.surface_subtle),
                        ),
                ),
        );
    }

    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_selection_wraps_forward_and_backward() {
        let coords = vec![(0, 0), (0, 1), (1, 0)];
        assert_eq!(step_selection(&[], None, 1), None);
        assert_eq!(step_selection(&coords, None, 1), Some((0, 0)));
        assert_eq!(step_selection(&coords, None, -1), Some((1, 0)));
        assert_eq!(step_selection(&coords, Some((0, 0)), 1), Some((0, 1)));
        assert_eq!(step_selection(&coords, Some((1, 0)), 1), Some((0, 0)));
        assert_eq!(step_selection(&coords, Some((0, 0)), -1), Some((1, 0)));
        assert_eq!(step_selection(&coords, Some((9, 9)), 1), Some((0, 0)));
    }

    #[test]
    fn keyboard_navigation_uses_over_focused_key_bindings() {
        let src = include_str!("search.rs");
        let prod_src = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(prod_src.contains("on_key_with(\n        \"up\","));
        assert!(prod_src.contains("on_key_with(\n        \"down\","));
        assert!(!prod_src.contains("on_key_with(\n        \"left\","));
        assert!(!prod_src.contains("on_key_with(\n        \"right\","));
        assert!(prod_src.contains("on_key_with(\n        \"escape\","));
        assert!(prod_src.contains("on_key_with(\n        \"tab\","));
        assert!(prod_src.contains("on_key_with(\n        \"shift+tab\","));
        assert!(prod_src.contains("over_focused: OverFocused::Always"));
        assert!(prod_src.contains("row_ref.reveal("));
        assert!(prod_src.contains(".vertical(ScrollAlignment::Nearest)"));
        assert!(!prod_src.contains("keycap(\"←→\""));
        assert!(!prod_src.contains(".on_key_press("));
    }

    #[test]
    fn global_search_bridge_recovers_from_poisoned_mutexes() {
        let initial = Arc::new(GlobalSearchSnapshot {
            revision: 1,
            query: "initial".to_string(),
            ..Default::default()
        });
        let (bridge, _cmd_rx) = GlobalSearchBridge::new(Arc::clone(&initial));

        let poison_latest = Arc::clone(&bridge);
        let _ = std::thread::spawn(move || {
            let _guard = poison_latest.latest.lock().unwrap();
            panic!("poison latest");
        })
        .join();
        assert!(bridge.latest.lock().is_err());

        let poison_subs = Arc::clone(&bridge);
        let _ = std::thread::spawn(move || {
            let _guard = poison_subs.subscribers.lock().unwrap();
            panic!("poison subscribers");
        })
        .join();
        assert!(bridge.subscribers.lock().is_err());

        let latest = bridge.latest_snapshot();
        assert!(Arc::ptr_eq(&latest, &initial));
        assert_eq!(latest, initial);

        let mut rx = bridge.subscribe_snapshots();
        let initial_recv = rx.try_recv().unwrap();
        assert!(Arc::ptr_eq(&initial_recv, &initial));
        assert_eq!(initial_recv, initial);

        let updated = Arc::new(GlobalSearchSnapshot {
            revision: 2,
            query: "updated".to_string(),
            ..Default::default()
        });
        bridge.push_snapshot(Arc::clone(&updated));
        let latest_updated = bridge.latest_snapshot();
        let recv_updated = rx.try_recv().unwrap();
        assert!(Arc::ptr_eq(&latest_updated, &updated));
        assert!(Arc::ptr_eq(&recv_updated, &updated));
        assert_eq!(latest_updated, updated);
        assert_eq!(recv_updated, updated);
    }

    #[test]
    fn global_search_bridge_shares_arc_snapshots_across_multiple_subscribers() {
        let initial = Arc::new(GlobalSearchSnapshot {
            revision: 1,
            query: "foo".to_string(),
            ..Default::default()
        });
        let (bridge, _cmd_rx) = GlobalSearchBridge::new(Arc::clone(&initial));
        let mut sub_a = bridge.subscribe_snapshots();
        let mut sub_b = bridge.subscribe_snapshots();

        assert!(Arc::ptr_eq(&sub_a.try_recv().unwrap(), &initial));
        assert!(Arc::ptr_eq(&sub_b.try_recv().unwrap(), &initial));

        let next = Arc::new(GlobalSearchSnapshot {
            revision: 2,
            query: "foobar".to_string(),
            ..Default::default()
        });
        bridge.push_snapshot(Arc::clone(&next));

        assert!(Arc::ptr_eq(&bridge.latest_snapshot(), &next));
        assert!(Arc::ptr_eq(&sub_a.try_recv().unwrap(), &next));
        assert!(Arc::ptr_eq(&sub_b.try_recv().unwrap(), &next));
    }
}
