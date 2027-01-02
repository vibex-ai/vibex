//! Unified full-canvas Agents workbench: compact header + single-row filter
//! dock + 3-column precision workbench cards (full-width title, 2-line summary,
//! aligned metadata/action rail), sticky breadcrumb detail page with framed
//! identity plate, and Custom ACP Agent creator.

pub mod auth;
pub mod custom_agent;
pub mod install;
pub mod provider_modal;
pub mod sources;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use nsh_core::animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec, PlaybackDirection};
use nsh_core::element::{AnimatedValue, Motion, Spring, animated_value, motion, reduce_motion};
use nsh_core::prelude::*;
use vibex_core::{
    AgentBuiltinTool, AgentManagedInstallActivity, AgentManagedInstallProgress,
    AgentManagedInstallStage, AgentManagedInstallStatus, unix_timestamp_ms,
};
use vibex_nsh_ui::{
    FilterChipItem, NshLocale, NshTheme, SegmentItem, accent_cta_btn, bind_card_grid_reveal_slot,
    brand_mark_slot, card_grid, card_grid_columns, card_grid_from, centered_stage,
    clamp_card_summary, danger_btn, empty_state, format_bytes, grouped_list_card, icons,
    muted_pill, outline_action_btn, pill_filter_bar, play_motion_from_start, search_bar,
    secondary_btn, section_heading, segmented_control, skeleton_bar, status_badge, status_pill,
    toggle_switch, tonal_card, tonal_tile, workbench_breadcrumb_bar, workbench_card,
};

use crate::{
    bridge::{
        AgentBuiltinToolAction, AgentSidebarItem, ManagementBridge, ManagementCommand,
        ManagementSnapshot, SelectedAgentDetailView, agent_matches_search,
    },
    overlays::ConfirmModalState,
    shared::{
        DETAIL_STAGE_MAX_WIDTH, DetailSpecItem, STAGE_HORIZONTAL_PADDING,
        WORKBENCH_STAGE_MAX_WIDTH, card_footer_meta_text, catalog_card_frame,
        detail_identity_plate_with_extras, reveal_block, toolbar_divider, workbench_section_header,
        workbench_toolbar_dock,
    },
};

/// Category filter for the Agents overview grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentCategoryFilter {
    #[default]
    All,
    Managed,
    LocalCli,
    Custom,
    Updates,
}

impl AgentCategoryFilter {
    fn as_id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Managed => "managed",
            Self::LocalCli => "local",
            Self::Custom => "custom",
            Self::Updates => "updates",
        }
    }

    fn from_id(id: &str) -> Self {
        match id {
            "managed" => Self::Managed,
            "local" => Self::LocalCli,
            "custom" => Self::Custom,
            "updates" => Self::Updates,
            _ => Self::All,
        }
    }
}

/// Local reactive Signals owned by the Agents workbench.
#[derive(Clone, Copy)]
pub struct AgentsLocalState {
    pub search_query: Signal<String>,
    /// `0` = All Agents, `1` = Enabled only
    pub active_tab: Signal<usize>,
    pub category_filter: Signal<AgentCategoryFilter>,
    pub custom_nonce: Signal<u64>,
    pub custom_id: Signal<String>,
    pub custom_label: Signal<String>,
    pub custom_description: Signal<String>,
    pub custom_command: Signal<String>,
    pub custom_args: Signal<String>,
    pub custom_env: Signal<String>,
    pub auth_agent_id: Signal<Option<String>>,
    pub auth_env_values: Signal<BTreeMap<String, String>>,
    pub callback_nonce: Signal<u64>,
    pub callback_url: Signal<String>,
    pub install_clock_active: Signal<bool>,
    pub install_clock_ms: Signal<i64>,
    pub install_timer_running: Signal<bool>,
    pub install_track_width: Signal<f32>,
    pub install_fill_translate_x: AnimatedValue,
    pub install_indeterminate_motion: Motion,
    pub install_anim_state: Signal<InstallBarAnimState>,
}

/// Retained animation state for the Agent installation progress bar so native
/// UI-thread `AnimatedValue` and `Motion` animations continue uninterrupted
/// across snapshot refreshes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstallBarAnimState {
    pub agent_id: Option<String>,
    pub stage: Option<AgentManagedInstallStage>,
    pub percent: Option<u8>,
    pub indeterminate_width: Option<f32>,
}

impl AgentsLocalState {
    pub fn init() -> Self {
        Self {
            search_query: signal(String::new()),
            active_tab: signal(0),
            category_filter: signal(AgentCategoryFilter::All),
            custom_nonce: signal(0),
            custom_id: signal(String::new()),
            custom_label: signal(String::new()),
            custom_description: signal(String::new()),
            custom_command: signal(String::new()),
            custom_args: signal(String::new()),
            custom_env: signal(String::new()),
            auth_agent_id: signal(None),
            auth_env_values: signal(BTreeMap::new()),
            callback_nonce: signal(0),
            callback_url: signal(String::new()),
            install_clock_active: signal(false),
            install_clock_ms: signal(unix_timestamp_ms()),
            install_timer_running: signal(false),
            install_track_width: signal(640.0),
            install_fill_translate_x: animated_value(-640.0),
            install_indeterminate_motion: motion(),
            install_anim_state: signal(InstallBarAnimState::default()),
        }
    }

    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let agents = &snap.agents_section;
        if self.custom_nonce.get_untracked() != agents.custom_agent_editor_nonce {
            self.custom_nonce.set(agents.custom_agent_editor_nonce);
            self.custom_id.set(String::new());
            self.custom_label.set(String::new());
            self.custom_description.set(String::new());
            self.custom_command.set(String::new());
            self.custom_args.set(String::new());
            self.custom_env.set(String::new());
        }

        if self.auth_agent_id.get_untracked() != agents.selected_agent_id {
            self.auth_agent_id.set(agents.selected_agent_id.clone());
            self.auth_env_values.set(BTreeMap::new());
            self.callback_url.set(String::new());
        }

        if let Some(handoff) = agents
            .selected_detail
            .as_ref()
            .and_then(|d| d.auth.browser_handoff.as_ref())
            && self.callback_nonce.get_untracked() != handoff.nonce
        {
            self.callback_nonce.set(handoff.nonce);
            self.callback_url.set(String::new());
        }

        if self.category_filter.get_untracked() == AgentCategoryFilter::Updates
            && !agents.items.iter().any(has_agent_update)
        {
            self.category_filter.set(AgentCategoryFilter::All);
        }

        let active_install = agents
            .selected_detail
            .as_ref()
            .filter(|d| agents.detail_open && d.installation_pending);
        let is_active = active_install.is_some();

        if self.install_clock_active.get_untracked() != is_active {
            self.install_clock_active.set(is_active);
        }
        if let Some(detail) = active_install {
            let stage = detail
                .install_progress
                .as_ref()
                .map_or(AgentManagedInstallStage::ResolvingRelease, |p| p.stage);
            let percent = detail
                .install_progress
                .as_ref()
                .and_then(|p| p.percent.map(|v| v.min(100)));
            self.sync_install_bar_animation(Some(detail.id.as_str()), Some(stage), percent, false);
            self.install_clock_ms.set(unix_timestamp_ms());
            if !self.install_timer_running.get_untracked() {
                self.install_timer_running.set(true);
                let active_sig = self.install_clock_active;
                let clock_sig = self.install_clock_ms;
                let running_sig = self.install_timer_running;
                spawn(async move {
                    loop {
                        timer(Duration::from_secs(1)).await;
                        if !active_sig.get_untracked() {
                            break;
                        }
                        clock_sig.set(unix_timestamp_ms());
                    }
                    running_sig.set(false);
                });
            }
        } else {
            self.sync_install_bar_animation(None, None, None, false);
        }
    }

    pub(crate) fn sync_install_bar_for_track_width(&self, width: f32) {
        self.install_track_width.set(width);
        let prev = self.install_anim_state.get_untracked();
        if prev.agent_id.is_some() {
            self.sync_install_bar_animation(
                prev.agent_id.as_deref(),
                prev.stage,
                prev.percent,
                true,
            );
        }
    }

    fn sync_install_bar_animation(
        &self,
        agent_id: Option<&str>,
        stage: Option<AgentManagedInstallStage>,
        percent: Option<u8>,
        width_changed: bool,
    ) {
        let track_w = self.install_track_width.get_untracked().max(120.0);
        let prev = self.install_anim_state.get_untracked();

        let Some(agent_id) = agent_id else {
            if prev.indeterminate_width.is_some() {
                self.install_indeterminate_motion.stop();
                self.install_indeterminate_motion.reset();
            }
            if prev.agent_id.is_some() {
                self.install_anim_state.set(InstallBarAnimState::default());
            }
            return;
        };

        let same_agent = prev.agent_id.as_deref() == Some(agent_id);
        let same_stage = same_agent && prev.stage == stage;
        let reduced = reduce_motion();

        if let Some(pct) = percent {
            if prev.indeterminate_width.is_some() {
                self.install_indeterminate_motion.stop();
                self.install_indeterminate_motion.reset();
            }
            let target_tx = determinate_fill_translate_x(pct, track_w);
            let should_snap = reduced || width_changed || !same_stage || prev.percent.is_none();
            if should_snap {
                self.install_fill_translate_x.set(target_tx);
            } else if prev.percent != Some(pct) {
                let _ = self
                    .install_fill_translate_x
                    .spring(target_tx, Spring::new(260.0));
            }
            let next = InstallBarAnimState {
                agent_id: Some(agent_id.to_string()),
                stage,
                percent: Some(pct),
                indeterminate_width: None,
            };
            if prev != next {
                self.install_anim_state.set(next);
            }
        } else {
            let next_width = if reduced {
                if prev.indeterminate_width.is_some() {
                    self.install_indeterminate_motion.stop();
                    self.install_indeterminate_motion.reset();
                }
                None
            } else {
                let needs_restart = prev
                    .indeterminate_width
                    .is_none_or(|running_w| (running_w - track_w).abs() >= 2.0);
                if needs_restart {
                    play_motion_from_start(
                        &self.install_indeterminate_motion,
                        indeterminate_bar_motion_spec(track_w),
                    );
                }
                Some(track_w)
            };
            let next = InstallBarAnimState {
                agent_id: Some(agent_id.to_string()),
                stage,
                percent: None,
                indeterminate_width: next_width,
            };
            if prev != next {
                self.install_anim_state.set(next);
            }
        }
    }
}

/// Computes the horizontal translation (`px`) of a full-width rounded fill bar
/// inside an `overflow_hidden` track of `track_width` so the right cap stays
/// circular at every percentage without stretching via `scale_x`.
pub fn determinate_fill_translate_x(percent: u8, track_width: f32) -> f32 {
    let track_w = track_width.max(1.0);
    let clamped = percent.min(100);
    let fill_w = if clamped == 0 {
        0.0
    } else {
        (track_w * (clamped as f32 / 100.0)).clamp(6.0, track_w)
    };
    fill_w - track_w
}

/// Width (`px`) of the sweeping indeterminate pill for a given track width.
pub fn indeterminate_bar_segment_width(track_width: f32) -> f32 {
    let track_w = track_width.max(1.0);
    (track_w * 0.30).clamp(48.0, 160.0).min(track_w)
}

/// Native UI-thread infinite left-to-right sweep specification for an
/// indeterminate Agent install progress bar.
pub fn indeterminate_bar_motion_spec(track_width: f32) -> MotionSpec {
    let track_w = track_width.max(1.0);
    let seg_w = indeterminate_bar_segment_width(track_w);
    MotionSpec::new(
        KeyframeTiming::new(1300.0)
            .easing(Easing::Bezier(0.4, 0.0, 0.2, 1.0))
            .infinite()
            .direction(PlaybackDirection::Normal),
    )
    .values(MotionChannel::TranslateX, [-seg_w, track_w])
}

/// View projection derived strictly from the authoritative runtime's live
/// [`AgentManagedInstallProgress`] snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentInstallProgressDisplay {
    pub active_stage: usize,
    pub percent: Option<u8>,
    pub primary_label: String,
    pub secondary_label: String,
    pub subtitle: String,
}

/// Format elapsed install duration concisely (`12s`, `1m 05s`).
pub fn format_agent_install_elapsed(elapsed_secs: u64) -> String {
    if elapsed_secs >= 60 {
        let mins = elapsed_secs / 60;
        let secs = elapsed_secs % 60;
        format!("{mins}m {secs:02}s")
    } else {
        format!("{elapsed_secs}s")
    }
}

/// Derive honest progress presentation from authoritative runtime install
/// progress. Never fabricates a percentage when the current step is
/// indeterminate.
pub fn present_agent_install_progress(
    progress: Option<&AgentManagedInstallProgress>,
    fallback_subtitle: &str,
    now_ms: i64,
    locale: NshLocale,
) -> AgentInstallProgressDisplay {
    let stage = progress.map_or(AgentManagedInstallStage::ResolvingRelease, |p| p.stage);
    let activity = progress.and_then(|p| p.activity);
    let percent = progress.and_then(|p| p.percent.map(|v| v.min(100)));
    let downloaded_bytes = progress.and_then(|p| p.downloaded_bytes);
    let total_bytes = progress.and_then(|p| p.total_bytes).filter(|&b| b > 0);
    let elapsed_secs = progress
        .map(|p| now_ms.saturating_sub(p.started_at_ms).max(0) as u64 / 1000)
        .unwrap_or(0);
    let elapsed_label = format_agent_install_elapsed(elapsed_secs);

    let transfer_label = match (downloaded_bytes, total_bytes) {
        (Some(dl), Some(total)) => Some(format!("{} / {}", format_bytes(dl), format_bytes(total))),
        (Some(dl), None) if dl > 0 => Some(format_bytes(dl)),
        _ => None,
    };

    let primary_label = if let Some(pct) = percent {
        format!("{pct}%")
    } else if let Some(dl) = downloaded_bytes.filter(|&b| b > 0) {
        format_bytes(dl)
    } else {
        match (stage, activity) {
            (AgentManagedInstallStage::ResolvingRelease, _) => {
                locale.tr("Resolving", "解析中", "解析中")
            }
            (
                AgentManagedInstallStage::DownloadingPackage,
                Some(
                    AgentManagedInstallActivity::InstallingNpmPackages
                    | AgentManagedInstallActivity::CreatingPythonEnvironment
                    | AgentManagedInstallActivity::InstallingPythonPackages,
                ),
            ) => locale.tr("Installing", "安装中", "安裝中"),
            (
                AgentManagedInstallStage::DownloadingPackage,
                Some(
                    AgentManagedInstallActivity::ExtractingNodeRuntime
                    | AgentManagedInstallActivity::ExtractingUvRuntime,
                ),
            ) => locale.tr("Extracting", "解压中", "解壓中"),
            (AgentManagedInstallStage::DownloadingPackage, _) => {
                locale.tr("Downloading", "下载中", "下載中")
            }
            (
                AgentManagedInstallStage::ExtractingAndVerifying,
                Some(AgentManagedInstallActivity::InstallingNpmPackages),
            ) => locale.tr("Installing", "安装中", "安裝中"),
            (AgentManagedInstallStage::ExtractingAndVerifying, _) => {
                locale.tr("Verifying", "校验中", "驗證中")
            }
            (AgentManagedInstallStage::ProbingRuntime, _) => {
                locale.tr("Probing", "探测中", "探測中")
            }
        }
        .to_string()
    };

    let secondary_label = match (percent.is_some(), transfer_label) {
        (true, Some(transfer)) => format!("{transfer} · {elapsed_label}"),
        _ => elapsed_label,
    };

    let subtitle = match activity {
        Some(AgentManagedInstallActivity::ResolvingRelease) => locale
            .tr(
                "Resolving release metadata and package manifest.",
                "正在解析最新版本与托管安装包清单。",
                "正在解析最新版本與託管安裝套件清單。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::DownloadingNodeRuntime) => locale
            .tr(
                "Downloading managed Node.js runtime required by this Agent.",
                "正在下载此 Agent 所需的托管 Node.js 运行时。",
                "正在下載此 Agent 所需的託管 Node.js 執行階段。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::ExtractingNodeRuntime) => locale
            .tr(
                "Extracting managed Node.js runtime.",
                "正在解压托管 Node.js 运行时。",
                "正在解壓託管 Node.js 執行階段。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::DownloadingUvRuntime) => locale
            .tr(
                "Downloading managed uv runtime required by this Agent.",
                "正在下载此 Agent 所需的托管 uv 运行时。",
                "正在下載此 Agent 所需的託管 uv 執行階段。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::ExtractingUvRuntime) => locale
            .tr(
                "Extracting managed uv runtime.",
                "正在解压托管 uv 运行时。",
                "正在解壓託管 uv 執行階段。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::DownloadingPackage) => locale
            .tr(
                "Downloading managed package and verifying stream integrity.",
                "正在下载托管安装包并实时校验数据。",
                "正在下載託管安裝套件並即時驗證資料。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::InstallingNpmPackages) => locale
            .tr(
                "Installing managed npm packages and dependencies.",
                "正在通过 npm 拉取并安装托管依赖包。",
                "正在透過 npm 拉取並安裝託管相依套件。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::CreatingPythonEnvironment) => locale
            .tr(
                "Preparing isolated Python environment via uv.",
                "正在通过 uv 准备独立的 Python 运行环境。",
                "正在透過 uv 準備獨立的 Python 執行環境。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::InstallingPythonPackages) => locale
            .tr(
                "Installing Python packages and dependencies via uv.",
                "正在通过 uv 拉取并安装 Python 依赖包。",
                "正在透過 uv 拉取並安裝 Python 相依套件。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::ExtractingAndVerifying) => locale
            .tr(
                "Verifying checksums and extracting installation files.",
                "正在校验完整性并解压安装文件。",
                "正在驗證完整性並解壓安裝檔案。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::ConfiguringRuntime) => locale
            .tr(
                "Registering managed ACP runtime configuration.",
                "正在写入并关联托管 ACP 运行时配置。",
                "正在寫入並關聯託管 ACP 執行階段設定。",
            )
            .to_string(),
        Some(AgentManagedInstallActivity::ProbingRuntime) => locale
            .tr(
                "Probing runtime capabilities, models, and authentication methods.",
                "正在探测运行时能力、模型列表与认证方式。",
                "正在探測執行階段能力、模型清單與驗證方式。",
            )
            .to_string(),
        None => fallback_subtitle.to_string(),
    };

    AgentInstallProgressDisplay {
        active_stage: stage.step_index(),
        percent,
        primary_label,
        secondary_label,
        subtitle,
    }
}

/// Returns true when an Agent belongs to the pinned "Enabled" group on the
/// overview grid.
pub fn is_agent_enabled_group(item: &AgentSidebarItem) -> bool {
    item.added && item.enabled
}

/// Returns true when a managed Agent has an actionable runtime update that
/// is neither pinned nor skipped at its available version.
pub fn has_agent_update(item: &AgentSidebarItem) -> bool {
    item.managed_status == AgentManagedInstallStatus::UpdateAvailable
        && !item.update_pinned
        && !item.update_suppressed
}

/// Filter visible Agent overview items by search query, tab selection, and
/// optional updates-only filter.
pub fn filter_agent_items<'a>(
    items: &'a [AgentSidebarItem],
    query: &str,
    enabled_only: bool,
    updates_only: bool,
) -> Vec<&'a AgentSidebarItem> {
    items
        .iter()
        .filter(|item| !enabled_only || is_agent_enabled_group(item))
        .filter(|item| !updates_only || has_agent_update(item))
        .filter(|item| agent_matches_search(item, query))
        .collect()
}

fn matches_category(item: &AgentSidebarItem, category: AgentCategoryFilter) -> bool {
    match category {
        AgentCategoryFilter::All => true,
        AgentCategoryFilter::Managed => item.managed && !item.is_custom,
        AgentCategoryFilter::LocalCli => !item.managed && !item.is_custom,
        AgentCategoryFilter::Custom => item.is_custom,
        AgentCategoryFilter::Updates => has_agent_update(item),
    }
}

/// Partition filtered Agent items into the pinned "Enabled" group and the
/// secondary "Available" group while preserving the host sort order.
pub fn partition_agent_groups<'a>(
    items: &[&'a AgentSidebarItem],
) -> (Vec<&'a AgentSidebarItem>, Vec<&'a AgentSidebarItem>) {
    let mut enabled = Vec::new();
    let mut available = Vec::new();
    for item in items {
        if is_agent_enabled_group(item) {
            enabled.push(*item);
        } else {
            available.push(*item);
        }
    }
    (enabled, available)
}

/// Build a concise 2-line summary for an Agent overview card.
pub fn agent_card_summary(item: &AgentSidebarItem, locale: NshLocale) -> String {
    if let Some(desc) = item
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return clamp_card_summary(desc, 96);
    }

    let fallback = if item.is_custom {
        locale.tr(
            "Custom ACP executable registered locally for Vibex sessions.",
            "本地注册的自定义 ACP 可执行程序，可用于 Vibex 会话。",
            "本機註冊的自訂 ACP 可執行程式，可用於 Vibex 工作階段。",
        )
    } else if item.managed {
        locale.tr(
            "Vibex-managed ACP agent with automatic runtime installation and updates.",
            "由 Vibex 托管的 ACP Agent，支持运行时自动安装与版本更新。",
            "由 Vibex 託管的 ACP Agent，支援執行階段自動安裝與版本更新。",
        )
    } else {
        locale.tr(
            "Local CLI coding agent integrated via the Agent Client Protocol.",
            "通过 ACP 协议接入的本地 CLI 编程 Agent。",
            "透過 ACP 協定接入的本機 CLI 程式開發 Agent。",
        )
    };
    clamp_card_summary(fallback, 96)
}

fn agent_card_footer_meta(item: &AgentSidebarItem, locale: NshLocale) -> String {
    let origin = if item.is_custom {
        locale.tr("Custom ACP", "自定义 ACP", "自訂 ACP")
    } else if item.managed {
        locale.tr("Managed", "托管运行时", "託管執行階段")
    } else {
        locale.tr("Local CLI", "本地 CLI", "本機 CLI")
    };

    if item.added {
        if item.supports_model_providers && item.provider_profile_count > 0 {
            let cfg = locale.tr_fmt(
                "{n} configs",
                "{n} 个配置",
                "{n} 個設定",
                &[("n", item.provider_profile_count.to_string())],
            );
            format!("{origin} · {cfg}")
        } else {
            format!("{origin} · {}", item.status_label)
        }
    } else {
        origin.to_string()
    }
}

/// Top-level single-canvas router for the Agents section.
pub fn render_agents_workbench(
    snap: Arc<ManagementSnapshot>,
    local: AgentsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let agents = &snap.agents_section;

    if agents.custom_agent_editor_open {
        return render_custom_agent_stage(&snap, local, theme, bridge);
    }

    if agents.detail_open {
        return render_agent_detail_stage(&snap, local, confirm_modal, theme, bridge);
    }

    render_agents_overview(&snap, local, workbench_width, theme, bridge)
}

fn render_agents_overview(
    snap: &ManagementSnapshot,
    local: AgentsLocalState,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let agents = snap.agents_section.clone();
    let grid_inner_width =
        (workbench_width.min(WORKBENCH_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
    let columns = card_grid_columns(grid_inner_width);

    let total_count = agents.items.len();
    let enabled_count = agents
        .items
        .iter()
        .filter(|item| is_agent_enabled_group(item))
        .count();
    let update_count = agents
        .items
        .iter()
        .filter(|item| has_agent_update(item))
        .count();
    let has_custom = agents.items.iter().any(|item| item.is_custom);
    let has_local_cli = agents
        .items
        .iter()
        .any(|item| !item.managed && !item.is_custom);

    let summary = (total_count > 0).then(|| {
        locale.tr_fmt(
            "{enabled} enabled · {total} total",
            "已启用 {enabled} 个 · 共 {total} 个",
            "已啟用 {enabled} 個 · 共 {total} 個",
            &[
                ("enabled", enabled_count.to_string()),
                ("total", total_count.to_string()),
            ],
        )
    });

    let b_custom = bridge.clone();
    let header_row = workbench_section_header(
        locale.tr("Agents", "Agents", "Agents"),
        summary,
        vec![secondary_btn(
            locale.tr("Add custom Agent", "添加自定义 Agent", "新增自訂 Agent"),
            Some(icons::plus()),
            agents.busy,
            false,
            30.0,
            theme,
            move || b_custom.send(ManagementCommand::OpenCustomAgentEditor),
        )],
        theme,
    );

    let active_tab_sig = local.active_tab;
    let category_sig = local.category_filter;
    let search_sig = local.search_query;

    let search = view().w(px(252.0)).flex_shrink_0().child(search_bar(
        search_sig,
        locale.tr("Search Agents", "搜索 Agent", "搜尋 Agent"),
        false,
        32.0,
        theme,
        move |v| search_sig.set(v),
    ));

    let toolbar_dock = dynamic(move || {
        let active_tab = active_tab_sig.get();
        let active_cat = category_sig.get();
        let enabled_label = if enabled_count > 0 {
            format!(
                "{} {}",
                locale.tr("Enabled", "已启用", "已啟用"),
                enabled_count
            )
        } else {
            locale.tr("Enabled", "已启用", "已啟用").to_string()
        };
        let switcher = segmented_control(
            vec![
                SegmentItem::text(locale.tr("All", "全部", "全部")),
                SegmentItem::text(enabled_label),
            ],
            active_tab,
            false,
            32.0,
            false,
            theme,
            move |idx| active_tab_sig.set(idx),
        );

        let mut chips = vec![
            FilterChipItem::new("all", locale.tr("All", "全部", "全部")),
            FilterChipItem::new("managed", locale.tr("Managed", "托管", "託管")),
        ];
        if has_local_cli {
            chips.push(FilterChipItem::new(
                "local",
                locale.tr("Local CLI", "本地 CLI", "本機 CLI"),
            ));
        }
        if has_custom {
            chips.push(FilterChipItem::new(
                "custom",
                locale.tr("Custom", "自定义", "自訂"),
            ));
        }
        if update_count > 0 {
            chips.push(
                FilterChipItem::new("updates", locale.tr("Updates", "可更新", "可更新"))
                    .with_count(update_count),
            );
        }

        let left = view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(switcher)
            .child(toolbar_divider(theme))
            .child(pill_filter_bar(
                chips,
                active_cat.as_id(),
                theme,
                move |id| {
                    category_sig.set(AgentCategoryFilter::from_id(&id));
                },
            ))
            .into_element();

        workbench_toolbar_dock(left, search.clone().into_element())
    });

    let agents_for_grid = agents.clone();
    let bridge_for_grid = bridge.clone();
    let grid_body = dynamic(move || {
        let query = search_sig.get();
        let active_tab = active_tab_sig.get();
        let category = category_sig.get();
        let enabled_only = active_tab == 1;
        let updates_only = category == AgentCategoryFilter::Updates;

        if agents_for_grid.loading && agents_for_grid.items.is_empty() {
            return render_agents_grid_skeleton(columns, theme);
        }

        let filtered: Vec<&AgentSidebarItem> =
            filter_agent_items(&agents_for_grid.items, &query, enabled_only, updates_only)
                .into_iter()
                .filter(|item| matches_category(item, category))
                .collect();

        if filtered.is_empty() {
            let has_filters =
                !query.trim().is_empty() || category != AgentCategoryFilter::All || enabled_only;
            let action = if has_filters {
                Some(secondary_btn(
                    locale.tr("Reset filters", "重置筛选", "重設篩選"),
                    None,
                    false,
                    false,
                    30.0,
                    theme,
                    move || {
                        search_sig.set(String::new());
                        category_sig.set(AgentCategoryFilter::All);
                        active_tab_sig.set(0);
                    },
                ))
            } else {
                let b_add = bridge_for_grid.clone();
                Some(accent_cta_btn(
                    locale.tr(
                        "Add custom ACP Agent",
                        "添加自定义 ACP Agent",
                        "新增自訂 ACP Agent",
                    ),
                    Some(icons::plus()),
                    agents_for_grid.busy,
                    30.0,
                    theme,
                    move || b_add.send(ManagementCommand::OpenCustomAgentEditor),
                ))
            };

            let (title, desc) = if enabled_only && query.trim().is_empty() {
                (
                    locale.tr(
                        "No enabled Agents yet",
                        "暂无已启用的 Agent",
                        "尚無已啟用的 Agent",
                    ),
                    locale.tr(
                        "Switch to All to enable a built-in Agent or register a custom ACP executable.",
                        "切换到「全部」即可启用内置 Agent，或添加自定义 ACP 可执行程序。",
                        "切換至「全部」即可啟用內建 Agent，或新增自訂 ACP 可執行程式。",
                    ),
                )
            } else {
                (
                    locale.tr(
                        "No matching Agents",
                        "未找到匹配的 Agent",
                        "找不到符合的 Agent",
                    ),
                    locale.tr(
                        "Try adjusting your search or filter, or register a custom ACP Agent.",
                        "尝试调整搜索词或筛选条件，或添加自定义 ACP Agent。",
                        "請嘗試調整搜尋詞或篩選條件，或新增自訂 ACP Agent。",
                    ),
                )
            };

            return reveal_block(
                empty_state(icons::bot(), title, Some(desc.to_string()), action, theme),
                2,
            );
        }

        if enabled_only || !query.trim().is_empty() || category != AgentCategoryFilter::All {
            let cards: Vec<AnyElement> = filtered
                .iter()
                .map(|item| {
                    render_agent_status_card(
                        item,
                        agents_for_grid.busy,
                        locale,
                        theme,
                        bridge_for_grid.clone(),
                    )
                })
                .collect();
            return card_grid_from(cards, columns, 16.0, 2).into_element();
        }

        let (enabled_group, available_group) = partition_agent_groups(&filtered);
        let mut sections = view().w_full().flex_col().gap(px(26.0));
        let mut next_slot = 2_usize;

        if !enabled_group.is_empty() {
            let enabled_len = enabled_group.len();
            let cards: Vec<AnyElement> = enabled_group
                .iter()
                .map(|item| {
                    render_agent_status_card(
                        item,
                        agents_for_grid.busy,
                        locale,
                        theme,
                        bridge_for_grid.clone(),
                    )
                })
                .collect();
            let heading_slot = next_slot;
            next_slot = next_slot.saturating_add(1);
            let grid_start = next_slot;
            next_slot = next_slot.saturating_add(enabled_len);
            sections = sections.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(12.0))
                    .child(reveal_block(
                        section_heading(
                            locale.tr("Enabled", "已启用", "已啟用"),
                            Some(enabled_len.to_string()),
                            None,
                            None,
                            theme,
                        ),
                        heading_slot,
                    ))
                    .child(card_grid_from(cards, columns, 16.0, grid_start)),
            );
        }

        if !available_group.is_empty() {
            let available_len = available_group.len();
            let cards: Vec<AnyElement> = available_group
                .iter()
                .map(|item| {
                    render_agent_status_card(
                        item,
                        agents_for_grid.busy,
                        locale,
                        theme,
                        bridge_for_grid.clone(),
                    )
                })
                .collect();
            let heading_slot = next_slot;
            let grid_start = next_slot.saturating_add(1);
            sections = sections.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(12.0))
                    .child(reveal_block(
                        section_heading(
                            locale.tr("Available", "可添加", "可新增"),
                            Some(available_len.to_string()),
                            None,
                            None,
                            theme,
                        ),
                        heading_slot,
                    ))
                    .child(card_grid_from(cards, columns, 16.0, grid_start)),
            );
        }

        sections.into_element()
    });

    let stage = view()
        .w_full()
        .pt(px(22.0))
        .pb(px(48.0))
        .flex_col()
        .gap(px(16.0))
        .child(header_row)
        .child(toolbar_dock)
        .child(view().w_full().pt(px(2.0)).child(grid_body));

    scroll()
        .size_full()
        .min_h(px(0.0))
        .child(centered_stage(
            WORKBENCH_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage,
        ))
        .into_element()
}

fn render_agent_status_card(
    item: &AgentSidebarItem,
    global_busy: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let _ = workbench_card;
    let update_available = has_agent_update(item);
    let row_disabled = global_busy || item.pending;

    let title_badge = if item.update_pinned {
        Some(status_badge(locale.tr("Pinned", "已固定", "已固定"), theme.warning).into_element())
    } else if update_available {
        Some(status_badge(locale.tr("Update", "可更新", "可更新"), theme.success).into_element())
    } else {
        None
    };

    let trailing: AnyElement = if !item.added {
        let b = bridge.clone();
        let id = item.id.clone();
        outline_action_btn(
            locale.tr("Add", "添加", "新增"),
            None,
            row_disabled,
            26.0,
            theme,
            move || {
                b.send(ManagementCommand::SetAgentAdded {
                    agent_id: id.clone(),
                    added: true,
                });
            },
        )
    } else if item.show_install_prompt {
        let b = bridge.clone();
        let id = item.id.clone();
        outline_action_btn(
            locale.tr("Install", "安装", "安裝"),
            None,
            row_disabled,
            26.0,
            theme,
            move || {
                b.send(ManagementCommand::ProbeAgent {
                    agent_id: id.clone(),
                });
            },
        )
    } else {
        let b = bridge.clone();
        let id = item.id.clone();
        let next = !item.enabled;
        toggle_switch(item.enabled, row_disabled, theme, move || {
            b.send(ManagementCommand::ToggleAgentEnabled {
                agent_id: id.clone(),
                enabled: next,
            });
        })
    };

    let footer_meta =
        card_footer_meta_text(agent_card_footer_meta(item, locale), false, None, theme);
    let icon = brand_mark_slot(&item.id, false, 36.0, 20.0, theme).into_element();

    let id_open = item.id.clone();
    catalog_card_frame(
        icon,
        item.label.clone(),
        title_badge,
        None,
        None,
        None::<AnyElement>,
        footer_meta,
        trailing,
        theme,
        move || {
            bridge.send(ManagementCommand::SelectAgent {
                agent_id: id_open.clone(),
            });
        },
    )
}

fn render_custom_agent_stage(
    snap: &ManagementSnapshot,
    local: AgentsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let agents = &snap.agents_section;
    let b_back = bridge.clone();

    let bar = workbench_breadcrumb_bar(
        locale.tr("Agents", "Agents", "Agents"),
        locale.tr("Add custom Agent", "添加自定义 Agent", "新增自訂 Agent"),
        None,
        Vec::new(),
        DETAIL_STAGE_MAX_WIDTH,
        STAGE_HORIZONTAL_PADDING,
        theme,
        move || b_back.send(ManagementCommand::CloseCustomAgentEditor),
    );

    let stage = view()
        .w_full()
        .pt(px(20.0))
        .pb(px(48.0))
        .flex_col()
        .gap(px(16.0))
        .child(custom_agent::render_custom_agent_editor(
            local,
            agents.busy,
            locale,
            theme,
            bridge,
        ));

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .child(bar)
        .child(scroll().flex_1().min_h(px(0.0)).child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage,
        )))
        .into_element()
}

fn render_agent_detail_stage(
    snap: &ManagementSnapshot,
    local: AgentsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let agents = &snap.agents_section;

    let current_name = agents
        .selected_detail
        .as_ref()
        .map(|d| d.label.clone())
        .unwrap_or_else(|| {
            locale
                .tr("Agent detail", "Agent 详情", "Agent 詳情")
                .to_string()
        });

    let bar_actions: Vec<AnyElement> = agents
        .selected_detail
        .as_ref()
        .map(|detail| {
            agent_detail_header_actions(
                detail,
                agents.busy,
                confirm_modal,
                locale,
                theme,
                bridge.clone(),
            )
        })
        .unwrap_or_default();

    let b_back = bridge.clone();
    let bar = workbench_breadcrumb_bar(
        locale.tr("Agents", "Agents", "Agents"),
        current_name,
        None,
        bar_actions,
        DETAIL_STAGE_MAX_WIDTH,
        STAGE_HORIZONTAL_PADDING,
        theme,
        move || b_back.send(ManagementCommand::CloseAgentDetail),
    );

    let mut stage = view()
        .w_full()
        .pt(px(20.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(18.0));

    if agents.loading && !agents.details_ready {
        stage = stage.child(render_agent_detail_skeleton(theme));
        return wrap_detail_with_bar(bar, stage);
    }

    let Some(detail) = agents.selected_detail.as_ref() else {
        let b_return = bridge;
        stage = stage.child(empty_state(
            icons::bot(),
            locale.tr("Agent not found", "未找到此 Agent", "找不到此 Agent"),
            Some(
                locale
                    .tr(
                        "Return to the Agents overview to pick an Agent.",
                        "返回 Agents 总览页重新选择一个 Agent。",
                        "返回 Agents 總覽頁重新選擇一個 Agent。",
                    )
                    .to_string(),
            ),
            Some(secondary_btn(
                locale.tr("Back to Agents", "返回 Agents", "返回 Agents"),
                Some(icons::chevron_left()),
                false,
                false,
                30.0,
                theme,
                move || b_return.send(ManagementCommand::CloseAgentDetail),
            )),
            theme,
        ));
        return wrap_detail_with_bar(bar, stage);
    };

    stage = stage.child(render_agent_identity_hero(
        detail,
        confirm_modal,
        locale,
        theme,
        bridge.clone(),
    ));

    if detail.installation_pending {
        stage = stage.child(render_install_loading_card(detail, local, locale, theme));
        return wrap_detail_with_bar(bar, stage);
    }

    if !detail.added {
        if !detail.managed {
            let b = bridge;
            let id = detail.id.clone();
            stage = stage.child(empty_state(
                icons::bot(),
                locale.tr("Agent not added yet", "尚未添加此 Agent", "尚未新增此 Agent"),
                Some(
                    locale
                        .tr(
                            "Add this Agent to configure its runtime, native credentials, and model sources.",
                            "添加此 Agent 后即可配置其运行时、原生凭证与模型来源。",
                            "新增此 Agent 後即可設定其執行階段、原生憑證與模型來源。",
                        )
                        .to_string(),
                ),
                Some(accent_cta_btn(
                    locale.tr("Add Agent", "添加 Agent", "新增 Agent"),
                    Some(icons::plus()),
                    agents.busy,
                    32.0,
                    theme,
                    move || {
                        b.send(ManagementCommand::SetAgentAdded {
                            agent_id: id.clone(),
                            added: true,
                        });
                    },
                )),
                theme,
            ));
        } else {
            let b = bridge;
            let id = detail.id.clone();
            let can_install = detail.install.can_install;
            let cta = if can_install {
                accent_cta_btn(
                    locale.tr("Install Agent", "安装 Agent", "安裝 Agent"),
                    Some(icons::download()),
                    agents.busy,
                    32.0,
                    theme,
                    move || {
                        b.send(ManagementCommand::InstallManagedAgent {
                            agent_id: id.clone(),
                            upgrading: false,
                        });
                    },
                )
            } else {
                accent_cta_btn(
                    locale.tr("Add Agent", "添加 Agent", "新增 Agent"),
                    Some(icons::plus()),
                    agents.busy,
                    32.0,
                    theme,
                    move || {
                        b.send(ManagementCommand::SetAgentAdded {
                            agent_id: id.clone(),
                            added: true,
                        });
                    },
                )
            };
            stage = stage.child(empty_state(
                icons::bot(),
                if can_install {
                    locale.tr("Agent not installed yet", "尚未安装此 Agent", "尚未安裝此 Agent")
                } else {
                    locale.tr("Agent not added yet", "尚未添加此 Agent", "尚未新增此 Agent")
                },
                Some(
                    locale
                        .tr(
                            "Install and enable this Agent to configure native credentials, model sources, and built-in tools.",
                            "安装并启用此 Agent 后即可配置原生凭证、模型来源与内置能力。",
                            "安裝並啟用此 Agent 後即可設定原生憑證、模型來源與內建能力。",
                        )
                        .to_string(),
                ),
                Some(cta),
                theme,
            ));
        }
        return wrap_detail_with_bar(bar, stage);
    }

    stage = stage.child(auth::render_agent_auth_card(
        detail,
        local,
        locale,
        theme,
        bridge.clone(),
    ));

    if detail.supports_model_providers {
        stage = stage.child(sources::render_agent_sources_card(
            detail,
            confirm_modal,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    if !detail.tools.is_empty() {
        stage = stage.child(render_agent_builtin_tools_section(
            detail, locale, theme, bridge,
        ));
    }

    wrap_detail_with_bar(bar, stage)
}

fn agent_detail_header_actions(
    detail: &SelectedAgentDetailView,
    global_busy: bool,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> Vec<AnyElement> {
    let disabled = global_busy || detail.mutating;
    let mut actions: Vec<AnyElement> = Vec::new();

    if !detail.added {
        let b = bridge.clone();
        let id = detail.id.clone();
        actions.push(accent_cta_btn(
            locale.tr("Add Agent", "添加 Agent", "新增 Agent"),
            Some(icons::plus()),
            disabled,
            30.0,
            theme,
            move || {
                b.send(ManagementCommand::SetAgentAdded {
                    agent_id: id.clone(),
                    added: true,
                });
            },
        ));
    } else if detail.show_install_prompt {
        let b = bridge.clone();
        let id = detail.id.clone();
        actions.push(accent_cta_btn(
            locale.tr("Install", "安装", "安裝"),
            None,
            disabled,
            30.0,
            theme,
            move || {
                b.send(ManagementCommand::ProbeAgent {
                    agent_id: id.clone(),
                });
            },
        ));
    } else {
        let b = bridge;
        let id = detail.id.clone();
        let next = !detail.enabled;
        actions.push(
            view()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    text(if detail.enabled {
                        locale.tr("Enabled", "已启用", "已啟用")
                    } else {
                        locale.tr("Disabled", "已停用", "已停用")
                    })
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if detail.enabled {
                        theme.fg_secondary
                    } else {
                        theme.fg_muted
                    }),
                )
                .child(toggle_switch(detail.enabled, disabled, theme, move || {
                    b.send(ManagementCommand::ToggleAgentEnabled {
                        agent_id: id.clone(),
                        enabled: next,
                    });
                }))
                .into_element(),
        );
    }

    if detail.is_custom {
        let id = detail.id.clone();
        let name = detail.label.clone();
        actions.push(danger_btn(
            locale.tr("Delete", "删除", "刪除"),
            Some(icons::trash()),
            false,
            disabled,
            28.0,
            theme,
            move || {
                confirm_modal.set(Some(ConfirmModalState::DeleteCustomAgent {
                    id: id.clone(),
                    name: name.clone(),
                }));
            },
        ));
    }

    actions
}

fn render_agent_identity_hero(
    detail: &SelectedAgentDetailView,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let origin = if detail.is_custom {
        locale.tr("Custom ACP Agent", "自定义 ACP Agent", "自訂 ACP Agent")
    } else if detail.managed {
        locale.tr("Vibex-managed ACP", "Vibex 托管 ACP", "Vibex 託管 ACP")
    } else {
        locale.tr("Local CLI Agent", "本地 CLI Agent", "本機 CLI Agent")
    };

    let update_suppressed = detail.install.can_configure_update_policy
        && detail
            .install
            .latest_version
            .as_deref()
            .is_some_and(|latest| {
                detail.install.update_policy.ignored_version.as_deref() == Some(latest)
            });
    let title_badge = (detail.install.managed
        && detail.install.can_configure_update_policy
        && detail.install.update_policy.pinned)
        .then(|| {
            status_badge(
                locale.tr("Pinned", "已固定版本", "已固定版本"),
                theme.warning,
            )
            .into_element()
        })
        .or_else(|| {
            (detail.install.managed_status == AgentManagedInstallStatus::UpdateAvailable
                && !update_suppressed)
                .then(|| {
                    let label = match detail
                        .install
                        .latest_version
                        .as_deref()
                        .filter(|v| !v.is_empty() && v.len() <= 14)
                    {
                        Some(ver) => locale.tr_fmt(
                            "Update v{ver}",
                            "可更新 v{ver}",
                            "可更新 v{ver}",
                            &[("ver", ver.to_string())],
                        ),
                        None => locale
                            .tr("Update available", "可更新", "可更新")
                            .to_string(),
                    };
                    status_badge(label, theme.success).into_element()
                })
        })
        .or_else(|| {
            detail.is_custom.then(|| {
                muted_pill(locale.tr("Custom", "自定义", "自訂"), false, theme).into_element()
            })
        });

    let runtime_fact = match detail.install.current_version.as_deref() {
        Some(ver) if detail.managed => format!("{} v{ver}", locale.tr("Managed", "托管", "託管")),
        Some(ver) => format!("CLI v{ver}"),
        None if detail.is_custom => locale
            .tr("Custom ACP", "自定义 ACP", "自訂 ACP")
            .to_string(),
        None if detail.managed => locale
            .tr("Managed", "托管运行时", "託管執行階段")
            .to_string(),
        None => locale.tr("Local CLI", "本地 CLI", "本機 CLI").to_string(),
    };

    let sources_fact = if detail.supports_model_providers {
        locale.tr_fmt(
            "{p} providers · {r} routes",
            "{p} 个配置 · {r} 个路由组",
            "{p} 個設定 · {r} 個路由組",
            &[
                ("p", detail.provider_profiles.len().to_string()),
                ("r", detail.route_groups.len().to_string()),
            ],
        )
    } else {
        locale
            .tr("Built-in models", "内置模型", "內建模型")
            .to_string()
    };

    let status_tone = if detail.enabled && detail.added {
        theme.success
    } else if detail.added {
        theme.warning
    } else {
        theme.fg_muted
    };

    let specs = vec![
        DetailSpecItem::custom(
            locale.tr("Status", "运行状态", "執行狀態"),
            status_pill(detail.status_label.clone(), status_tone, true, theme),
        ),
        DetailSpecItem::text(
            locale.tr("Runtime", "运行时", "執行階段"),
            runtime_fact,
            false,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("Credentials", "原生凭证", "原生憑證"),
            if detail.auth.status_label.is_empty() {
                "—".to_string()
            } else {
                detail.auth.status_label.clone()
            },
            false,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("Model sources", "模型来源", "模型來源"),
            sources_fact,
            false,
            theme,
        ),
    ];

    let header_actions =
        install::render_agent_install_actions(detail, confirm_modal, locale, theme, bridge.clone());

    let footer_extra = (!detail.installation_pending && install::has_agent_install_footer(detail))
        .then(|| install::render_agent_install_card(detail, confirm_modal, locale, theme, bridge));

    let icon = brand_mark_slot(&detail.id, false, 48.0, 26.0, theme).into_element();
    detail_identity_plate_with_extras(
        icon,
        detail.label.clone(),
        title_badge,
        Some(origin.to_string()),
        detail.description.clone(),
        specs,
        header_actions,
        footer_extra,
        theme,
    )
}

fn render_agent_builtin_tools_section(
    detail: &SelectedAgentDetailView,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let mut rows: Vec<AnyElement> = Vec::with_capacity(detail.tools.len());

    for tool in &detail.tools {
        let (icon_src, label) = match tool.tool {
            AgentBuiltinTool::Browser => {
                (icons::globe(), locale.tr("Web Browser", "浏览器", "瀏覽器"))
            }
            AgentBuiltinTool::Computer => (
                icons::monitor(),
                locale.tr("Computer Use", "桌面操控", "桌面操控"),
            ),
            AgentBuiltinTool::Phone => (
                icons::smartphone(),
                locale.tr("Phone Screen", "手机投屏", "手機投屏"),
            ),
        };
        let active = detail.enabled && tool.enabled;
        let aid = detail.id.clone();
        let tool_kind = tool.tool;
        let next_enabled = !tool.enabled;
        let action = tool.action;
        let b_tool = bridge.clone();
        let disabled =
            !detail.enabled || detail.mutating || matches!(action, AgentBuiltinToolAction::None);

        let control: AnyElement = match action {
            AgentBuiltinToolAction::OpenComputerSettings => secondary_btn(
                locale.tr("Setup", "去配置", "去設定"),
                None,
                !detail.enabled || detail.mutating,
                false,
                26.0,
                theme,
                move || {
                    b_tool.send(ManagementCommand::OpenComputerSettings);
                },
            ),
            _ => toggle_switch(active, disabled, theme, move || {
                b_tool.send(ManagementCommand::ToggleAgentBuiltinTool {
                    agent_id: aid.clone(),
                    tool: tool_kind,
                    enabled: next_enabled,
                });
            }),
        };

        rows.push(
            view()
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            view()
                                .size(px(28.0))
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .child(svg(icon_src).size(px(20.0)).text_color(if active {
                                    theme.info
                                } else {
                                    theme.fg_muted
                                })),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(label)
                                        .w_full()
                                        .min_w(px(0.0))
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(tool.tooltip.clone())
                                        .w_full()
                                        .min_w(px(0.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        ),
                )
                .child(view().flex_shrink_0().child(control))
                .into_element(),
        );
    }

    view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(section_heading(
            locale.tr("Built-in tools", "内置能力", "內建能力"),
            None,
            None,
            None,
            theme,
        ))
        .child(grouped_list_card(rows, 60.0, theme))
        .into_element()
}

fn render_install_loading_card(
    detail: &SelectedAgentDetailView,
    local: AgentsLocalState,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let title = detail.installation_pending_title.clone();
    let fallback_subtitle = detail.installation_pending_subtitle.clone();
    let progress = detail.install_progress.clone();
    let version_transition = match (
        detail.install.current_version.as_deref(),
        detail.install.latest_version.as_deref(),
    ) {
        (Some(cur), Some(latest)) if cur != latest => Some(format!("v{cur} → v{latest}")),
        (None, Some(latest)) => Some(format!("v{latest}")),
        _ => None,
    };

    let stages = [
        locale.tr("Resolving release", "解析版本", "解析版本"),
        locale.tr("Downloading package", "下载安装包", "下載安裝包"),
        locale.tr("Extracting & verifying", "解压与校验", "解壓與校驗"),
        locale.tr("Probing runtime", "探测运行时", "探測執行階段"),
    ];

    let initial_now_ms = local.install_clock_ms.get_untracked();
    let display = present_agent_install_progress(
        progress.as_ref(),
        &fallback_subtitle,
        initial_now_ms,
        locale,
    );

    let mut title_row = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            text(title)
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );
    if let Some(ver) = version_transition.as_ref() {
        title_row = title_row.child(muted_pill(ver.clone(), true, theme));
    }

    let progress_for_clock = progress.clone();
    let fallback_for_clock = fallback_subtitle;
    let secondary_readout = dynamic(move || {
        let now_ms = local.install_clock_ms.get();
        let live = present_agent_install_progress(
            progress_for_clock.as_ref(),
            &fallback_for_clock,
            now_ms,
            locale,
        );
        text(live.secondary_label)
            .text_size(px(11.0))
            .tabular_nums()
            .text_color(theme.fg_muted)
            .into_element()
    });

    let header = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    view()
                        .size(px(28.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(svg(icons::download()).size(px(20.0)).text_color(theme.info)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(3.0))
                        .child(title_row)
                        .child(
                            text(display.subtitle.clone())
                                .w_full()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .flex_col()
                .items_end()
                .gap(px(1.0))
                .child(
                    text(display.primary_label.clone())
                        .text_size(if display.percent.is_some() {
                            px(14.5)
                        } else {
                            px(12.5)
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .tabular_nums()
                        .text_color(theme.info),
                )
                .child(secondary_readout),
        );

    let is_determinate = display.percent.is_some();
    let bar_layer = dynamic(move || {
        let track_w = local.install_track_width.get().max(120.0);
        if is_determinate {
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .h(px(6.0))
                .w(px(track_w))
                .rounded_full()
                .bg(theme.info)
                .bind_translate_x(&local.install_fill_translate_x)
                .into_element()
        } else if reduce_motion() {
            let seg_w = indeterminate_bar_segment_width(track_w);
            let left = ((track_w - seg_w) * 0.5).max(0.0);
            view()
                .absolute()
                .top(px(0.0))
                .left(px(left))
                .h(px(6.0))
                .w(px(seg_w))
                .rounded_full()
                .bg(theme.info)
                .opacity(0.6)
                .into_element()
        } else {
            let seg_w = indeterminate_bar_segment_width(track_w);
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .h(px(6.0))
                .w(px(seg_w))
                .rounded_full()
                .bg(theme.info)
                .bind_motion(&local.install_indeterminate_motion)
                .into_element()
        }
    });

    let progress_track = view()
        .relative()
        .w_full()
        .h(px(6.0))
        .rounded_full()
        .bg(theme.pill_track)
        .overflow_hidden()
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            if w.is_finite()
                && w > 0.0
                && (local.install_track_width.get_untracked() - w).abs() >= 2.0
            {
                local.sync_install_bar_for_track_width(w);
            }
        })
        .child(bar_layer);

    let mut steps_row = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_x(px(18.0))
        .gap_y(px(6.0));

    for (idx, stage_label) in stages.iter().enumerate() {
        let done = idx < display.active_stage;
        let active = idx == display.active_stage;
        let indicator: AnyElement = if done {
            svg(icons::check())
                .size(px(12.0))
                .text_color(theme.success)
                .flex_shrink_0()
                .into_element()
        } else {
            view()
                .size(px(6.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(if active {
                    theme.info
                } else {
                    theme.divider_border
                })
                .into_element()
        };
        steps_row = steps_row.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(indicator)
                .child(
                    text(*stage_label)
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active {
                            theme.fg
                        } else if done {
                            theme.fg_secondary
                        } else {
                            theme.fg_muted
                        }),
                ),
        );
    }

    tonal_card(theme)
        .p(px(18.0))
        .gap(px(13.0))
        .child(header)
        .child(progress_track)
        .child(steps_row)
        .into_element()
}

fn render_agents_grid_skeleton(columns: usize, theme: NshTheme) -> AnyElement {
    let cards: Vec<AnyElement> = (0..6)
        .map(|_| {
            workbench_card(theme)
                .p(px(17.0))
                .gap(px(14.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(skeleton_bar(Some(24.0), 24.0, theme))
                        .child(skeleton_bar(Some(140.0), 14.0, theme)),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(skeleton_bar(Some(120.0), 11.0, theme))
                        .child(skeleton_bar(Some(36.0), 20.0, theme)),
                )
                .into_element()
        })
        .collect();
    card_grid(cards, columns, 16.0).into_element()
}

fn render_agent_detail_skeleton(theme: NshTheme) -> AnyElement {
    let mut col = view().w_full().flex_col().gap(px(14.0));
    for _ in 0..3 {
        col = col.child(
            tonal_card(theme)
                .p(px(16.0))
                .gap(px(10.0))
                .child(skeleton_bar(Some(180.0), 14.0, theme))
                .child(
                    tonal_tile(theme)
                        .p(px(12.0))
                        .gap(px(8.0))
                        .child(skeleton_bar(Some(260.0), 12.0, theme))
                        .child(skeleton_bar(Some(160.0), 10.0, theme)),
                ),
        );
    }
    col.into_element()
}

fn wrap_detail_with_bar(bar: View, content: View) -> AnyElement {
    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .child(bind_card_grid_reveal_slot(bar, 0))
        .child(scroll().flex_1().min_h(px(0.0)).child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            bind_card_grid_reveal_slot(content, 1),
        )))
        .into_element()
}
