//! Native Shell (`nsh`) Remote Instances / Runtime Manager topbar surface.
//!
//! 100% borderless tonal color-block design covering both the List stage
//! (local authority card, local home takeover strip, quick search filter for
//! large fleets, remote instance rows with transport badges, and in-flight
//! status strip) and the Detail stage (summary metrics, SSH upgrade policy &
//! macOS lifecycle segmented toggles, collapsible technical details with
//! one-click copy feedback, and inline borderless confirmation / rename cards).

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures_util::StreamExt as _;
use nsh_base::{button, input};
use nsh_core::{geometry::Points, prelude::*};
use vibex_nsh_ui::HoverHighlightState;

use crate::{
    controls::{
        SegmentOption, danger_btn, empty_state, ghost_btn, icon_badge, icon_btn, neutral_badge,
        primary_btn, secondary_btn, segmented_control, status_pill, tonal_banner, tonal_card,
        tonal_switch, tonal_tile, tonal_tooltip,
    },
    icons,
    theme::{
        TopbarAppearance, TopbarLocale, TopbarTheme, TopbarThemePalette, apply_ui_font, mix_hsla,
        with_alpha,
    },
};

/// Semantic accent tone for runtime states & compatibility indicators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeTone {
    #[default]
    Muted,
    Primary,
    Success,
    Warning,
    Danger,
}

impl RuntimeTone {
    pub fn color(self, theme: TopbarTheme) -> Hsla {
        match self {
            Self::Muted => theme.fg_muted,
            Self::Primary => theme.primary,
            Self::Success => theme.success,
            Self::Warning => theme.warning,
            Self::Danger => theme.danger,
        }
    }
}

/// Active view inside the Runtime Manager popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeManagerStageKind {
    #[default]
    List,
    Detail,
}

/// SSH runtime upgrade policy options mirrored from desktop settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeUpgradePolicyKind {
    Notify,
    WhenIdle,
    Pin,
}

impl RuntimeUpgradePolicyKind {
    pub fn index(self) -> usize {
        match self {
            Self::Notify => 0,
            Self::WhenIdle => 1,
            Self::Pin => 2,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::WhenIdle,
            2 => Self::Pin,
            _ => Self::Notify,
        }
    }
}

/// SSH macOS remote lifecycle mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeMacosLifecycleKind {
    Nohup,
    LaunchAgent,
}

impl RuntimeMacosLifecycleKind {
    pub fn index(self) -> usize {
        match self {
            Self::Nohup => 0,
            Self::LaunchAgent => 1,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::LaunchAgent,
            _ => Self::Nohup,
        }
    }
}

/// SSH remote home-in-use connection strategy mirrored from `SshConnectionProfile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeHomeConflictPolicyKind {
    #[default]
    Ask,
    Attach,
    TakeOver,
}

impl RuntimeHomeConflictPolicyKind {
    pub fn index(self) -> usize {
        match self {
            Self::Ask => 0,
            Self::Attach => 1,
            Self::TakeOver => 2,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Attach,
            2 => Self::TakeOver,
            _ => Self::Ask,
        }
    }
}

/// Host platform hint used to render crisp device/OS icons in the switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeOsKind {
    Linux,
    MacOs,
    Windows,
    Wsl,
    #[default]
    Unknown,
}

impl RuntimeOsKind {
    pub fn from_os_hint(hint: Option<&str>) -> Self {
        let Some(raw) = hint.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self::Unknown;
        };
        let lower = raw.to_ascii_lowercase();
        if lower.contains("wsl") {
            Self::Wsl
        } else if lower.contains("darwin") || lower.contains("mac") {
            Self::MacOs
        } else if lower.contains("win") {
            Self::Windows
        } else if lower.contains("linux") {
            Self::Linux
        } else {
            Self::Unknown
        }
    }
}

/// Active sidebar multi-instance filter mirrored into the switcher popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeScopeKind {
    #[default]
    Single,
    All,
    Online,
}

/// One row in the Runtime Manager / Instance Switcher list stage.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimeListItem {
    pub id: String,
    pub name: String,
    pub meta: String,
    pub is_local: bool,
    pub os_kind: RuntimeOsKind,
    pub session_count: Option<usize>,
    pub offline_since_label: Option<String>,
    pub shortcut_hint: Option<String>,
    pub transport_tag: Option<String>,
    pub state_label: String,
    pub state_tone: RuntimeTone,
    pub active: bool,
    pub switching: bool,
    pub can_reconnect: bool,
    pub detail_available: bool,
    pub issue_note: Option<String>,
}

/// One copyable row inside the collapsible Technical Details card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeTechDetailItem {
    pub key: String,
    pub label: String,
    pub value: String,
    pub copyable: bool,
}

/// Complete detail projection for one selected runtime.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimeDetailSnapshot {
    pub runtime_id: String,
    pub name: String,
    pub is_local: bool,
    pub is_active: bool,
    pub is_ssh: bool,
    pub is_wsl: bool,
    pub auto_connect: bool,
    pub can_reconnect: bool,
    pub can_disconnect: bool,
    pub is_connecting: bool,
    pub reconnect_progress: Option<String>,
    pub data_dir_summary: Option<String>,
    pub home_conflict_notice: Option<String>,
    pub state_label: String,
    pub state_tone: RuntimeTone,
    pub type_label: String,
    pub endpoint_label: Option<(String, String)>,
    pub session_summary: Option<String>,
    pub compatibility: Option<(String, RuntimeTone)>,
    pub missing_capabilities: Option<String>,
    pub last_connected: String,
    pub last_error: Option<String>,
    pub ssh_upgrade_running: bool,
    pub ssh_upgrade_error: Option<String>,
    pub ssh_uninstall_running: bool,
    pub ssh_uninstall_error: Option<String>,
    pub home_conflict_policy: Option<RuntimeHomeConflictPolicyKind>,
    pub ssh_upgrade_policy: Option<RuntimeUpgradePolicyKind>,
    pub macos_lifecycle: Option<RuntimeMacosLifecycleKind>,
    pub show_update_runtime: bool,
    pub show_update_vibex: bool,
    pub tech_details: Vec<RuntimeTechDetailItem>,
    pub can_edit_ssh: bool,
    pub can_uninstall_ssh: bool,
    pub can_remove: bool,
    pub remove_title: String,
    pub rename_pending: bool,
}

/// Complete immutable snapshot pushed from `VibexWorkbench` to `RuntimeManagerRoot`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RuntimeManagerSnapshot {
    pub revision: u64,
    pub locale: TopbarLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<TopbarThemePalette>,
    pub appearance: TopbarAppearance,
    pub stage: RuntimeManagerStageKind,
    pub scope: RuntimeScopeKind,
    pub online_count: usize,
    pub total_count: usize,
    pub all_shortcut_hint: Option<String>,
    pub online_shortcut_hint: Option<String>,
    pub switch_pending: bool,
    pub runtime_note: Option<String>,
    pub local_runtime: RuntimeListItem,
    pub local_attached_owner: Option<String>,
    pub remotes: Arc<[RuntimeListItem]>,
    pub detail: Option<RuntimeDetailSnapshot>,
}

/// Commands emitted from `RuntimeManagerRoot` back to `VibexWorkbench`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeManagerCommand {
    OpenDocs,
    SwitchRuntime(String),
    SetScopeSingle,
    SetScopeAll,
    SetScopeOnline,
    ReconnectRuntime(String),
    DisconnectRuntime(String),
    SetAutoConnect {
        runtime_id: String,
        enabled: bool,
    },
    OpenDetail(String),
    BackToList,
    TakeOverLocalHome,
    OpenAddSettings,
    OpenUpdateVibex,
    RenameRuntime {
        runtime_id: String,
        name: String,
    },
    EditSshProfile(String),
    SetHomeConflictPolicy {
        runtime_id: String,
        policy: RuntimeHomeConflictPolicyKind,
    },
    SetSshUpgradePolicy {
        runtime_id: String,
        policy: RuntimeUpgradePolicyKind,
    },
    SetMacosLifecycle {
        runtime_id: String,
        mode: RuntimeMacosLifecycleKind,
    },
    ConfirmUpgradeSsh(String),
    DismissSshUpgradeError,
    ConfirmUninstallSsh {
        runtime_id: String,
        remove_home: bool,
    },
    DismissSshUninstallError,
    ConfirmRemoveRuntime(String),
    CopyText {
        key: String,
        value: String,
    },
    Close,
}

/// Typed bidirectional bridge between GPUI and `RuntimeManagerRoot`.
pub struct RuntimeManagerBridge {
    latest: Mutex<RuntimeManagerSnapshot>,
    subscribers: Mutex<Vec<UnboundedSender<RuntimeManagerSnapshot>>>,
    command_tx: UnboundedSender<RuntimeManagerCommand>,
    reduced_motion: AtomicBool,
}

impl RuntimeManagerBridge {
    pub fn new(
        initial: RuntimeManagerSnapshot,
    ) -> (Arc<Self>, UnboundedReceiver<RuntimeManagerCommand>) {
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

    pub fn latest_snapshot(&self) -> RuntimeManagerSnapshot {
        self.latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn push_snapshot(&self, snapshot: RuntimeManagerSnapshot) {
        self.reduced_motion
            .store(snapshot.appearance.reduced_motion, Ordering::Relaxed);
        *self
            .latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot.clone();
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|tx| tx.unbounded_send(snapshot.clone()).is_ok());
    }

    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<RuntimeManagerSnapshot> {
        let (tx, rx) = mpsc::unbounded();
        let current = self.latest_snapshot();
        let _ = tx.unbounded_send(current);
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    pub fn send(&self, cmd: RuntimeManagerCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        self.reduced_motion.store(reduced, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetailInlineMode {
    None,
    Rename,
    Upgrade,
    Uninstall,
    Remove,
}

fn use_runtime_bridge() -> (Arc<RuntimeManagerBridge>, Signal<RuntimeManagerSnapshot>) {
    let bridge: Arc<RuntimeManagerBridge> = engine_context::<Arc<RuntimeManagerBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| RuntimeManagerBridge::new(RuntimeManagerSnapshot::default()).0);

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

/// Root NSH component mounted inside the topbar Remote Instances popover.
#[component]
pub fn RuntimeManagerRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_runtime_bridge();

    let list_filter = signal(String::new());
    let tech_expanded = signal(false);
    let inline_mode = signal(DetailInlineMode::None);
    let rename_draft = signal(String::new());
    let uninstall_remove_home = signal(false);
    let copied_key = signal(None::<String>);
    let last_detail_id = signal(None::<String>);

    // Reset detail-local UI state when switching stage or target runtime.
    effect(move || {
        let snap = snapshot.get();
        let cur_id = if snap.stage == RuntimeManagerStageKind::Detail {
            snap.detail.as_ref().map(|d| d.runtime_id.clone())
        } else {
            None
        };
        if last_detail_id.get_untracked() != cur_id {
            last_detail_id.set(cur_id);
            inline_mode.set(DetailInlineMode::None);
            tech_expanded.set(false);
            uninstall_remove_home.set(false);
            copied_key.set(None);
        }
    });

    // Escape steps back one level: inline mode -> Detail -> List -> Close.
    let b_esc = bridge.clone();
    on_key("Escape", move |_| {
        if inline_mode.get_untracked() != DetailInlineMode::None {
            inline_mode.set(DetailInlineMode::None);
            return;
        }
        let snap = snapshot.get_untracked();
        if snap.stage == RuntimeManagerStageKind::Detail {
            b_esc.send(RuntimeManagerCommand::BackToList);
        } else if !list_filter.get_untracked().is_empty() {
            list_filter.set(String::new());
        } else {
            b_esc.send(RuntimeManagerCommand::Close);
        }
    });

    let list_hover = HoverHighlightState::new();
    let b_render = bridge.clone();
    dynamic(move || {
        let snap = snapshot.get();
        let theme = TopbarTheme::from_optional(snap.theme_palette, snap.dark_mode);
        let stage_view = match (snap.stage, snap.detail.as_ref()) {
            (RuntimeManagerStageKind::Detail, Some(detail)) => {
                list_hover.reset();
                render_detail_stage(
                    &snap,
                    detail,
                    theme,
                    tech_expanded,
                    inline_mode,
                    rename_draft,
                    uninstall_remove_home,
                    copied_key,
                    b_render.clone(),
                )
            }
            _ => {
                list_hover.clear_layouts();
                render_list_stage(&snap, theme, list_filter, list_hover, b_render.clone())
            }
        };

        let root = view()
            .flex_col()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(theme.shell_bg())
            .child(stage_view);

        apply_ui_font(root, &snap.appearance).into_element()
    })
}

fn runtime_icon_src(os_kind: RuntimeOsKind, is_local: bool) -> nsh_core::element::ImageSrc {
    match os_kind {
        RuntimeOsKind::Wsl => icons::terminal(),
        RuntimeOsKind::Windows => icons::os_windows(),
        RuntimeOsKind::MacOs => icons::laptop(),
        RuntimeOsKind::Linux => {
            if is_local {
                icons::monitor()
            } else {
                icons::server()
            }
        }
        RuntimeOsKind::Unknown => {
            if is_local {
                icons::monitor()
            } else {
                icons::server()
            }
        }
    }
}

fn format_session_count(locale: TopbarLocale, count: usize) -> String {
    if count == 1 {
        locale.tr("1 session", "1 个会话", "1 個會話").to_string()
    } else {
        locale
            .tr("{} sessions", "{} 个会话", "{} 個會話")
            .replace("{}", &count.to_string())
    }
}

fn format_online_ratio(locale: TopbarLocale, online: usize, total: usize) -> String {
    locale
        .tr("{}/{} online", "{}/{} 在线", "{}/{} 線上")
        .replacen("{}", &online.to_string(), 1)
        .replacen("{}", &total.to_string(), 1)
}

fn render_list_stage(
    snap: &RuntimeManagerSnapshot,
    theme: TopbarTheme,
    list_filter: Signal<String>,
    hover_highlight: HoverHighlightState,
    bridge: Arc<RuntimeManagerBridge>,
) -> View {
    let locale = snap.locale;
    let total_instances = snap.total_count.max(snap.remotes.len() + 1);
    let online_instances = snap.online_count.max(1).min(total_instances);
    let hairline = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.07 });

    // Header: crisp title + inline live online telemetry + quiet docs icon
    let b_docs = bridge.clone();
    let docs_tip = locale.tr(
        "Self-hosted server documentation",
        "自托管服务端文档",
        "自託管伺服器文件",
    );
    let mut header_left = view().flex_row().items_center().gap(px(8.0)).child(
        text(locale.tr("Instances", "实例", "執行個體"))
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg),
    );
    if total_instances > 1 {
        header_left = header_left.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    view()
                        .size(px(6.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(theme.success),
                )
                .child(
                    text(format_online_ratio(
                        locale,
                        online_instances,
                        total_instances,
                    ))
                    .text_size(px(11.0))
                    .tabular_nums()
                    .text_color(theme.fg_muted),
                ),
        );
    }
    let header = view()
        .flex_row()
        .items_center()
        .justify_between()
        .w_full()
        .flex_shrink_0()
        .px(px(12.0))
        .pt(px(11.0))
        .pb(px(8.0))
        .child(header_left)
        .child(
            icon_btn(
                icons::help_circle(),
                24.0,
                14.0,
                theme.fg_muted,
                None,
                false,
                theme,
                move || b_docs.send(RuntimeManagerCommand::OpenDocs),
            )
            .tooltip(tonal_tooltip(docs_tip, theme)),
        );

    // Optional integrated 3-way sidebar view-scope segmented bar when remote
    // instances exist (keeps mode selection distinct from the host roster).
    let scope_strip = if !snap.remotes.is_empty() {
        let active_idx = match snap.scope {
            RuntimeScopeKind::Single => 0,
            RuntimeScopeKind::All => 1,
            RuntimeScopeKind::Online => 2,
        };
        let b_scope = bridge.clone();
        Some(
            view()
                .flex_col()
                .w_full()
                .flex_shrink_0()
                .child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .pb(px(8.0))
                        .child(segmented_control(
                            vec![
                                SegmentOption {
                                    label: locale.tr("Focused", "单实例", "單執行個體").to_string(),
                                    badge: None,
                                    icon: None,
                                },
                                SegmentOption {
                                    label: locale.tr("All", "全部", "全部").to_string(),
                                    badge: Some(total_instances.to_string()),
                                    icon: None,
                                },
                                SegmentOption {
                                    label: locale.tr("Online", "在线", "線上").to_string(),
                                    badge: Some(online_instances.to_string()),
                                    icon: None,
                                },
                            ],
                            active_idx,
                            false,
                            true,
                            snap.switch_pending,
                            28.0,
                            theme,
                            move |idx| match idx {
                                0 => b_scope.send(RuntimeManagerCommand::SetScopeSingle),
                                1 => b_scope.send(RuntimeManagerCommand::SetScopeAll),
                                _ => b_scope.send(RuntimeManagerCommand::SetScopeOnline),
                            },
                        )),
                )
                .child(view().w_full().h(px(1.0)).bg(hairline)),
        )
    } else {
        None
    };

    // Body
    let row_hover_fill = if theme.is_frosted_shell() {
        theme.hover_row_bg()
    } else {
        mix_hsla(
            theme.shell_bg(),
            theme.fg,
            if theme.dark { 0.055 } else { 0.04 },
        )
    };
    let mut body = view()
        .relative()
        .flex_col()
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .gap(px(4.0))
        .on_mouse_leave(move |_: &MouseEvent| hover_highlight.leave())
        .child(hover_highlight.indicator(8.0, 9.0, row_hover_fill));

    // In-flight progress strip (non-error progress only; errors live in hint_layer)
    if let Some(note) = snap
        .runtime_note
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        body = body.child(tonal_banner(
            icons::refresh(),
            theme.primary,
            note.to_string(),
            None,
            theme,
            None,
        ));
    }

    // Local runtime row + optional local-attached takeover banner
    let mut local_block = view()
        .flex_col()
        .w_full()
        .gap(px(4.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            hover_highlight.record_group_layout(0, bounds);
        })
        .child(render_runtime_row(
            &snap.local_runtime,
            0,
            Some(0),
            hover_highlight,
            locale,
            snap.switch_pending,
            theme,
            bridge.clone(),
        ));

    if let Some(owner) = snap.local_attached_owner.as_deref() {
        let b_takeover = bridge.clone();
        let hosted_label = format!("{} · {owner}", locale.tr("Hosted by", "托管方", "託管方"));
        local_block = local_block.child(
            view()
                .on_mouse_enter(move |_: &MouseEvent| hover_highlight.leave())
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .bg(theme.tinted_plate(theme.info))
                .child(
                    text(hosted_label)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                )
                .child(secondary_btn(
                    locale.tr("Take over locally", "本地接管", "本機接管"),
                    None,
                    snap.switch_pending,
                    true,
                    26.0,
                    theme,
                    move || b_takeover.send(RuntimeManagerCommand::TakeOverLocalHome),
                )),
        );
    }
    body = body.child(local_block);

    // Quick filter input when fleet has > 3 remote instances (kept outside any
    // list_filter-tracking dynamic block so keystrokes never rebuild or blur it).
    if snap.remotes.len() > 3 {
        let filter_bar = view()
            .on_mouse_enter(move |_: &MouseEvent| hover_highlight.leave())
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .w_full()
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .bg(theme.recessed_input_bg(false))
            .child(
                svg(icons::search())
                    .size(px(13.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
            )
            .child(
                view().flex_1().min_w(px(0.0)).child(
                    input()
                        .w_full()
                        .value(move || list_filter.get())
                        .placeholder(locale.tr(
                            "Filter remote instances…",
                            "筛选远程实例…",
                            "篩選遠端執行個體…",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .on_change(move |v: &str| list_filter.set(v.to_string())),
                ),
            )
            .child(dynamic(move || {
                if !list_filter.get().is_empty() {
                    icon_btn(
                        icons::x_mark(),
                        20.0,
                        11.0,
                        theme.fg_secondary,
                        None,
                        false,
                        theme,
                        move || list_filter.set(String::new()),
                    )
                    .into_element()
                } else {
                    view().w(px(0.0)).into_element()
                }
            }));
        body = body.child(filter_bar);
    }

    // Remote instances section (tracks list_filter locally so filtering only
    // updates the rows below the search bar).
    if !snap.remotes.is_empty() {
        let remotes = snap.remotes.clone();
        let switch_pending = snap.switch_pending;
        let b_remotes = bridge.clone();
        body = body.child(dynamic(move || {
            hover_highlight.clear_group_rows(1);
            let query = list_filter.get().trim().to_lowercase();
            let filtered_remotes: Vec<&RuntimeListItem> = remotes
                .iter()
                .filter(|r| {
                    if query.is_empty() {
                        true
                    } else {
                        r.name.to_lowercase().contains(&query)
                            || r.meta.to_lowercase().contains(&query)
                            || r.transport_tag
                                .as_deref()
                                .is_some_and(|t| t.to_lowercase().contains(&query))
                    }
                })
                .collect();

            let mut section = view().flex_col().w_full().gap(px(3.0)).on_layout(
                move |bounds: &Bounds<Points>| {
                    hover_highlight.record_group_layout(1, bounds);
                },
            );
            if filtered_remotes.is_empty() {
                section = section.child(empty_state(
                    icons::search(),
                    locale.tr(
                        "No matching remote instances",
                        "没有匹配的远程实例",
                        "沒有符合的遠端執行個體",
                    ),
                    None,
                    theme,
                ));
            } else {
                for (idx, item) in filtered_remotes.into_iter().enumerate() {
                    section = section.child(render_runtime_row(
                        item,
                        1 + idx as u32,
                        Some(1),
                        hover_highlight,
                        locale,
                        switch_pending,
                        theme,
                        b_remotes.clone(),
                    ));
                }
            }
            section.into_element()
        }));
    } else {
        body = body.child(
            tonal_card(theme)
                .p(px(14.0))
                .items_center()
                .gap(px(5.0))
                .child(icon_badge(
                    icons::server(),
                    32.0,
                    15.0,
                    theme.tile_bg(),
                    theme.fg_muted,
                ))
                .child(
                    text(locale.tr(
                        "No remote instances yet",
                        "暂无远程实例",
                        "尚無遠端執行個體",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Connect over SSH, WSL, or a pairing link to switch workbenches in one click.",
                        "通过 SSH、WSL 或配对链接添加远程实例，一键切换工作台。",
                        "透過 SSH、WSL 或配對連結新增遠端執行個體，一鍵切換工作台。",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .text_center(),
                ),
        );
    }

    // Full-bleed footer CTA flush to the popover edges below the hairline.
    let b_add = bridge.clone();
    let footer_bg = theme.footer_bg();
    let footer_hover = if theme.is_frosted_shell() {
        with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.075 })
    } else {
        mix_hsla(footer_bg, theme.fg, if theme.dark { 0.08 } else { 0.055 })
    };
    let footer = view()
        .flex_col()
        .w_full()
        .flex_shrink_0()
        .child(view().w_full().h(px(1.0)).bg(hairline))
        .child(
            button()
                .disabled(snap.switch_pending)
                .on_press(move || b_add.send(RuntimeManagerCommand::OpenAddSettings))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .w_full()
                .h(px(40.0))
                .flex_shrink_0()
                .bg(footer_bg)
                .opacity(if snap.switch_pending { 0.48 } else { 1.0 })
                .transition_all()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(footer_hover))
                .active(|s| s.opacity(0.84))
                .child(
                    svg(icons::plus())
                        .size(px(13.5))
                        .flex_shrink_0()
                        .text_color(theme.fg_secondary),
                )
                .child(
                    text(locale.tr("Add instance", "添加实例", "新增執行個體"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );

    let mut root = view().flex_col().size_full().min_h(px(0.0)).child(header);
    if let Some(strip) = scope_strip {
        root = root.child(strip);
    }
    root.child(
        scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .smooth_wheel(true)
            .child(body),
    )
    .child(footer)
}

#[allow(clippy::too_many_arguments)]
fn render_runtime_row(
    item: &RuntimeListItem,
    row_key: u32,
    group_key: Option<u32>,
    hover_highlight: HoverHighlightState,
    locale: TopbarLocale,
    switch_pending: bool,
    theme: TopbarTheme,
    bridge: Arc<RuntimeManagerBridge>,
) -> View {
    let tone_color = item.state_tone.color(theme);
    let is_away = !item.is_local
        && matches!(item.state_tone, RuntimeTone::Muted | RuntimeTone::Danger)
        && !item.switching;

    // Neutral tonal elevation for active rows while the shared sliding hover
    // highlight provides the hover wash behind inactive rows.
    let row_bg = if item.active {
        if theme.is_frosted_shell() {
            with_alpha(theme.fg, if theme.dark { 0.10 } else { 0.07 })
        } else {
            mix_hsla(
                theme.shell_bg(),
                theme.fg,
                if theme.dark { 0.09 } else { 0.06 },
            )
        }
    } else {
        rgba(0x00000000).into()
    };

    let icon_color = if item.active {
        theme.fg
    } else if item.state_tone == RuntimeTone::Muted || is_away {
        theme.fg_muted
    } else {
        theme.fg_secondary
    };

    // Clean inline status dot + crisp monochrome device glyph (no heavy square box)
    let leading = view()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .flex_shrink_0()
        .opacity(if is_away && !item.active { 0.65 } else { 1.0 })
        .child(
            view()
                .size(px(6.5))
                .rounded_full()
                .flex_shrink_0()
                .bg(tone_color),
        )
        .child(
            svg(runtime_icon_src(item.os_kind, item.is_local))
                .size(px(15.0))
                .flex_shrink_0()
                .text_color(icon_color),
        );

    let transport_chip_label = if item.is_local {
        Some(locale.tr("Local", "本机", "本機").to_string())
    } else {
        item.transport_tag.clone()
    };

    let mut title_line = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(
            text(item.name.clone())
                .flex_shrink_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if is_away && !item.active {
                    theme.fg_secondary
                } else {
                    theme.fg
                })
                .truncate(),
        );
    if let Some(tag) = transport_chip_label {
        title_line = title_line.child(neutral_badge(tag, item.active, theme));
    }

    // Concise second-line telemetry without repeating the transport label.
    let mut sub_line = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden();

    if item.is_local {
        let detail_text = if let Some(count) = item.session_count {
            format_session_count(locale, count)
        } else if !item.meta.is_empty() {
            item.meta.clone()
        } else {
            item.state_label.clone()
        };
        sub_line = sub_line.child(
            text(detail_text)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .truncate(),
        );
    } else if let Some(offline_since) = item
        .offline_since_label
        .as_deref()
        .filter(|s| !s.is_empty())
        && is_away
    {
        sub_line = sub_line.child(
            text(offline_since.to_string())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    } else if let Some(count) = item.session_count
        && item.state_tone == RuntimeTone::Success
    {
        sub_line = sub_line.child(
            text(format_session_count(locale, count))
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .truncate(),
        );
    } else if !item.meta.is_empty() {
        sub_line = sub_line
            .child(
                text(item.state_label.clone())
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tone_color),
            )
            .child(
                text(format!("· {}", item.meta))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
    } else {
        sub_line = sub_line.child(
            text(item.state_label.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tone_color)
                .truncate(),
        );
    }

    let mut content = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(2.0))
        .child(title_line)
        .child(sub_line);

    if let Some(issue) = item.issue_note.as_deref().filter(|s| !s.is_empty()) {
        content = content.child(
            text(issue.to_string())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(10.5))
                .text_color(theme.warning)
                .truncate(),
        );
    }

    let id_switch = item.id.clone();
    let b_switch = bridge.clone();
    let mut main_btn = button()
        .disabled(switch_pending)
        .on_press(move || b_switch.send(RuntimeManagerCommand::SwitchRuntime(id_switch.clone())))
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .pl(px(9.0))
        .pr(px(4.0))
        .py(px(7.0))
        .opacity(if switch_pending && !item.switching {
            0.55
        } else {
            1.0
        })
        .child(leading)
        .child(content);

    if let Some(shortcut) = item
        .shortcut_hint
        .as_deref()
        .filter(|s| !s.is_empty() && !item.switching)
    {
        main_btn = main_btn.child(
            text(shortcut.to_string())
                .flex_shrink_0()
                .text_size(px(10.5))
                .tabular_nums()
                .text_color(theme.fg_muted),
        );
    }

    if item.active {
        main_btn = main_btn.child(
            svg(icons::check())
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(theme.fg),
        );
    }

    let mut trailing = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .pr(px(5.0))
        .flex_shrink_0();

    if item.can_reconnect && !item.switching {
        let id_re = item.id.clone();
        let b_re = bridge.clone();
        let reconnect_tip = locale.tr("Reconnect", "重新连接", "重新連線");
        trailing = trailing.child(
            icon_btn(
                icons::refresh(),
                24.0,
                12.5,
                theme.fg_muted,
                None,
                false,
                theme,
                move || b_re.send(RuntimeManagerCommand::ReconnectRuntime(id_re.clone())),
            )
            .tooltip(tonal_tooltip(reconnect_tip, theme)),
        );
    }

    if item.detail_available {
        let id_detail = item.id.clone();
        let b_detail = bridge;
        let detail_tip = locale.tr("Instance details", "实例详情", "執行個體詳情");
        trailing = trailing.child(
            icon_btn(
                icons::chevron_right(),
                24.0,
                13.5,
                theme.fg_muted,
                None,
                false,
                theme,
                move || b_detail.send(RuntimeManagerCommand::OpenDetail(id_detail.clone())),
            )
            .tooltip(tonal_tooltip(detail_tip, theme)),
        );
    }

    let is_active = item.active;
    view()
        .on_layout(move |bounds: &Bounds<Points>| {
            hover_highlight.record_row_layout(row_key, group_key, bounds);
        })
        .on_mouse_enter(move |_: &MouseEvent| hover_highlight.enter(row_key, is_active))
        .flex_row()
        .items_center()
        .w_full()
        .rounded(px(9.0))
        .bg(row_bg)
        .child(main_btn)
        .child(trailing)
}

#[allow(clippy::too_many_arguments)]
fn render_detail_stage(
    snap: &RuntimeManagerSnapshot,
    detail: &RuntimeDetailSnapshot,
    theme: TopbarTheme,
    tech_expanded: Signal<bool>,
    inline_mode: Signal<DetailInlineMode>,
    rename_draft: Signal<String>,
    uninstall_remove_home: Signal<bool>,
    copied_key: Signal<Option<String>>,
    bridge: Arc<RuntimeManagerBridge>,
) -> View {
    let locale = snap.locale;
    let state_color = detail.state_tone.color(theme);

    // Header
    let b_back = bridge.clone();
    let header = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .w_full()
        .flex_shrink_0()
        .px(px(12.0))
        .pt(px(12.0))
        .pb(px(8.0))
        .child(icon_btn(
            icons::chevron_left(),
            28.0,
            15.0,
            theme.fg_secondary,
            Some(theme.card_bg()),
            false,
            theme,
            move || b_back.send(RuntimeManagerCommand::BackToList),
        ))
        .child(
            text(detail.name.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(status_pill(
            detail.state_label.clone(),
            state_color,
            true,
            theme,
        ));

    // Scrollable body
    let mut body = view()
        .flex_col()
        .w_full()
        .px(px(12.0))
        .pb(px(12.0))
        .gap(px(10.0));

    // In-flight reconnect / provisioning step banner
    if let Some(progress) = detail
        .reconnect_progress
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        body = body.child(tonal_banner(
            icons::refresh(),
            theme.primary,
            progress.to_string(),
            None,
            theme,
            None,
        ));
    }

    // Summary tonal card
    let mut summary = tonal_card(theme).p(px(12.0)).gap(px(8.0));
    summary = summary.child(detail_kv_row(
        locale.tr("Type", "类型", "類型"),
        detail.type_label.clone(),
        theme.fg,
        theme,
    ));
    if let Some((k, v)) = detail.endpoint_label.as_ref() {
        summary = summary.child(detail_kv_row(k, v.clone(), theme.fg, theme));
    }
    if let Some(data_dir) = detail
        .data_dir_summary
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        summary = summary.child(detail_kv_row(
            locale.tr("Data dir", "数据目录", "資料目錄"),
            data_dir.to_string(),
            theme.fg_secondary,
            theme,
        ));
    }
    if let Some(sessions) = detail
        .session_summary
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        summary = summary.child(detail_kv_row(
            locale.tr("Sessions", "会话", "會話"),
            sessions.to_string(),
            theme.fg,
            theme,
        ));
    }
    if let Some((compat_text, compat_tone)) = detail.compatibility.as_ref() {
        summary = summary.child(detail_kv_row(
            locale.tr("Compatibility", "兼容性", "相容性"),
            compat_text.clone(),
            compat_tone.color(theme),
            theme,
        ));
    }
    if let Some(missing) = detail.missing_capabilities.as_deref() {
        summary = summary.child(detail_kv_row(
            locale.tr("Missing", "缺失能力", "缺少能力"),
            missing.to_string(),
            theme.warning,
            theme,
        ));
    }
    summary = summary.child(detail_kv_row(
        locale.tr("Last connected", "最近连接", "上次連線"),
        detail.last_connected.clone(),
        theme.fg_secondary,
        theme,
    ));
    if detail.ssh_upgrade_running {
        summary = summary.child(detail_kv_row(
            locale.tr("Upgrade", "升级", "升級"),
            locale
                .tr("Updating runtime…", "正在更新运行时…", "正在更新執行階段…")
                .to_string(),
            theme.primary,
            theme,
        ));
    }
    if detail.ssh_uninstall_running {
        summary = summary.child(detail_kv_row(
            locale.tr("Uninstall", "卸载", "解除安裝"),
            locale
                .tr(
                    "Uninstalling runtime…",
                    "正在卸载运行时…",
                    "正在解除安裝執行階段…",
                )
                .to_string(),
            theme.warning,
            theme,
        ));
    }
    body = body.child(summary);

    // Remote home-in-use guidance banner (warning) or last connection error banner (danger)
    if let Some(conflict_notice) = detail
        .home_conflict_notice
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        body = body.child(tonal_banner(
            icons::alert_triangle(),
            theme.warning,
            conflict_notice.to_string(),
            None,
            theme,
            None,
        ));
    } else if let Some(err) = detail
        .last_error
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        body = body.child(tonal_banner(
            icons::alert_triangle(),
            theme.danger,
            err.to_string(),
            None,
            theme,
            None,
        ));
    }

    // Dismissible SSH upgrade / uninstall error banners
    if let Some(err) = detail
        .ssh_upgrade_error
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let b_dismiss = bridge.clone();
        body = body.child(tonal_banner(
            icons::alert_triangle(),
            theme.danger,
            err.to_string(),
            Some(locale.tr("Dismiss", "关闭", "關閉")),
            theme,
            Some(Arc::new(move || {
                b_dismiss.send(RuntimeManagerCommand::DismissSshUpgradeError);
            })),
        ));
    }
    if let Some(err) = detail
        .ssh_uninstall_error
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let b_dismiss = bridge.clone();
        body = body.child(tonal_banner(
            icons::alert_triangle(),
            theme.danger,
            err.to_string(),
            Some(locale.tr("Dismiss", "关闭", "關閉")),
            theme,
            Some(Arc::new(move || {
                b_dismiss.send(RuntimeManagerCommand::DismissSshUninstallError);
            })),
        ));
    }

    // Connection & SSH policy card
    if !detail.is_local
        || detail.home_conflict_policy.is_some()
        || detail.ssh_upgrade_policy.is_some()
        || detail.macos_lifecycle.is_some()
    {
        let mut policy_card = tonal_card(theme).p(px(12.0)).gap(px(12.0));
        if !detail.is_local {
            let rid = detail.runtime_id.clone();
            let b_auto = bridge.clone();
            let mut conn_block = view()
                .flex_col()
                .gap(px(8.0))
                .w_full()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .w_full()
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(locale.tr(
                                        "Auto-connect on startup",
                                        "启动时自动连接",
                                        "啟動時自動連線",
                                    ))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                                )
                                .child(
                                    text(locale.tr(
                                        "Keep connected in background so switching instances is instant.",
                                        "后台保持轻连接，切换实例时无需重新建立隧道。",
                                        "背景保持輕連線，切換執行個體時無需重新建立通道。",
                                    ))
                                    .text_size(px(10.5))
                                    .text_color(theme.fg_muted),
                                ),
                        )
                        .child(tonal_switch(
                            detail.auto_connect,
                            false,
                            theme,
                            move |enabled| {
                                b_auto.send(RuntimeManagerCommand::SetAutoConnect {
                                    runtime_id: rid.clone(),
                                    enabled,
                                });
                            },
                        )),
                );
            if detail.can_reconnect || detail.can_disconnect {
                let mut row = view().flex_row().items_center().gap(px(8.0)).w_full();
                if detail.can_reconnect {
                    let rid_re = detail.runtime_id.clone();
                    let b_re = bridge.clone();
                    let choose_mode = detail.home_conflict_notice.is_some()
                        && detail.home_conflict_policy == Some(RuntimeHomeConflictPolicyKind::Ask);
                    let label = if choose_mode {
                        locale.tr("Choose connection mode", "选择连接方式", "選擇連線方式")
                    } else {
                        locale.tr("Reconnect", "重新连接", "重新連線")
                    };
                    row = row.child(secondary_btn(
                        label,
                        Some(icons::refresh()),
                        false,
                        true,
                        28.0,
                        theme,
                        move || {
                            b_re.send(RuntimeManagerCommand::ReconnectRuntime(rid_re.clone()));
                        },
                    ));
                }
                if detail.can_disconnect {
                    let rid_disc = detail.runtime_id.clone();
                    let b_disc = bridge.clone();
                    let (label, icon) = if detail.is_connecting {
                        (
                            locale.tr("Cancel connection", "取消连接", "取消連線"),
                            icons::x_mark(),
                        )
                    } else {
                        (
                            locale.tr("Disconnect", "断开连接", "中斷連線"),
                            icons::power(),
                        )
                    };
                    row = row.child(secondary_btn(
                        label,
                        Some(icon),
                        false,
                        true,
                        28.0,
                        theme,
                        move || {
                            b_disc.send(RuntimeManagerCommand::DisconnectRuntime(rid_disc.clone()));
                        },
                    ));
                }
                conn_block = conn_block.child(row);
            }
            policy_card = policy_card.child(conn_block);
        }
        if let Some(conflict_policy) = detail.home_conflict_policy {
            let rid = detail.runtime_id.clone();
            let b_conflict = bridge.clone();
            let conflict_hint = match conflict_policy {
                RuntimeHomeConflictPolicyKind::Ask => locale.tr(
                    "Ask whether to attach or take over whenever another Vibex instance holds the remote directory.",
                    "当远端目录被其他 Vibex 实例占用时，每次连接都会弹窗询问。",
                    "當遠端目錄被其他 Vibex 執行個體佔用時，每次連線都會彈窗詢問。",
                ),
                RuntimeHomeConflictPolicyKind::Attach => locale.tr(
                    "Automatically attach to the running remote host without interrupting active sessions or terminals.",
                    "下次连接自动直接附着到远端运行中的宿主，不打断现有会话与终端。",
                    "下次連線自動直接附著到遠端執行中的宿主，不中斷現有工作階段與終端。",
                ),
                RuntimeHomeConflictPolicyKind::TakeOver => locale.tr(
                    "Automatically ask the remote host to yield and take over as a standalone background server.",
                    "下次连接自动让远端实例优雅让出锁并接管为独立后台服务。",
                    "下次連線自動讓遠端執行個體優雅讓出鎖並接管為獨立背景服務。",
                ),
            };
            policy_card = policy_card.child(
                view()
                    .flex_col()
                    .gap(px(6.0))
                    .w_full()
                    .child(
                        text(locale.tr(
                            "When remote directory is in use",
                            "远端目录被占用时",
                            "遠端目錄被佔用時",
                        ))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                    )
                    .child(segmented_control(
                        vec![
                            SegmentOption {
                                label: locale.tr("Ask", "每次询问", "每次詢問").to_string(),
                                badge: None,
                                icon: None,
                            },
                            SegmentOption {
                                label: locale.tr("Attach", "直接附着", "直接附著").to_string(),
                                badge: None,
                                icon: None,
                            },
                            SegmentOption {
                                label: locale.tr("Take over", "接管后台", "接管背景").to_string(),
                                badge: None,
                                icon: None,
                            },
                        ],
                        conflict_policy.index(),
                        true,
                        true,
                        false,
                        28.0,
                        theme,
                        move |idx| {
                            b_conflict.send(RuntimeManagerCommand::SetHomeConflictPolicy {
                                runtime_id: rid.clone(),
                                policy: RuntimeHomeConflictPolicyKind::from_index(idx),
                            });
                        },
                    ))
                    .child(
                        text(conflict_hint)
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                    ),
            );
        }
        if let Some(policy) = detail.ssh_upgrade_policy {
            let rid = detail.runtime_id.clone();
            let b_pol = bridge.clone();
            policy_card = policy_card.child(
                view()
                    .flex_col()
                    .gap(px(6.0))
                    .w_full()
                    .child(
                        text(locale.tr("Upgrade policy", "升级策略", "升級原則"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(segmented_control(
                        vec![
                            SegmentOption {
                                label: locale.tr("Notify", "提醒", "通知").to_string(),
                                badge: None,
                                icon: None,
                            },
                            SegmentOption {
                                label: locale.tr("When idle", "空闲时", "閒置時").to_string(),
                                badge: None,
                                icon: None,
                            },
                            SegmentOption {
                                label: locale.tr("Pin", "固定版本", "固定版本").to_string(),
                                badge: None,
                                icon: None,
                            },
                        ],
                        policy.index(),
                        true,
                        true,
                        false,
                        30.0,
                        theme,
                        move |idx| {
                            b_pol.send(RuntimeManagerCommand::SetSshUpgradePolicy {
                                runtime_id: rid.clone(),
                                policy: RuntimeUpgradePolicyKind::from_index(idx),
                            });
                        },
                    )),
            );
        }

        if let Some(mode) = detail.macos_lifecycle {
            let rid = detail.runtime_id.clone();
            let b_mac = bridge.clone();
            policy_card = policy_card.child(
                view()
                    .flex_col()
                    .gap(px(6.0))
                    .w_full()
                    .child(
                        text(locale.tr("macOS lifecycle", "macOS 托管方式", "macOS 託管方式"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(segmented_control(
                        vec![
                            SegmentOption {
                                label: "nohup".to_string(),
                                badge: None,
                                icon: None,
                            },
                            SegmentOption {
                                label: locale.tr("At login", "登录时启动", "登入時啟動").to_string(),
                                badge: None,
                                icon: None,
                            },
                        ],
                        mode.index(),
                        true,
                        true,
                        false,
                        30.0,
                        theme,
                        move |idx| {
                            b_mac.send(RuntimeManagerCommand::SetMacosLifecycle {
                                runtime_id: rid.clone(),
                                mode: RuntimeMacosLifecycleKind::from_index(idx),
                            });
                        },
                    ))
                    .child(
                        text(locale.tr(
                            "macOS may still pause background servers during sleep. Keep the host awake with `caffeinate -i` for unattended runs.",
                            "macOS 休眠时仍可能暂停后台服务；如需无人值守运行，请在远程主机上使用 `caffeinate -i` 保持唤醒。",
                            "macOS 睡眠時仍可能暫停背景服務；如需無人值守執行，請在遠端主機上使用 `caffeinate -i` 保持喚醒。",
                        ))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                    ),
            );
        }

        body = body.child(policy_card);
    }

    // Collapsible Technical details
    if !detail.tech_details.is_empty() {
        let expanded = tech_expanded.get();
        let active_copied = copied_key.get();
        let mut tech_card = tonal_card(theme).p(px(6.0)).gap(px(4.0));
        tech_card = tech_card.child(
            button()
                .on_press(move || tech_expanded.set(!expanded))
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    text(locale.tr("Technical details", "技术详情", "技術詳情"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    svg(if expanded {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(14.0))
                    .text_color(theme.fg_muted),
                ),
        );

        if expanded {
            let code_font = snap.appearance.code_font_shared();
            for row_item in &detail.tech_details {
                let is_copied = active_copied.as_deref() == Some(row_item.key.as_str());
                let key_c = row_item.key.clone();
                let val_c = row_item.value.clone();
                let b_copy = bridge.clone();
                let mut val_txt = text(row_item.value.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .text_color(theme.fg_secondary)
                    .truncate();
                if let Some(cf) = code_font.clone() {
                    val_txt = val_txt.font_family(cf);
                }

                let mut line = view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(7.0))
                    .bg(theme.tile_bg())
                    .child(
                        text(row_item.label.clone())
                            .w(px(76.0))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    )
                    .child(val_txt);

                if row_item.copyable {
                    let tip = if is_copied {
                        locale.tr("Copied", "已复制", "已複製")
                    } else {
                        locale.tr("Copy", "复制", "複製")
                    };
                    line = line.child(
                        icon_btn(
                            if is_copied {
                                icons::check()
                            } else {
                                icons::copy()
                            },
                            22.0,
                            12.0,
                            if is_copied {
                                theme.success
                            } else {
                                theme.fg_muted
                            },
                            None,
                            false,
                            theme,
                            move || {
                                copied_key.set(Some(key_c.clone()));
                                b_copy.send(RuntimeManagerCommand::CopyText {
                                    key: key_c.clone(),
                                    value: val_c.clone(),
                                });
                            },
                        )
                        .tooltip(tonal_tooltip(tip, theme)),
                    );
                }

                tech_card = tech_card.child(line);
            }
        }

        body = body.child(tech_card);
    }

    // Footer: either normal action bar or inline confirmation / rename card
    let footer = render_detail_footer(
        snap,
        detail,
        theme,
        inline_mode,
        rename_draft,
        uninstall_remove_home,
        bridge,
    );

    let hairline = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.07 });
    view()
        .flex_col()
        .size_full()
        .min_h(px(0.0))
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .smooth_wheel(true)
                .child(body),
        )
        .child(view().w_full().h(px(1.0)).flex_shrink_0().bg(hairline))
        .child(footer)
}

fn detail_kv_row(label: &str, value: String, value_color: Hsla, theme: TopbarTheme) -> View {
    view()
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .w_full()
        .child(
            text(label.to_string())
                .w(px(86.0))
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        )
        .child(
            text(value)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(value_color),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_detail_footer(
    snap: &RuntimeManagerSnapshot,
    detail: &RuntimeDetailSnapshot,
    theme: TopbarTheme,
    inline_mode: Signal<DetailInlineMode>,
    rename_draft: Signal<String>,
    uninstall_remove_home: Signal<bool>,
    bridge: Arc<RuntimeManagerBridge>,
) -> View {
    let locale = snap.locale;
    let mode = inline_mode.get();
    let wrap = view()
        .flex_col()
        .w_full()
        .flex_shrink_0()
        .px(px(12.0))
        .py(px(10.0))
        .gap(px(8.0))
        .bg(theme.footer_bg());

    match mode {
        DetailInlineMode::Rename => {
            let rename_pending = detail.rename_pending;
            let rid_submit = detail.runtime_id.clone();
            let rid_save = detail.runtime_id.clone();
            let b_submit = bridge.clone();
            let b_save = bridge;

            let card = tonal_tile(theme)
                .p(px(10.0))
                .gap(px(8.0))
                .child(
                    text(locale.tr("Rename runtime", "重命名实例", "重新命名執行個體"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .items_center()
                        .flex_row()
                        .bg(theme.recessed_input_bg(true))
                        .child(
                            input()
                                .w_full()
                                .auto_focus(true)
                                .value(move || rename_draft.get())
                                .placeholder(locale.tr("Display name", "显示名称", "顯示名稱"))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.primary)
                                .text_size(px(12.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| rename_draft.set(v.to_string()))
                                .on_submit(move |v: &str| {
                                    let trimmed = v.trim().to_string();
                                    if !trimmed.is_empty() {
                                        b_submit.send(RuntimeManagerCommand::RenameRuntime {
                                            runtime_id: rid_submit.clone(),
                                            name: trimmed,
                                        });
                                        inline_mode.set(DetailInlineMode::None);
                                    }
                                }),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            28.0,
                            theme,
                            move || inline_mode.set(DetailInlineMode::None),
                        ))
                        .child(dynamic(move || {
                            let can_save = !rename_draft.get().trim().is_empty() && !rename_pending;
                            let b_btn = b_save.clone();
                            let rid_btn = rid_save.clone();
                            primary_btn(
                                locale.tr("Save", "保存", "儲存"),
                                None,
                                !can_save,
                                28.0,
                                theme,
                                move || {
                                    let trimmed = rename_draft.get_untracked().trim().to_string();
                                    if !trimmed.is_empty() {
                                        b_btn.send(RuntimeManagerCommand::RenameRuntime {
                                            runtime_id: rid_btn.clone(),
                                            name: trimmed,
                                        });
                                        inline_mode.set(DetailInlineMode::None);
                                    }
                                },
                            )
                            .into_element()
                        })),
                );
            wrap.child(card)
        }
        DetailInlineMode::Upgrade => {
            let rid = detail.runtime_id.clone();
            let b_ok = bridge;
            let card = tonal_tile(theme)
                .p(px(10.0))
                .gap(px(8.0))
                .child(
                    text(locale.tr(
                        "Update remote runtime?",
                        "更新远程运行时？",
                        "更新遠端執行階段？",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "The remote server will briefly restart while updating to match this desktop version.",
                        "远程服务将在更新到与当前桌面端匹配的版本时短暂重启。",
                        "遠端服務將在更新至與目前桌面端相符的版本時短暫重啟。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            28.0,
                            theme,
                            move || inline_mode.set(DetailInlineMode::None),
                        ))
                        .child(primary_btn(
                            locale.tr("Update runtime", "更新运行时", "更新執行階段"),
                            Some(icons::download()),
                            detail.ssh_upgrade_running,
                            28.0,
                            theme,
                            move || {
                                b_ok.send(RuntimeManagerCommand::ConfirmUpgradeSsh(rid.clone()));
                                inline_mode.set(DetailInlineMode::None);
                            },
                        )),
                );
            wrap.child(card)
        }
        DetailInlineMode::Uninstall => {
            let rid = detail.runtime_id.clone();
            let remove_home = uninstall_remove_home.get();
            let b_ok = bridge;
            let card = view()
                .flex_col()
                .w_full()
                .p(px(10.0))
                .gap(px(8.0))
                .rounded(px(10.0))
                .bg(theme.tinted_plate(theme.danger))
                .child(
                    text(locale.tr(
                        "Uninstall remote runtime?",
                        "卸载远程运行时？",
                        "解除安裝遠端執行階段？",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.danger),
                )
                .child(
                    text(locale.tr(
                        "Stops and removes vibex-server on the SSH host and disconnects this desktop.",
                        "将停止并移除 SSH 主机上的 vibex-server，并断开当前连接。",
                        "將停止並移除 SSH 主機上的 vibex-server，並中斷目前連線。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .py(px(2.0))
                        .child(
                            text(locale.tr(
                                "Also delete runtime data",
                                "同时删除运行时数据目录",
                                "同時刪除執行階段資料目錄",
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg),
                        )
                        .child(tonal_switch(remove_home, false, theme, move |next| {
                            uninstall_remove_home.set(next);
                        })),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            true,
                            28.0,
                            theme,
                            move || inline_mode.set(DetailInlineMode::None),
                        ))
                        .child(danger_btn(
                            locale.tr("Uninstall", "卸载", "解除安裝"),
                            Some(icons::trash()),
                            true,
                            detail.ssh_uninstall_running,
                            28.0,
                            theme,
                            move || {
                                b_ok.send(RuntimeManagerCommand::ConfirmUninstallSsh {
                                    runtime_id: rid.clone(),
                                    remove_home: uninstall_remove_home.get_untracked(),
                                });
                                inline_mode.set(DetailInlineMode::None);
                            },
                        )),
                );
            wrap.child(card)
        }
        DetailInlineMode::Remove => {
            let rid = detail.runtime_id.clone();
            let b_ok = bridge;
            let card = view()
                .flex_col()
                .w_full()
                .p(px(10.0))
                .gap(px(8.0))
                .rounded(px(10.0))
                .bg(theme.tinted_plate(theme.danger))
                .child(
                    text(detail.remove_title.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.danger),
                )
                .child(
                    text(locale.tr(
                        "Removes the saved connection and credential from this desktop. The remote server itself is untouched.",
                        "将从此桌面端移除该连接配置和凭据，不会影响远程服务器本身。",
                        "將從此桌面端移除該連線設定與憑證，不會影響遠端伺服器本身。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            true,
                            28.0,
                            theme,
                            move || inline_mode.set(DetailInlineMode::None),
                        ))
                        .child(danger_btn(
                            locale.tr("Remove", "移除", "移除"),
                            Some(icons::trash()),
                            true,
                            false,
                            28.0,
                            theme,
                            move || {
                                b_ok.send(RuntimeManagerCommand::ConfirmRemoveRuntime(rid.clone()));
                                inline_mode.set(DetailInlineMode::None);
                            },
                        )),
                );
            wrap.child(card)
        }
        DetailInlineMode::None => {
            // Primary CTA row (omitted when viewing the already-active local
            // workbench with no pending update, avoiding a dead disabled button).
            let show_primary_switch = !(detail.is_active && detail.is_local);
            let show_primary_row =
                show_primary_switch || detail.show_update_runtime || detail.show_update_vibex;
            let mut primary_row = view().flex_row().items_center().gap(px(6.0)).w_full();
            if show_primary_switch {
                if detail.is_active {
                    let b_local = bridge.clone();
                    primary_row = primary_row.child(view().flex_1().child(secondary_btn(
                        locale.tr("Switch to Local", "切换到本地", "切換至本機"),
                        Some(icons::power()),
                        snap.switch_pending,
                        false,
                        32.0,
                        theme,
                        move || {
                            b_local.send(RuntimeManagerCommand::SwitchRuntime("local".to_string()))
                        },
                    )));
                } else {
                    let rid = detail.runtime_id.clone();
                    let b_conn = bridge.clone();
                    primary_row = primary_row.child(view().flex_1().child(primary_btn(
                        locale.tr("Switch to this runtime", "切换到此实例", "切換至此執行個體"),
                        None,
                        snap.switch_pending,
                        32.0,
                        theme,
                        move || b_conn.send(RuntimeManagerCommand::SwitchRuntime(rid.clone())),
                    )));
                }
            }

            if detail.show_update_runtime {
                primary_row = primary_row.child(primary_btn(
                    locale.tr("Update runtime", "更新运行时", "更新執行階段"),
                    Some(icons::download()),
                    detail.ssh_upgrade_running,
                    32.0,
                    theme,
                    move || inline_mode.set(DetailInlineMode::Upgrade),
                ));
            } else if detail.show_update_vibex {
                let b_upd = bridge.clone();
                primary_row = primary_row.child(primary_btn(
                    locale.tr("Update Vibex", "更新 Vibex", "更新 Vibex"),
                    Some(icons::download()),
                    false,
                    32.0,
                    theme,
                    move || b_upd.send(RuntimeManagerCommand::OpenUpdateVibex),
                ));
            }

            // Secondary utilities row: Rename, Edit (SSH), Uninstall (SSH), Remove
            let mut util_row = view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .w_full();

            let mut left_utils = view().flex_row().items_center().gap(px(4.0));
            let init_name = detail.name.clone();
            left_utils = left_utils.child(ghost_btn(
                locale.tr("Rename", "重命名", "重新命名"),
                Some(icons::pencil()),
                false,
                detail.rename_pending,
                26.0,
                theme,
                move || {
                    rename_draft.set(init_name.clone());
                    inline_mode.set(DetailInlineMode::Rename);
                },
            ));

            if detail.can_edit_ssh {
                let rid_edit = detail.runtime_id.clone();
                let b_edit = bridge.clone();
                left_utils = left_utils.child(ghost_btn(
                    locale.tr("Edit", "编辑", "編輯"),
                    Some(icons::sliders()),
                    false,
                    false,
                    26.0,
                    theme,
                    move || b_edit.send(RuntimeManagerCommand::EditSshProfile(rid_edit.clone())),
                ));
            }

            let mut right_utils = view().flex_row().items_center().gap(px(4.0));
            if detail.is_active
                && detail.is_local
                && !detail.can_uninstall_ssh
                && !detail.can_remove
            {
                right_utils = right_utils.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(6.0))
                        .child(
                            svg(icons::check())
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(theme.success),
                        )
                        .child(
                            text(locale.tr("Current workbench", "当前工作台", "目前工作台"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                );
            }
            if detail.can_uninstall_ssh {
                right_utils = right_utils.child(danger_btn(
                    locale.tr("Uninstall", "卸载", "解除安裝"),
                    None,
                    false,
                    detail.ssh_uninstall_running,
                    26.0,
                    theme,
                    move || {
                        uninstall_remove_home.set(false);
                        inline_mode.set(DetailInlineMode::Uninstall);
                    },
                ));
            }
            if detail.can_remove {
                right_utils = right_utils.child(danger_btn(
                    locale.tr("Remove", "移除", "移除"),
                    None,
                    false,
                    false,
                    26.0,
                    theme,
                    move || inline_mode.set(DetailInlineMode::Remove),
                ));
            }

            util_row = util_row.child(left_utils).child(right_utils);
            if show_primary_row {
                wrap.child(primary_row).child(util_row)
            } else {
                wrap.child(util_row)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_kind_parses_common_host_hints() {
        assert_eq!(
            RuntimeOsKind::from_os_hint(Some("linux")),
            RuntimeOsKind::Linux
        );
        assert_eq!(
            RuntimeOsKind::from_os_hint(Some("Ubuntu Linux")),
            RuntimeOsKind::Linux
        );
        assert_eq!(
            RuntimeOsKind::from_os_hint(Some("darwin")),
            RuntimeOsKind::MacOs
        );
        assert_eq!(
            RuntimeOsKind::from_os_hint(Some("macOS")),
            RuntimeOsKind::MacOs
        );
        assert_eq!(
            RuntimeOsKind::from_os_hint(Some("windows")),
            RuntimeOsKind::Windows
        );
        assert_eq!(
            RuntimeOsKind::from_os_hint(Some("WSL2")),
            RuntimeOsKind::Wsl
        );
        assert_eq!(RuntimeOsKind::from_os_hint(None), RuntimeOsKind::Unknown);
        assert_eq!(
            RuntimeOsKind::from_os_hint(Some("  ")),
            RuntimeOsKind::Unknown
        );
    }

    #[test]
    fn session_count_and_switcher_copy_localize_across_all_ten_locales() {
        for loc in [
            TopbarLocale::En,
            TopbarLocale::ZhCn,
            TopbarLocale::ZhTw,
            TopbarLocale::Ja,
            TopbarLocale::Ko,
            TopbarLocale::De,
            TopbarLocale::Fr,
            TopbarLocale::Es,
            TopbarLocale::PtBr,
            TopbarLocale::Ru,
        ] {
            let one = format_session_count(loc, 1);
            let many = format_session_count(loc, 6);
            assert!(one.contains('1'), "{loc:?} singular: {one}");
            assert!(many.contains('6'), "{loc:?} plural: {many}");
            assert!(
                !many.contains("{}"),
                "{loc:?} placeholder unreplaced: {many}"
            );
            let ratio = format_online_ratio(loc, 2, 3);
            assert!(
                ratio.contains("2/3") && !ratio.contains("{}"),
                "{loc:?} ratio: {ratio}"
            );

            for (en, zh_cn, zh_tw) in [
                ("Instances", "实例", "執行個體"),
                ("Instance details", "实例详情", "執行個體詳情"),
                ("Add instance", "添加实例", "新增執行個體"),
                ("Switch instance", "切换实例", "切換執行個體"),
                ("Focused", "单实例", "單執行個體"),
                ("Current workbench", "当前工作台", "目前工作台"),
                (
                    "Auto-connect on startup",
                    "启动时自动连接",
                    "啟動時自動連線",
                ),
                ("Reconnect", "重新连接", "重新連線"),
                ("Disconnect", "断开连接", "中斷連線"),
                ("Cancel connection", "取消连接", "取消連線"),
                ("Choose connection mode", "选择连接方式", "選擇連線方式"),
                ("Data dir", "数据目录", "資料目錄"),
                (
                    "Remote home in use · click to choose",
                    "远端目录使用中 · 点击选择",
                    "遠端目錄使用中 · 點擊選擇",
                ),
                ("All instances", "全部实例", "全部執行個體"),
                (
                    "Show all {} instances",
                    "同时显示 {} 台实例",
                    "同時顯示 {} 台執行個體",
                ),
                (
                    "Online instances ({})",
                    "在线实例 ({})",
                    "線上執行個體 ({})",
                ),
                (
                    "Hide offline instances automatically",
                    "自动过滤离线实例",
                    "自動過濾離線執行個體",
                ),
            ] {
                let text = loc.tr(en, zh_cn, zh_tw);
                assert!(!text.is_empty());
                assert!(
                    !text.ends_with("...") && !text.ends_with('…'),
                    "Vibex desktop commands must not end with ellipsis: {loc:?} -> {text}"
                );
                if loc != TopbarLocale::En && !(loc == TopbarLocale::Fr && en == "Instances") {
                    assert_ne!(text, en, "expected localized copy for `{en}` in {loc:?}");
                }
            }
        }
    }

    #[test]
    fn runtime_manager_bridge_recovers_from_poisoned_mutexes() {
        let initial = RuntimeManagerSnapshot {
            revision: 1,
            online_count: 1,
            total_count: 2,
            ..Default::default()
        };
        let (bridge, _cmd_rx) = RuntimeManagerBridge::new(initial.clone());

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

        assert_eq!(bridge.latest_snapshot(), initial);

        let mut rx = bridge.subscribe_snapshots();
        assert_eq!(rx.try_recv().unwrap(), initial);

        let updated = RuntimeManagerSnapshot {
            revision: 2,
            online_count: 2,
            total_count: 2,
            ..Default::default()
        };
        bridge.push_snapshot(updated.clone());
        assert_eq!(bridge.latest_snapshot(), updated);
        assert_eq!(rx.try_recv().unwrap(), updated);
    }

    #[test]
    fn narrow_runtime_row_truncates_subtitle_without_overlapping_shortcut() {
        use nsh_core::{
            AttributedText, Core, MountItem, NodeId, Points, Size, TextEngine, TextLayout,
            element::{EngineContext, JsEvent, Root},
            geometry::Bounds,
        };
        use std::collections::HashMap;

        #[derive(Default)]
        struct FixedAdvanceTextEngine;

        impl TextEngine for FixedAdvanceTextEngine {
            type Prepared = usize;

            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }

            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 7.5;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points(16.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(16.0),
                    },
                }
            }

            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let long_meta = "SSH · peatboy@100.78.36.59 · last online 12 minutes ago";
        let long_name = "very-long-development-instance-name";
        let snapshot = RuntimeManagerSnapshot {
            revision: 1,
            locale: TopbarLocale::ZhCn,
            stage: RuntimeManagerStageKind::List,
            online_count: 1,
            total_count: 2,
            local_runtime: RuntimeListItem {
                id: "local".to_string(),
                name: "公司".to_string(),
                is_local: true,
                active: true,
                session_count: Some(149),
                shortcut_hint: Some("Ctrl+1".to_string()),
                detail_available: true,
                ..Default::default()
            },
            remotes: vec![RuntimeListItem {
                id: "remote-1".to_string(),
                name: long_name.to_string(),
                is_local: false,
                active: false,
                transport_tag: Some("SSH".to_string()),
                state_label: "正在连接".to_string(),
                state_tone: RuntimeTone::Warning,
                meta: long_meta.to_string(),
                issue_note: Some("ssh_boot_failed — ssh_launch_timeout_exceeded".to_string()),
                shortcut_hint: Some("Ctrl+2".to_string()),
                detail_available: true,
                ..Default::default()
            }]
            .into(),
            ..Default::default()
        };

        let (bridge, _cmd_rx) = RuntimeManagerBridge::new(snapshot);
        let _ctx = EngineContext::default().with(bridge).enter();
        let mut core = Core::new(
            FixedAdvanceTextEngine,
            Size {
                width: Points(260.0),
                height: Points(360.0),
            },
        );
        let root = Root::of::<RuntimeManagerRoot>();
        core.mount_root(&root);

        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut frames: HashMap<NodeId, Bounds<Points>> = HashMap::new();
        let mut texts: HashMap<NodeId, String> = HashMap::new();

        for _ in 0..8 {
            let mut events = Vec::new();
            core.take_events(&mut events);
            let mut had_layout = false;
            for ev in events {
                if let JsEvent::LayoutListener {
                    host,
                    id,
                    listener,
                    frame,
                } = ev
                {
                    core.component_layout(host, id, &listener, frame);
                    had_layout = true;
                }
            }
            let Some(batch) = core.commit() else {
                if !had_layout {
                    break;
                }
                continue;
            };
            for item in batch.items {
                match item {
                    MountItem::Insert { parent, child, .. } => {
                        parents.insert(child, parent);
                    }
                    MountItem::Frame { id, frame } => {
                        frames.insert(id, frame);
                    }
                    MountItem::Text { id, text, .. } => {
                        texts.insert(id, text.text.to_string());
                    }
                    MountItem::Delete { id } => {
                        parents.remove(&id);
                        frames.remove(&id);
                        texts.remove(&id);
                    }
                    _ => {}
                }
            }
        }

        let abs_x = |mut id: NodeId| -> Option<(f32, f32)> {
            let frame = *frames.get(&id)?;
            let mut x = frame.origin.x.0;
            while let Some(&parent) = parents.get(&id) {
                if let Some(pf) = frames.get(&parent) {
                    x += pf.origin.x.0;
                }
                id = parent;
            }
            Some((x, x + frame.size.width.0))
        };

        let find_bounds = |needle: &str| -> (f32, f32) {
            let (&id, _) = texts
                .iter()
                .find(|(_, content)| content.contains(needle))
                .unwrap_or_else(|| panic!("expected text containing `{needle}`"));
            abs_x(id).expect("text node should have a computed frame")
        };

        let (shortcut_left, shortcut_right) = find_bounds("Ctrl+2");
        let (_, meta_right) = find_bounds("peatboy@100.78.36.59");
        let (_, name_right) = find_bounds(long_name);
        let (_, issue_right) = find_bounds("ssh_boot_failed");

        assert!(
            meta_right <= shortcut_left + 0.5,
            "subtitle meta right edge ({meta_right}) must not overlap Ctrl+2 left edge ({shortcut_left})"
        );
        assert!(
            name_right <= shortcut_left + 0.5,
            "instance title right edge ({name_right}) must not overlap Ctrl+2 left edge ({shortcut_left})"
        );
        assert!(
            issue_right <= shortcut_left + 0.5,
            "issue note right edge ({issue_right}) must not overlap Ctrl+2 left edge ({shortcut_left})"
        );
        assert!(
            shortcut_right <= 260.0,
            "shortcut hint ({shortcut_right}) must stay inside narrow 260px panel"
        );
    }
}
