//! Native Shell (`nsh` + `vibex-nsh-ui`) full-window first-launch onboarding
//! experience for Vibex Desktop (`OnboardingNshRoot`).
//!
//! Renders an architectural split-stage setup wizard covering:
//! 1. **Welcome** — Vibex identity, 4-surface live preview (`Workbench`,
//!    `Bot Space`, `Mobile`, `TUI`), interactive pillar cards, 60+ Agent
//!    ecosystem marquee, and live 10-language switcher.
//! 2. **Appearance** — Visual Light / Dark / System mode cards, 36-theme
//!    palette studio with opposite-mode picker, window close behavior, and
//!    sidebar frosted-glass toggle with real-time workbench preview.
//! 3. **Agents** — Local CLI detection, one-click managed installs with live
//!    progress bar, searchable 60+ Agent catalog, inline NSH Network Proxy
//!    modal, and Shared Providers / Model Gateway introduction.
//! 4. **Capabilities** — Opt-in modern Vibex superpowers (`Bot Space`,
//!    `Computer Use`, `Voice Input`, `Parallel Git Worktrees`) paired with
//!    live interactive visual previews.
//! 5. **Launchpad** — Optional project folder, local CLI history import,
//!    starting surface selector, E2EE mobile pairing toggle, and clickable
//!    jump-back configuration summary.

pub mod showcases;
pub mod steps;
pub mod wiring;

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec},
    canvas::CanvasGradient,
    element::{ImageSrc, overlay},
    geometry::{Point, Points},
    overlay::{Align, Placement},
    prelude::*,
};
use vibex_bot_ui::avatar::{AvatarLiveClock, use_avatar_clock};
use vibex_core::{BotAvatar, BotAvatarColor, BotAvatarKind};
use vibex_desktop_model::{
    CloseBehavior, DEFAULT_NETWORK_PROXY_BYPASS, LocaleMode, NetworkProxyMode, NetworkProxyUiState,
    RightWorkbenchStyle, SidebarLayoutStyle, ThemeMode as ModelThemeMode, WorkspaceSurfaceStyle,
};
use vibex_nsh_ui::{
    NshBridge, NshLocale, NshTheme, NshThemePalette, NshUiAppearance, SegmentItem, ThemeRgba,
    apply_ui_font, ghost_btn, icon_btn, icons, mix_hsla, modal_card_motion_spec,
    modal_scrim_motion_spec, play_motion_from_start, popover_enter_motion_spec, primary_btn,
    segmented_control, text_field, to_hsla, use_bridge_snapshot, with_alpha,
};
use vibex_ui::bot_avatar::gallery_preset_by_id;

use crate::app::TITLE_BAR_HEIGHT;
use crate::onboarding::{self, OnboardingAgentStatus, WelcomeShowcaseSurface};

const SPLIT_STAGE_BREAKPOINT: f32 = 920.0;
const STAGE_SPLIT_MAX_WIDTH: f32 = 1120.0;
const STAGE_COMPACT_MAX_WIDTH: f32 = 760.0;
const STAGE_MAX_HEIGHT: f32 = 684.0;
const STAGE_MIN_HEIGHT: f32 = 340.0;

/// Which UI engine renders the desktop onboarding takeover.
///
/// Defaults to the classic GPUI onboarding flow; both renderers remain
/// available side by side from `Settings -> General -> Setup guide` for
/// direct comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnboardingRenderer {
    Nsh,
    #[default]
    Gpui,
}

/// Five-step flow for the NSH onboarding experience.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[repr(u8)]
pub enum OnboardingNshStep {
    #[default]
    Welcome = 0,
    Appearance = 1,
    Agents = 2,
    Capabilities = 3,
    Launchpad = 4,
}

impl OnboardingNshStep {
    pub const ALL: [Self; 5] = [
        Self::Welcome,
        Self::Appearance,
        Self::Agents,
        Self::Capabilities,
        Self::Launchpad,
    ];

    pub const fn index(self) -> u8 {
        self as u8
    }

    pub const fn from_index(index: u8) -> Self {
        match index {
            0 => Self::Welcome,
            1 => Self::Appearance,
            2 => Self::Agents,
            3 => Self::Capabilities,
            _ => Self::Launchpad,
        }
    }

    pub const fn from_legacy_step(step: onboarding::OnboardingStep) -> Self {
        match step {
            onboarding::OnboardingStep::Welcome => Self::Welcome,
            onboarding::OnboardingStep::Appearance => Self::Appearance,
            onboarding::OnboardingStep::Agents => Self::Agents,
            onboarding::OnboardingStep::Workspace => Self::Launchpad,
        }
    }

    pub const fn to_legacy_step(self) -> onboarding::OnboardingStep {
        match self {
            Self::Welcome => onboarding::OnboardingStep::Welcome,
            Self::Appearance => onboarding::OnboardingStep::Appearance,
            Self::Agents | Self::Capabilities => onboarding::OnboardingStep::Agents,
            Self::Launchpad => onboarding::OnboardingStep::Workspace,
        }
    }

    pub const fn previous(self) -> Option<Self> {
        match self {
            Self::Welcome => None,
            Self::Appearance => Some(Self::Welcome),
            Self::Agents => Some(Self::Appearance),
            Self::Capabilities => Some(Self::Agents),
            Self::Launchpad => Some(Self::Capabilities),
        }
    }

    pub const fn next(self) -> Option<Self> {
        match self {
            Self::Welcome => Some(Self::Appearance),
            Self::Appearance => Some(Self::Agents),
            Self::Agents => Some(Self::Capabilities),
            Self::Capabilities => Some(Self::Launchpad),
            Self::Launchpad => None,
        }
    }

    pub fn short_label(self, locale: NshLocale) -> &'static str {
        match self {
            Self::Welcome => locale.tr("Welcome", "欢迎", "歡迎"),
            Self::Appearance => locale.tr("Appearance", "外观", "外觀"),
            Self::Agents => locale.tr("Agents", "Agents", "Agents"),
            Self::Capabilities => locale.tr("Capabilities", "能力", "能力"),
            Self::Launchpad => locale.tr("Launch", "启程", "啟程"),
        }
    }
}

/// Interactive showcase tab displayed on Step 1 (Welcome).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WelcomeShowcaseTab {
    #[default]
    Workbench,
    BotSpace,
    Mobile,
    Tui,
}

impl WelcomeShowcaseTab {
    pub const ALL: [Self; 4] = [Self::Workbench, Self::BotSpace, Self::Mobile, Self::Tui];

    pub const fn index(self) -> usize {
        match self {
            Self::Workbench => 0,
            Self::BotSpace => 1,
            Self::Mobile => 2,
            Self::Tui => 3,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::BotSpace,
            2 => Self::Mobile,
            3 => Self::Tui,
            _ => Self::Workbench,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Workbench => Self::BotSpace,
            Self::BotSpace => Self::Mobile,
            Self::Mobile => Self::Tui,
            Self::Tui => Self::Workbench,
        }
    }

    pub const fn from_legacy(surface: WelcomeShowcaseSurface) -> Self {
        match surface {
            WelcomeShowcaseSurface::Desktop => Self::Workbench,
            WelcomeShowcaseSurface::Mobile => Self::Mobile,
            WelcomeShowcaseSurface::Tui => Self::Tui,
        }
    }

    pub const fn to_legacy(self) -> WelcomeShowcaseSurface {
        match self {
            Self::Workbench | Self::BotSpace => WelcomeShowcaseSurface::Desktop,
            Self::Mobile => WelcomeShowcaseSurface::Mobile,
            Self::Tui => WelcomeShowcaseSurface::Tui,
        }
    }

    pub fn label(self, locale: NshLocale) -> &'static str {
        match self {
            Self::Workbench => locale.tr("Workbench", "工作台", "工作台"),
            Self::BotSpace => locale.tr("Vibex Bot", "Vibex Bot", "Vibex Bot"),
            Self::Mobile => locale.tr("Mobile", "移动端", "行動端"),
            Self::Tui => locale.tr("TUI", "TUI", "TUI"),
        }
    }

    pub fn headline(self, locale: NshLocale) -> &'static str {
        match self {
            Self::Workbench => locale.tr(
                "Native multi-agent workbench",
                "原生多 Agent 编程工作台",
                "原生多 Agent 程式工作台",
            ),
            Self::BotSpace => locale.tr(
                "3D AI companions & Bot Space",
                "立体 3D AI 伙伴与专属空间",
                "立體 3D AI 夥伴與專屬空間",
            ),
            Self::Mobile => locale.tr(
                "Stay in control anywhere",
                "随时随地掌控会话",
                "隨時隨地掌控會話與審批",
            ),
            Self::Tui => locale.tr(
                "Keyboard-first terminal flow",
                "全键盘终端与远端体验",
                "全鍵盤終端與遠端體驗",
            ),
        }
    }

    pub const fn platform_badge(self) -> &'static str {
        match self {
            Self::Workbench => "macOS · Win · Linux",
            Self::BotSpace => "3D · Memory · Workers",
            Self::Mobile => "iOS · Android · E2EE",
            Self::Tui => "CLI · SSH · Loopback",
        }
    }

    pub fn summary(self, locale: NshLocale) -> &'static str {
        match self {
            Self::Workbench => locale.tr(
                "GPU-accelerated workspace pairing 60+ coding Agents with inline Git diffs, parallel worktrees, and built-in terminal.",
                "原生 GPU 加速界面，一屏聚合 60+ 编程 Agent、Git 变更、Worktree 并行分支与内置终端。",
                "原生 GPU 加速介面，一屏整合 60+ 程式 Agent、Git 變更、Worktree 並行分支與內建終端機。",
            ),
            Self::BotSpace => locale.tr(
                "Adopt expressive 3D Bot companions with persistent memory—chat naturally to delegate coding workers, run group rooms, routines, Live Stage & Peer Link.",
                "领养拥有立体 3D 形象与长期记忆的专属 AI 伙伴，自然对话即可委派后台编码、多 Bot 群聊协作、定时例程与跨端互联。",
                "領養擁有立體 3D 形象與長期記憶的專屬 AI 夥伴，自然對話即可委派背景編碼、多 Bot 群聊協作、定時排程與跨端互聯。",
            ),
            Self::Mobile => locale.tr(
                "Scan to pair over E2E encryption, follow live turns, approve tool calls, or give Agents a virtual phone screen.",
                "扫码端到端加密直连电脑，外出也能实时跟进对话、审批工具调用或开启虚拟手机屏幕。",
                "掃碼端對端加密直連電腦，外出也能即時跟進對話、核准工具呼叫或開啟虛擬手機螢幕。",
            ),
            Self::Tui => locale.tr(
                "Instant borderless terminal transcript with full keyboard navigation for local shells, SSH hosts, and WSL.",
                "轻量无边界终端对话流与全套快捷键，本地 Shell、SSH 远端主机与 WSL 均能顺手操控。",
                "輕量無邊界終端對話流與全套快捷鍵，本機 Shell、SSH 遠端主機與 WSL 皆能順手操控。",
            ),
        }
    }

    pub fn icon(self) -> ImageSrc {
        match self {
            Self::Workbench => icons::monitor(),
            Self::BotSpace => icons::bot(),
            Self::Mobile => icons::smartphone(),
            Self::Tui => icons::square_terminal(),
        }
    }
}

/// Interactive capability showcase selector on Step 4 (Capabilities).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnboardingCapabilityId {
    #[default]
    BotSpace,
    ComputerUse,
    VoiceInput,
    Worktrees,
}

impl OnboardingCapabilityId {
    pub const ALL: [Self; 4] = [
        Self::BotSpace,
        Self::ComputerUse,
        Self::VoiceInput,
        Self::Worktrees,
    ];
}

/// Destination opened immediately after finishing onboarding on Step 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnboardingLaunchTarget {
    #[default]
    Workbench,
    BotSpace,
    ConfigCenter,
}

impl OnboardingLaunchTarget {
    pub const ALL: [Self; 3] = [Self::Workbench, Self::BotSpace, Self::ConfigCenter];

    pub const fn index(self) -> usize {
        match self {
            Self::Workbench => 0,
            Self::BotSpace => 1,
            Self::ConfigCenter => 2,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::BotSpace,
            2 => Self::ConfigCenter,
            _ => Self::Workbench,
        }
    }

    pub fn label(self, locale: NshLocale) -> &'static str {
        match self {
            Self::Workbench => locale.tr("Projects", "项目工作台", "專案工作台"),
            Self::BotSpace => locale.tr("Bot Space", "Bot 空间", "Bot 空間"),
            Self::ConfigCenter => locale.tr("Providers & Plugins", "供应商与插件", "供應商與外掛"),
        }
    }
}

/// Authentic palette token swatch snapshot used for rendering live theme tiles
/// and miniature themed studios inside NSH without raw hex literals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingThemeSwatch {
    pub id: String,
    pub name: String,
    pub background: ThemeRgba,
    pub sidebar: ThemeRgba,
    pub sidebar_accent: ThemeRgba,
    pub sidebar_primary: ThemeRgba,
    pub card: ThemeRgba,
    pub composer_surface: ThemeRgba,
    pub muted: ThemeRgba,
    pub border: ThemeRgba,
    pub primary: ThemeRgba,
    pub primary_fg: ThemeRgba,
    pub fg: ThemeRgba,
    pub muted_fg: ThemeRgba,
}

impl Default for OnboardingThemeSwatch {
    fn default() -> Self {
        let p = NshThemePalette::default_for_mode(false);
        Self {
            id: "default".to_string(),
            name: "Default".to_string(),
            background: p.canvas_bg,
            sidebar: p.sidebar_bg,
            sidebar_accent: p.surface_subtle,
            sidebar_primary: p.primary,
            card: p.surface_card,
            composer_surface: p.input_bg,
            muted: p.surface_subtle,
            border: ThemeRgba::from_rgba8(p.fg.r(), p.fg.g(), p.fg.b(), 26),
            primary: p.primary,
            primary_fg: p.primary_fg,
            fg: p.fg,
            muted_fg: p.fg_muted,
        }
    }
}

/// Projected Agent row rendered in Step 3 (Agents).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingAgentRowSnapshot {
    pub id: String,
    pub label: String,
    pub installed_version: Option<String>,
    pub status: OnboardingAgentStatus,
    pub is_primary: bool,
    pub can_local_install: bool,
    pub progress_stage: Option<String>,
    pub progress_percent: Option<u8>,
    pub error: Option<String>,
    pub install_url: Option<String>,
}

/// One scanned local CLI history folder on Step 5 (Launchpad).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingHistoryFolderSnapshot {
    pub workspace_root: String,
    pub display_name: String,
    pub new_count: usize,
    pub selected: bool,
}

/// Background local CLI history scan projection for Step 5.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OnboardingHistorySnapshot {
    #[default]
    Hidden,
    Scanning,
    Ready {
        total_new: usize,
        selected_sessions: usize,
        folders: Vec<OnboardingHistoryFolderSnapshot>,
    },
}

/// Immutable snapshot pushed from the desktop GPUI workbench into
/// [`OnboardingNshRoot`].
#[derive(Debug, Clone, PartialEq)]
pub struct OnboardingNshSnapshot {
    pub revision: u64,
    pub locale: NshLocale,
    pub locale_mode: LocaleMode,
    pub palette: NshThemePalette,
    pub appearance: NshUiAppearance,
    pub version: String,
    pub viewport_width_px: u32,
    pub viewport_height_px: u32,
    pub title_bar_height_px: u32,
    pub step: OnboardingNshStep,
    pub reentry: bool,
    pub welcome_tab: WelcomeShowcaseTab,

    // Step 2: Appearance & Window
    pub theme_mode: ModelThemeMode,
    pub active_light_swatch: OnboardingThemeSwatch,
    pub active_dark_swatch: OnboardingThemeSwatch,
    pub active_palette: OnboardingThemeSwatch,
    pub opposite_palette: OnboardingThemeSwatch,
    pub active_palettes: Vec<OnboardingThemeSwatch>,
    pub opposite_palettes: Vec<OnboardingThemeSwatch>,
    pub close_behavior: CloseBehavior,
    pub sidebar_frosted_glass: bool,
    pub surface_style: WorkspaceSurfaceStyle,
    pub sidebar_layout_style: SidebarLayoutStyle,
    pub right_workbench_style: RightWorkbenchStyle,

    // Step 3: Agents & Proxy
    pub is_local_authority: bool,
    pub refreshing_agents: bool,
    pub agents: Vec<OnboardingAgentRowSnapshot>,
    pub ready_agent_count: usize,
    pub total_agent_count: usize,
    pub network_proxy: NetworkProxyUiState,

    // Step 4: Capabilities
    pub bot_space_enabled: bool,
    pub computer_use_enabled: bool,
    pub speech_enabled: bool,
    pub worktree_default_enabled: bool,

    // Step 5: Launchpad
    pub selected_workspace_path: Option<String>,
    pub selected_workspace_name: Option<String>,
    pub history: OnboardingHistorySnapshot,
    pub open_pairing_after_finish: bool,
    pub launch_target: OnboardingLaunchTarget,
}

impl Default for OnboardingNshSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            locale: NshLocale::En,
            locale_mode: LocaleMode::System,
            palette: NshThemePalette::default_for_mode(false),
            appearance: NshUiAppearance::default(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            viewport_width_px: 1200,
            viewport_height_px: 780,
            title_bar_height_px: TITLE_BAR_HEIGHT as u32,
            step: OnboardingNshStep::Welcome,
            reentry: false,
            welcome_tab: WelcomeShowcaseTab::Workbench,
            theme_mode: ModelThemeMode::System,
            active_light_swatch: OnboardingThemeSwatch::default(),
            active_dark_swatch: OnboardingThemeSwatch::default(),
            active_palette: OnboardingThemeSwatch::default(),
            opposite_palette: OnboardingThemeSwatch::default(),
            active_palettes: Vec::new(),
            opposite_palettes: Vec::new(),
            close_behavior: CloseBehavior::RunInBackground,
            sidebar_frosted_glass: false,
            surface_style: WorkspaceSurfaceStyle::default(),
            sidebar_layout_style: SidebarLayoutStyle::default(),
            right_workbench_style: RightWorkbenchStyle::default(),
            is_local_authority: true,
            refreshing_agents: false,
            agents: Vec::new(),
            ready_agent_count: 0,
            total_agent_count: 0,
            network_proxy: NetworkProxyUiState::default(),
            bot_space_enabled: true,
            computer_use_enabled: false,
            speech_enabled: false,
            worktree_default_enabled: false,
            selected_workspace_path: None,
            selected_workspace_name: None,
            history: OnboardingHistorySnapshot::Hidden,
            open_pairing_after_finish: false,
            launch_target: OnboardingLaunchTarget::Workbench,
        }
    }
}

/// Strongly-typed commands emitted from [`OnboardingNshRoot`] back to the
/// desktop GPUI workbench host.
#[derive(Debug, Clone)]
pub enum OnboardingNshCommand {
    SetStep(OnboardingNshStep),
    Dismiss,
    Complete {
        launch_target: OnboardingLaunchTarget,
    },
    SetLocale(LocaleMode),
    SetThemeMode(ModelThemeMode),
    SetThemeVariant {
        is_dark: bool,
        theme_id: String,
    },
    SetCloseBehavior(CloseBehavior),
    SetSidebarFrostedGlass(bool),
    SetWorkspaceSurfaceStyle(WorkspaceSurfaceStyle),
    SetSidebarLayoutStyle(SidebarLayoutStyle),
    SetRightWorkbenchStyle(RightWorkbenchStyle),
    RefreshAgents,
    InstallManagedAgent(String),
    ConfigureAgent(String),
    OpenExternalUrl(String),
    ApplyNetworkProxy(NetworkProxyUiState),
    SetBotSpaceEnabled(bool),
    SetComputerUseEnabled(bool),
    SetSpeechEnabled(bool),
    SetWorktreeDefault(bool),
    ChooseWorkspaceFolder,
    ClearWorkspaceFolder,
    ToggleHistoryFolder(String),
    OpenHistoryReviewDialog,
    SetOpenPairingAfterFinish(bool),
    SetLaunchTarget(OnboardingLaunchTarget),
    SelectWelcomeTab(WelcomeShowcaseTab),
    HoverWelcomeTab {
        tab: WelcomeShowcaseTab,
        hovered: bool,
    },
}

pub type OnboardingNshBridge = NshBridge<Arc<OnboardingNshSnapshot>, OnboardingNshCommand>;

/// Local ephemeral NSH signals owned by [`OnboardingNshRoot`] so transient UI
/// states (popovers, searches, proxy draft, selected capability preview) never
/// round-trip through GPUI.
#[derive(Clone, Copy)]
pub(crate) struct OnboardingUiSignals {
    pub open_dropdown: Signal<Option<String>>,
    pub dropdown_search: Signal<String>,
    pub show_all_palettes: Signal<bool>,
    pub palette_search: Signal<String>,
    pub show_all_agents: Signal<bool>,
    pub agent_search: Signal<String>,
    pub showcase_open: Signal<bool>,
    pub selected_capability: Signal<OnboardingCapabilityId>,
    pub bot_showcase_preset: Signal<usize>,
    pub proxy_modal_open: Signal<bool>,
    pub proxy_mode_draft: Signal<NetworkProxyMode>,
    pub proxy_url_draft: Signal<String>,
    pub proxy_bypass_draft: Signal<String>,
    pub proxy_error: Signal<Option<String>>,
}

impl OnboardingUiSignals {
    fn new() -> Self {
        Self {
            open_dropdown: signal(None),
            dropdown_search: signal(String::new()),
            show_all_palettes: signal(false),
            palette_search: signal(String::new()),
            show_all_agents: signal(false),
            agent_search: signal(String::new()),
            showcase_open: signal(false),
            selected_capability: signal(OnboardingCapabilityId::BotSpace),
            bot_showcase_preset: signal(0),
            proxy_modal_open: signal(false),
            proxy_mode_draft: signal(NetworkProxyMode::System),
            proxy_url_draft: signal(String::new()),
            proxy_bypass_draft: signal(DEFAULT_NETWORK_PROXY_BYPASS.to_string()),
            proxy_error: signal(None),
        }
    }

    pub fn open_proxy_modal(&self, current: &NetworkProxyUiState) {
        self.proxy_mode_draft.set(current.mode);
        self.proxy_url_draft
            .set(current.proxy_url.clone().unwrap_or_default());
        let bypass = if current.bypass.trim().is_empty() {
            DEFAULT_NETWORK_PROXY_BYPASS.to_string()
        } else {
            current.bypass.clone()
        };
        self.proxy_bypass_draft.set(bypass);
        self.proxy_error.set(None);
        self.open_dropdown.set(None);
        self.proxy_modal_open.set(true);
    }

    pub fn close_popovers(&self) {
        self.open_dropdown.set(None);
        self.dropdown_search.set(String::new());
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NshStageMetrics {
    pub outer_pad_x: f32,
    pub outer_pad_y: f32,
    pub stage_width: f32,
    pub stage_height: f32,
    pub show_step_rail: bool,
    pub step_rail_width: f32,
    pub pane_pad_x: f32,
    pub content_width: f32,
}

impl NshStageMetrics {
    pub fn for_viewport(vw: f32, vh: f32, title_bar_h: f32) -> Self {
        let show_step_rail = vw >= SPLIT_STAGE_BREAKPOINT;
        let outer_pad_x = if vw < 600.0 {
            16.0
        } else if show_step_rail {
            32.0
        } else {
            24.0
        };
        let outer_pad_y = if vh < 700.0 { 14.0 } else { 26.0 };
        let max_w = if show_step_rail {
            STAGE_SPLIT_MAX_WIDTH
        } else {
            STAGE_COMPACT_MAX_WIDTH
        };
        let stage_width = (vw - outer_pad_x * 2.0).clamp(280.0, max_w);
        let avail_h = (vh - title_bar_h - outer_pad_y * 2.0).max(STAGE_MIN_HEIGHT);
        let stage_height = avail_h.min(STAGE_MAX_HEIGHT);
        let step_rail_width = if show_step_rail {
            (stage_width * 0.22).clamp(196.0, 232.0)
        } else {
            0.0
        };
        let pane_pad_x = if vw < 540.0 { 20.0 } else { 34.0 };
        let content_width = (stage_width - step_rail_width - pane_pad_x * 2.0).max(220.0);

        Self {
            outer_pad_x,
            outer_pad_y,
            stage_width,
            stage_height,
            show_step_rail,
            step_rail_width,
            pane_pad_x,
            content_width,
        }
    }
}

fn step_body_transition_spec(forward: bool) -> MotionSpec {
    let start_x = if forward { 16.0 } else { -16.0 };
    MotionSpec::new(KeyframeTiming::new(220.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)))
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateX, [start_x, 0.0])
}

fn showcase_transition_spec(forward: bool) -> MotionSpec {
    let start_y = if forward { 10.0 } else { -10.0 };
    MotionSpec::new(KeyframeTiming::new(240.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)))
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [start_y, 0.0])
}

/// Root Native Shell component for the full-window Vibex Desktop onboarding.
#[component]
pub fn OnboardingNshRoot() -> impl IntoElement {
    let (bridge, snapshot) =
        use_bridge_snapshot::<Arc<OnboardingNshSnapshot>, OnboardingNshCommand>();
    let ui = OnboardingUiSignals::new();
    let avatar_clock = use_avatar_clock();

    // Persistent motion handles so step transitions glide cleanly without
    // replaying on minor state toggles (theme picks, switches, searches).
    let stage_motion = motion().entering(modal_card_motion_spec());
    let body_motion = motion();
    let showcase_motion = motion();
    let last_step = stored(snapshot.get_untracked().step);

    effect(move || {
        let current = snapshot.with(|s| s.step);
        let prev = last_step.with(|slot| {
            let old = *slot;
            *slot = current;
            old
        });
        if current != prev {
            ui.close_popovers();
            let forward = current >= prev;
            play_motion_from_start(&body_motion, step_body_transition_spec(forward));
            play_motion_from_start(&showcase_motion, showcase_transition_spec(forward));
        }
    });

    // Keyboard navigation: Escape / ArrowLeft / ArrowRight / Enter
    let b_esc = bridge.clone();
    on_key("Escape", move |_| {
        if ui.proxy_modal_open.get_untracked() {
            ui.proxy_modal_open.set(false);
        } else if ui.open_dropdown.get_untracked().is_some() {
            ui.close_popovers();
        } else if snapshot.with_untracked(|s| s.reentry) {
            b_esc.send(OnboardingNshCommand::Dismiss);
        }
    });

    let b_left = bridge.clone();
    on_key("ArrowLeft", move |_| {
        if ui.proxy_modal_open.get_untracked() || ui.open_dropdown.get_untracked().is_some() {
            return;
        }
        if let Some(prev) = snapshot.with_untracked(|s| s.step.previous()) {
            b_left.send(OnboardingNshCommand::SetStep(prev));
        }
    });

    let b_right = bridge.clone();
    on_key("ArrowRight", move |_| {
        if ui.proxy_modal_open.get_untracked() || ui.open_dropdown.get_untracked().is_some() {
            return;
        }
        if let Some(next) = snapshot.with_untracked(|s| s.step.next()) {
            b_right.send(OnboardingNshCommand::SetStep(next));
        }
    });

    let b_enter = bridge.clone();
    on_key("Enter", move |_| {
        if ui.proxy_modal_open.get_untracked() || ui.open_dropdown.get_untracked().is_some() {
            return;
        }
        let (step, target) = snapshot.with_untracked(|s| (s.step, s.launch_target));
        if let Some(next) = step.next() {
            b_enter.send(OnboardingNshCommand::SetStep(next));
        } else {
            b_enter.send(OnboardingNshCommand::Complete {
                launch_target: target,
            });
        }
    });

    let b_stage = bridge.clone();
    let b_proxy = bridge;

    let stage_layer = dynamic(move || {
        let snap = snapshot.get();
        let theme = NshTheme::from_palette(snap.palette);
        let metrics = NshStageMetrics::for_viewport(
            snap.viewport_width_px as f32,
            snap.viewport_height_px as f32,
            snap.title_bar_height_px as f32,
        );

        let mat_bg = mix_hsla(
            theme.canvas_bg,
            theme.surface_card,
            if theme.dark { 0.50 } else { 0.72 },
        );

        let backdrop = render_ambient_backdrop(
            snap.viewport_width_px as f32,
            snap.viewport_height_px as f32,
            theme,
        );

        let wizard_stage = render_wizard_stage(
            &snap,
            metrics,
            ui,
            avatar_clock,
            theme,
            stage_motion,
            body_motion,
            showcase_motion,
            b_stage.clone(),
        );

        let root = view()
            .relative()
            .size_full()
            .bg(mat_bg)
            .overflow_hidden()
            .child(backdrop)
            .child(
                view()
                    .relative()
                    .size_full()
                    .pt(px(snap.title_bar_height_px as f32))
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px(px(metrics.outer_pad_x))
                    .py(px(metrics.outer_pad_y))
                    .child(wizard_stage),
            );

        apply_ui_font(root, &snap.appearance).into_element()
    });

    let proxy_layer = dynamic(move || {
        if !ui.proxy_modal_open.get() {
            return view().size(px(0.0)).into_element();
        }
        let snap = snapshot.get();
        let theme = NshTheme::from_palette(snap.palette);
        render_proxy_modal(&snap, ui, theme, b_proxy.clone())
    });

    view()
        .relative()
        .size_full()
        .child(stage_layer)
        .child(proxy_layer)
}

/// Restrained architectural backdrop with a smooth top vertical illumination
/// wash derived directly from `theme.primary` (matching the GPUI onboarding
/// palette — neutral graphite/ivory on default themes, chromatic only on
/// chromatic themes, never forced blue).
fn render_ambient_backdrop(width: f32, height: f32, theme: NshTheme) -> AnyElement {
    let wash_top = primary_wash(theme, 0.065, 0.040);
    let wash_clear = with_alpha(theme.primary, 0.0);

    canvas(move || {
        let mut p = Painter::new();
        let w = width.max(320.0);
        let h = height.max(320.0);
        let grad_h = (h * 0.48).max(180.0);

        let grad = CanvasGradient::linear(point(px(0.0), px(0.0)), point(px(0.0), px(grad_h)))
            .add_color_stop(percentage(0.0), wash_top)
            .add_color_stop(percentage(1.0), wash_clear);

        p = p
            .begin_path()
            .rect(Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(w), px(grad_h)),
            ))
            .fill_style(grad)
            .fill();
        p
    })
    .absolute()
    .inset_0()
    .pointer_events(PointerEvents::None)
    .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_wizard_stage(
    snap: &OnboardingNshSnapshot,
    metrics: NshStageMetrics,
    ui: OnboardingUiSignals,
    avatar_clock: AvatarLiveClock,
    theme: NshTheme,
    stage_motion: Motion,
    body_motion: Motion,
    showcase_motion: Motion,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let preview_available = metrics.show_step_rail && metrics.content_width >= 720.0;
    let show_showcase = preview_available && ui.showcase_open.get();
    let showcase_width = if show_showcase {
        (metrics.content_width * 0.40).clamp(332.0, 404.0)
    } else {
        0.0
    };
    let content_width = metrics.content_width - showcase_width;
    let content_padding = if show_showcase {
        24.0
    } else {
        metrics.pane_pad_x
    };
    let step_rail = render_stepper_header(snap, metrics, theme, bridge.clone());
    let compact_progress = render_compact_progress(snap, theme, bridge.clone());
    let top_bar =
        render_wizard_top_bar(snap, metrics, preview_available, ui, theme, bridge.clone());
    let body_content = match snap.step {
        OnboardingNshStep::Welcome => {
            steps::render_welcome_step(snap, metrics, ui, avatar_clock, theme, bridge.clone())
        }
        OnboardingNshStep::Appearance => {
            steps::render_appearance_step(snap, metrics, ui, theme, bridge.clone())
        }
        OnboardingNshStep::Agents => steps::render_agents_step(snap, ui, theme, bridge.clone()),
        OnboardingNshStep::Capabilities => {
            steps::render_capabilities_step(snap, ui, avatar_clock, theme, bridge.clone())
        }
        OnboardingNshStep::Launchpad => {
            steps::render_launchpad_step(snap, metrics, theme, bridge.clone())
        }
    };
    let footer = render_wizard_footer(snap, theme, bridge.clone());

    let stage_bg = theme.canvas_bg;
    let stage_border = with_alpha(theme.fg, if theme.dark { 0.095 } else { 0.105 });
    let footer_bg = mix_hsla(
        stage_bg,
        theme.surface_card,
        if theme.dark { 0.30 } else { 0.42 },
    );

    let scroll_inner = view()
        .w_full()
        .flex_col()
        .px(px(content_padding))
        .max_w(px(content_width))
        .pt(px(24.0))
        .pb(px(30.0))
        .bind_motion(&body_motion)
        .child(body_content);

    let content_pane = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_col()
        .child(view().w_full().flex_shrink_0().child(top_bar))
        .when(!metrics.show_step_rail, |pane| pane.child(compact_progress))
        .child(
            scroll().w_full().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .flex_row()
                    .justify_center()
                    .child(scroll_inner),
            ),
        )
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(metrics.pane_pad_x))
                .py(px(12.0))
                .bg(footer_bg)
                .border_t_1()
                .border_color(theme.divider_border)
                .child(footer),
        );

    let mut stage = view()
        .relative()
        .w(px(metrics.stage_width))
        .max_w_full()
        .h(px(metrics.stage_height))
        .max_h_full()
        .rounded(px(18.0))
        .bg(stage_bg)
        .border_1()
        .border_color(stage_border)
        .shadow_lg()
        .overflow_hidden()
        .flex_row()
        .bind_motion(&stage_motion);
    if metrics.show_step_rail {
        stage = stage.child(step_rail);
    }
    stage = stage.child(content_pane);
    if show_showcase {
        stage = stage.child(showcases::render_showcase_pane(
            snap,
            showcase_width,
            ui,
            avatar_clock,
            theme,
            showcase_motion,
            bridge,
        ));
    }

    // Whisper-thin top inner specular rim in dark mode for crisp architectural depth.
    if theme.dark {
        stage = stage.child(
            view()
                .absolute()
                .top(px(0.0))
                .left(px(18.0))
                .right(px(18.0))
                .h(px(1.0))
                .bg(with_alpha(theme.fg, 0.07))
                .pointer_events(PointerEvents::None),
        );
    }

    stage.into_element()
}

/// Quiet, persistent step navigation with distinct complete and active states.
fn render_stepper_header(
    snap: &OnboardingNshSnapshot,
    metrics: NshStageMetrics,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let rail = view()
        .w(px(metrics.step_rail_width))
        .h_full()
        .flex_shrink_0()
        .px(px(16.0))
        .py(px(22.0))
        .bg(mix_hsla(
            theme.canvas_bg,
            theme.surface_card,
            if theme.dark { 0.55 } else { 0.72 },
        ))
        .border_r_1()
        .border_color(theme.divider_border)
        .flex_col()
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .pb(px(20.0))
                .child(
                    svg(icons::vibex_mark())
                        .size(px(25.0))
                        .flex_shrink_0()
                        .text_color(theme.fg),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text("Vibex")
                                .text_size(px(18.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr("SETUP GUIDE", "新手引导", "新手引導"))
                                .text_size(px(9.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(
            text(locale.tr("YOUR WORKSPACE", "设置工作区", "設定工作區"))
                .w_full()
                .px(px(10.0))
                .pb(px(8.0))
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        );

    let mut rail = rail.flex_col().gap(px(4.0));
    for candidate in OnboardingNshStep::ALL {
        let is_active = candidate == snap.step;
        let is_done = candidate < snap.step;
        let step_label = candidate.short_label(locale);
        let step_description = match candidate {
            OnboardingNshStep::Welcome => {
                locale.tr("A quick introduction", "快速了解 Vibex", "快速認識 Vibex")
            }
            OnboardingNshStep::Appearance => {
                locale.tr("Theme and layout", "主题与布局", "主題與版面")
            }
            OnboardingNshStep::Agents => {
                locale.tr("Connect your tools", "连接编程 Agent", "連接程式 Agent")
            }
            OnboardingNshStep::Capabilities => locale.tr(
                "Choose what to enable",
                "选择要启用的能力",
                "選擇要啟用的功能",
            ),
            OnboardingNshStep::Launchpad => {
                locale.tr("Pick a starting point", "选择起始工作区", "選擇起始工作區")
            }
        };
        let label_color = if is_active {
            theme.fg
        } else {
            theme.fg_secondary
        };
        let indicator_bg = if is_active {
            theme.primary
        } else if is_done {
            primary_tint(theme.surface_tile, theme, 0.22, 0.12)
        } else {
            theme.surface_tile
        };
        let indicator_fg = if is_active {
            vibex_nsh_ui::contrast_fg(theme.primary)
        } else if is_done {
            theme.primary
        } else {
            theme.fg_muted
        };
        let b_step = bridge.clone();
        let mut item = button()
            .key(format!("onboarding-step-{}", candidate.index()))
            .role(AccessibilityRole::Tab)
            .selected(is_active)
            .on_press(move || b_step.send(OnboardingNshCommand::SetStep(candidate)))
            .w_full()
            .min_w(px(0.0))
            .px(px(8.0))
            .py(px(9.0))
            .rounded(px(9.0))
            .bg(if is_active {
                theme.surface_active
            } else {
                with_alpha(theme.canvas_bg, 0.0)
            })
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |style| {
                if is_active {
                    style
                } else {
                    style.bg(theme.surface_hover)
                }
            })
            .child(
                view()
                    .size(px(25.0))
                    .rounded(px(8.0))
                    .bg(indicator_bg)
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .child(if is_done {
                        svg(icons::check())
                            .size(px(13.0))
                            .text_color(indicator_fg)
                            .into_element()
                    } else {
                        text(format!("{}", candidate.index() + 1))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(indicator_fg)
                            .into_element()
                    }),
            )
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        text(step_label)
                            .w_full()
                            .text_size(px(12.0))
                            .font_weight(if is_active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(label_color)
                            .truncate(),
                    )
                    .child(
                        text(step_description)
                            .w_full()
                            .text_size(px(10.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        if is_active {
            item = item
                .border_1()
                .border_color(primary_border(theme, 0.28, 0.23));
        }
        rail = rail.child(item);
    }

    rail = rail.child(view().flex_1().min_h(px(0.0)));
    rail = rail.child(
        view()
            .w_full()
            .pt(px(12.0))
            .border_t_1()
            .border_color(theme.divider_border)
            .child(
                text(locale.tr(
                    "You can change everything later in Settings.",
                    "所有选项之后都可以在设置中调整。",
                    "所有選項之後都可以在設定中調整。",
                ))
                .w_full()
                .text_size(px(10.5))
                .line_height(px(15.0))
                .text_color(theme.fg_muted),
            ),
    );

    rail.into_element()
}

fn render_wizard_top_bar(
    snap: &OnboardingNshSnapshot,
    metrics: NshStageMetrics,
    preview_available: bool,
    ui: OnboardingUiSignals,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale_picker = render_language_popover_picker(snap, ui, theme, bridge.clone());
    let close_label = if snap.reentry {
        snap.locale.tr("Close", "关闭", "關閉")
    } else {
        snap.locale.tr("Skip setup", "跳过引导", "略過引導")
    };
    let skip = ghost_btn(close_label, None, false, false, 31.0, theme, move || {
        bridge.send(OnboardingNshCommand::Dismiss);
    });
    let preview_toggle = if preview_available {
        let is_open = ui.showcase_open.get();
        let label = if is_open {
            snap.locale.tr("Hide preview", "收起预览", "收起預覽")
        } else {
            snap.locale.tr("Preview", "产品预览", "產品預覽")
        };
        let icon = if is_open {
            icons::eye_off()
        } else {
            icons::eye()
        };
        let on_press = move || ui.showcase_open.set(!ui.showcase_open.get_untracked());
        ghost_btn(label, Some(icon), is_open, false, 31.0, theme, on_press)
    } else {
        view().size(px(0.0)).into_element()
    };

    view()
        .w_full()
        .h(px(57.0))
        .flex_shrink_0()
        .px(px(if metrics.show_step_rail { 14.0 } else { 12.0 }))
        .border_b_1()
        .border_color(theme.divider_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            text(snap.locale.tr("SETUP GUIDE", "新手引导", "新手引導"))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap(px(8.0))
                .child(preview_toggle)
                .child(locale_picker)
                .child(skip),
        )
        .into_element()
}

fn render_compact_progress(
    snap: &OnboardingNshSnapshot,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let current_step = snap.step;
    let step_label = current_step.short_label(locale);
    let mut segments = view().w_full().flex_row().items_center().gap(px(5.0));

    for candidate in OnboardingNshStep::ALL {
        let is_active = candidate == current_step;
        let is_done = candidate < current_step;
        let color = if is_active {
            theme.primary
        } else if is_done {
            theme.fg_secondary
        } else {
            theme.divider_border
        };
        let b_step = bridge.clone();
        segments = segments.child(
            button()
                .key(format!("onboarding-progress-{}", candidate.index()))
                .role(AccessibilityRole::Tab)
                .selected(is_active)
                .accessibility_label(locale.tr_fmt(
                    "Go to {step}",
                    "前往：{step}",
                    "前往：{step}",
                    &[("step", candidate.short_label(locale).to_string())],
                ))
                .on_press(move || b_step.send(OnboardingNshCommand::SetStep(candidate)))
                .h(px(22.0))
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .justify_center()
                .child(view().w_full().h(px(3.0)).rounded_full().bg(color)),
        );
    }

    view()
        .w_full()
        .flex_shrink_0()
        .px(px(20.0))
        .pt(px(14.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(step_label)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(locale.tr_fmt(
                                "Step {current} of {total}",
                                "第 {current} 步，共 {total} 步",
                                "第 {current} 步，共 {total} 步",
                                &[
                                    ("current", (current_step.index() + 1).to_string()),
                                    ("total", OnboardingNshStep::ALL.len().to_string()),
                                ],
                            ))
                            .text_size(px(10.5))
                            .tabular_nums()
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(segments),
        )
        .into_element()
}

/// Pinned navigation commits each step without obscuring the preferences.
fn render_wizard_footer(
    snap: &OnboardingNshSnapshot,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let current = snap.step;
    let prev = current.previous();
    let b_back = bridge.clone();
    let back: AnyElement = if let Some(previous) = prev {
        ghost_btn(
            locale.tr("Back", "上一步", "上一步"),
            Some(icons::chevron_left()),
            false,
            false,
            32.0,
            theme,
            move || b_back.send(OnboardingNshCommand::SetStep(previous)),
        )
    } else {
        view().size(px(0.0)).into_element()
    };

    let counter = text(locale.tr_fmt(
        "{current} of {total}",
        "{current} / {total}",
        "{current} / {total}",
        &[
            ("current", (current.index() + 1).to_string()),
            ("total", OnboardingNshStep::ALL.len().to_string()),
        ],
    ))
    .text_size(px(11.0))
    .tabular_nums()
    .text_color(theme.fg_muted);

    let b_next = bridge;
    let next = if let Some(next_step) = current.next() {
        let label = if current == OnboardingNshStep::Welcome {
            locale.tr("Get started", "开始设置", "開始設定")
        } else {
            locale.tr("Continue", "继续", "繼續")
        };
        forward_primary_btn(label, theme, move || {
            b_next.send(OnboardingNshCommand::SetStep(next_step));
        })
    } else {
        let launch_target = snap.launch_target;
        let label = if snap.reentry {
            locale.tr("Done", "完成", "完成")
        } else {
            locale.tr("Start using Vibex", "开始使用 Vibex", "開始使用 Vibex")
        };
        forward_primary_btn(label, theme, move || {
            b_next.send(OnboardingNshCommand::Complete { launch_target });
        })
    };

    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(back)
        .child(counter)
        .child(next)
        .into_element()
}

fn forward_primary_btn(
    label: &'static str,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let foreground = vibex_nsh_ui::contrast_fg(theme.primary);
    let hover = mix_hsla(theme.primary, foreground, 0.10);
    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(7.0))
        .h(px(34.0))
        .px(px(14.0))
        .rounded(px(9.0))
        .flex_shrink_0()
        .bg(theme.primary)
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |style| style.bg(hover))
        .active(|style| style.scale(0.97).opacity(0.90))
        .child(
            text(label)
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(foreground),
        )
        .child(
            svg(arrow_right_icon())
                .size(px(13.5))
                .flex_shrink_0()
                .text_color(foreground),
        )
        .into_element()
}

fn arrow_right_icon() -> ImageSrc {
    ImageSrc::svg_markup(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg>"#,
    )
}

fn locale_mode_options(locale: NshLocale) -> [(LocaleMode, &'static str); 11] {
    [
        (
            LocaleMode::System,
            locale.tr("System default", "跟随系统", "跟隨系統"),
        ),
        (LocaleMode::En, "English"),
        (LocaleMode::ZhCn, "简体中文"),
        (LocaleMode::ZhTw, "繁體中文"),
        (LocaleMode::Ja, "日本語"),
        (LocaleMode::Ko, "한국어"),
        (LocaleMode::De, "Deutsch"),
        (LocaleMode::Fr, "Français"),
        (LocaleMode::Es, "Español"),
        (LocaleMode::PtBr, "Português (Brasil)"),
        (LocaleMode::Ru, "Русский"),
    ]
}

/// Upward-opening anchored language picker in the Step 1 footer.
fn render_language_popover_picker(
    snap: &OnboardingNshSnapshot,
    ui: OnboardingUiSignals,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    const DROPDOWN_ID: &str = "onboarding-language";
    let options = locale_mode_options(snap.locale);
    let current_label = options
        .iter()
        .find_map(|(mode, label)| (*mode == snap.locale_mode).then_some(*label))
        .unwrap_or("English");
    let trigger_ref = element_ref();
    let trigger_hover = mix_hsla(
        theme.tile_surface,
        theme.fg,
        if theme.dark { 0.08 } else { 0.05 },
    );

    let trigger = button()
        .element_ref(&trigger_ref)
        .on_press(move || {
            if ui.open_dropdown.get_untracked().as_deref() == Some(DROPDOWN_ID) {
                ui.open_dropdown.set(None);
            } else {
                ui.open_dropdown.set(Some(DROPDOWN_ID.to_string()));
            }
        })
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.control_border)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(trigger_hover))
        .child(
            svg(icons::globe())
                .size(px(13.5))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .child(
            text(current_label)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(
            svg(icons::chevron_up())
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        );

    let active_mode = snap.locale_mode;
    let popover_layer = dynamic(move || {
        if ui.open_dropdown.get().as_deref() != Some(DROPDOWN_ID) {
            return view().size(px(0.0)).into_element();
        }
        let enter_motion = motion().entering(popover_enter_motion_spec());
        let mut list = view().flex_col().w_full().gap(px(2.0));
        for (mode, label) in options {
            let selected = mode == active_mode;
            let b_sel = bridge.clone();
            let item_bg = if selected {
                theme.surface_active
            } else {
                with_alpha(theme.canvas_bg, 0.0)
            };
            let item_hover = theme.surface_hover;
            let mut row = button()
                .on_press(move || {
                    ui.open_dropdown.set(None);
                    b_sel.send(OnboardingNshCommand::SetLocale(mode));
                })
                .w_full()
                .h(px(30.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .bg(item_bg)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .transition_colors()
                .duration(100.0)
                .ease_out()
                .hover(move |s| s.bg(item_hover))
                .child(
                    text(label)
                        .text_size(px(12.0))
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(theme.fg)
                        .truncate(),
                );
            if selected {
                row = row.child(
                    svg(icons::check())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                );
            }
            list = list.child(row);
        }

        let panel = view()
            .w(px(210.0))
            .rounded(px(11.0))
            .bg(theme.shell_bg())
            .border_1()
            .border_color(theme.card_border)
            .shadow_lg()
            .p(px(5.0))
            .bind_motion(&enter_motion)
            .on_press(|_: &PressEvent| {})
            .child(scroll().w_full().max_h(px(250.0)).child(list));

        overlay()
            .anchor(&trigger_ref)
            .placement(Placement::Top)
            .align(Align::Start)
            .offset(px(6.0))
            .margin(px(12.0))
            .on_press_outside(move |_: &Point<Points>| ui.open_dropdown.set(None))
            .on_cancel(move || ui.open_dropdown.set(None))
            .child(panel)
            .into_element()
    });

    view()
        .flex_shrink_0()
        .child(trigger)
        .child(popover_layer)
        .into_element()
}

/// Validates custom proxy URL syntax cleanly inside NSH.
pub(crate) fn validate_proxy_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let after_scheme = if let Some((scheme, rest)) = trimmed.split_once("://") {
        if !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "socks5" | "socks5h"
        ) {
            return false;
        }
        rest
    } else {
        trimmed
    };
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    !authority.is_empty()
}

/// Native inline NSH Network Proxy configuration modal for Step 3.
fn render_proxy_modal(
    snap: &OnboardingNshSnapshot,
    ui: OnboardingUiSignals,
    theme: NshTheme,
    bridge: Arc<OnboardingNshBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let scrim_motion = motion().entering(modal_scrim_motion_spec());
    let card_motion = motion().entering(modal_card_motion_spec());

    let mode_segmented = dynamic(move || {
        let active_idx = match ui.proxy_mode_draft.get() {
            NetworkProxyMode::System => 0,
            NetworkProxyMode::Direct => 1,
            NetworkProxyMode::Custom => 2,
        };
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("System", "跟随系统", "跟隨系統")),
                SegmentItem::text(locale.tr("Direct", "直连", "直連")),
                SegmentItem::text(locale.tr("Custom", "自定义", "自訂")),
            ],
            active_idx,
            true,
            32.0,
            false,
            theme,
            move |idx| {
                let next = match idx {
                    1 => NetworkProxyMode::Direct,
                    2 => NetworkProxyMode::Custom,
                    _ => NetworkProxyMode::System,
                };
                ui.proxy_mode_draft.set(next);
                ui.proxy_error.set(None);
            },
        )
    });

    let custom_fields = dynamic(move || {
        if ui.proxy_mode_draft.get() != NetworkProxyMode::Custom {
            return view().size(px(0.0)).into_element();
        }
        let err_line = dynamic(move || {
            let Some(err) = ui.proxy_error.get() else {
                return view().size(px(0.0)).into_element();
            };
            text(err)
                .text_size(px(11.5))
                .text_color(theme.danger)
                .into_element()
        });

        view()
            .w_full()
            .flex_col()
            .gap(px(11.0))
            .child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        text(locale.tr("Proxy URL", "代理地址", "代理網址"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(text_field(
                        move || ui.proxy_url_draft.get(),
                        "http://127.0.0.1:7890",
                        true,
                        false,
                        true,
                        None,
                        theme,
                        move |v| {
                            ui.proxy_url_draft.set(v);
                            ui.proxy_error.set(None);
                        },
                    ))
                    .child(err_line),
            )
            .child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        text(locale.tr(
                            "Bypass list (NO_PROXY)",
                            "绕过列表（NO_PROXY）",
                            "略過清單（NO_PROXY）",
                        ))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                    )
                    .child(text_field(
                        move || ui.proxy_bypass_draft.get(),
                        DEFAULT_NETWORK_PROXY_BYPASS,
                        true,
                        false,
                        true,
                        None,
                        theme,
                        move |v| ui.proxy_bypass_draft.set(v),
                    )),
            )
            .into_element()
    });

    let b_save = bridge;
    let card = view()
        .w_full()
        .max_w(px(460.0))
        .rounded(px(16.0))
        .bg(theme.shell_bg())
        .border_1()
        .border_color(theme.card_border)
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .bind_motion(&card_motion)
        .on_press(|_: &PressEvent| {})
        .child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(15.0))
                .border_b_1()
                .border_color(theme.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(9.0))
                        .child(
                            view()
                                .size(px(28.0))
                                .rounded(px(8.0))
                                .bg(theme.tile_surface)
                                .border_1()
                                .border_color(theme.tile_border)
                                .items_center()
                                .justify_center()
                                .child(svg(icons::plug()).size(px(14.0)).text_color(theme.primary)),
                        )
                        .child(
                            text(locale.tr("Network proxy", "网络代理", "網路代理"))
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        ),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    28.0,
                    14.0,
                    theme.fg_muted,
                    false,
                    theme,
                    move || ui.proxy_modal_open.set(false),
                )),
        )
        .child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(16.0))
                .flex_col()
                .gap(px(14.0))
                .child(
                    text(locale.tr(
                        "Applies to managed Agent installations and outbound HTTP traffic from Vibex.",
                        "应用于托管 Agent 安装以及 Vibex 的出站网络请求。",
                        "套用於託管 Agent 安裝以及 Vibex 的出站網路請求。",
                    ))
                    .text_size(px(12.5))
                    .line_height(px(18.5))
                    .text_color(theme.fg_muted),
                )
                .child(mode_segmented)
                .child(custom_fields),
        )
        .child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(theme.divider_border)
                .bg(theme.footer_bg())
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(ghost_btn(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    false,
                    false,
                    30.0,
                    theme,
                    move || ui.proxy_modal_open.set(false),
                ))
                .child(primary_btn(
                    locale.tr("Save", "保存", "儲存"),
                    None,
                    false,
                    30.0,
                    theme,
                    move || {
                        let mode = ui.proxy_mode_draft.get_untracked();
                        let url = ui.proxy_url_draft.get_untracked();
                        let bypass = ui.proxy_bypass_draft.get_untracked();
                        if mode == NetworkProxyMode::Custom && !validate_proxy_url(&url) {
                            ui.proxy_error.set(Some(
                                locale
                                    .tr(
                                        "Enter a valid http(s) or socks5 proxy address.",
                                        "请输入有效的 http(s) 或 socks5 代理地址。",
                                        "請輸入有效的 http(s) 或 socks5 代理位址。",
                                    )
                                    .to_string(),
                            ));
                            return;
                        }
                        b_save.send(OnboardingNshCommand::ApplyNetworkProxy(
                            NetworkProxyUiState {
                                mode,
                                proxy_url: (!url.trim().is_empty())
                                    .then_some(url.trim().to_string()),
                                bypass,
                            },
                        ));
                        ui.proxy_modal_open.set(false);
                    },
                )),
        );

    let card = apply_ui_font(card, &snap.appearance);

    overlay()
        .inset_0()
        .on_cancel(move || ui.proxy_modal_open.set(false))
        .bg(theme.modal_scrim())
        .bind_motion(&scrim_motion)
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(20.0))
        .on_press(move |_: &PressEvent| ui.proxy_modal_open.set(false))
        .child(card)
        .into_element()
}

/// Helper converting an `OnboardingThemeSwatch` token to NSH `Hsla`.
#[inline]
pub(crate) fn sw_color(c: ThemeRgba) -> Hsla {
    to_hsla(c)
}

/// Multiplies an existing `Hsla` alpha cleanly so translucent hairline tokens
/// (such as theme `border` at 10-15% alpha) stay subtle instead of jumping to
/// solid opaque outlines.
#[inline]
pub(crate) fn scale_alpha(color: Hsla, factor: f32) -> Hsla {
    with_alpha(color, color.a * factor)
}

/// Translucent wash derived from `theme.primary` (exact parity with legacy
/// GPUI onboarding: neutral graphite/ivory on default themes, chromatic only
/// on chromatic themes — never forced blue).
#[inline]
pub(crate) fn primary_wash(theme: NshTheme, dark_alpha: f32, light_alpha: f32) -> Hsla {
    with_alpha(
        theme.primary,
        if theme.dark { dark_alpha } else { light_alpha },
    )
}

/// Opaque surface tinted toward `theme.primary` for selected cards and active pills.
#[inline]
pub(crate) fn primary_tint(base: Hsla, theme: NshTheme, dark_t: f32, light_t: f32) -> Hsla {
    mix_hsla(
        base,
        theme.primary,
        if theme.dark { dark_t } else { light_t },
    )
}

/// Hairline border derived from `theme.primary` for selected interactive cards.
#[inline]
pub(crate) fn primary_border(theme: NshTheme, dark_alpha: f32, light_alpha: f32) -> Hsla {
    with_alpha(
        theme.primary,
        if theme.dark { dark_alpha } else { light_alpha },
    )
}

/// Full-width concentric equal-segment control aligned to parent edges.
pub(crate) fn full_width_segmented(
    items: Vec<SegmentItem>,
    active_index: usize,
    on_card: bool,
    height_px: f32,
    theme: NshTheme,
    on_select: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let inner_h = (height_px - 4.0).max(20.0);
    let inactive_hover = with_alpha(theme.fg, if theme.dark { 0.055 } else { 0.04 });
    let active_bg = if theme.dark {
        mix_hsla(theme.surface_tile, theme.fg, 0.06)
    } else {
        theme.canvas_bg
    };
    let active_border = with_alpha(theme.fg, if theme.dark { 0.09 } else { 0.08 });

    let mut track = view()
        .role(AccessibilityRole::Tablist)
        .w_full()
        .h(px(height_px))
        .p(px(2.0))
        .rounded(px(9.0))
        .bg(theme.segmented_track(on_card))
        .flex_row()
        .items_center()
        .gap(px(2.0));

    for (idx, item) in items.into_iter().enumerate() {
        let selected = idx == active_index;
        let on_select = on_select.clone();
        let fg = if selected { theme.fg } else { theme.fg_muted };

        let mut seg = button()
            .role(AccessibilityRole::Tab)
            .selected(selected)
            .on_press(move || on_select(idx))
            .flex_1()
            .min_w(px(0.0))
            .h(px(inner_h))
            .px(px(8.0))
            .rounded(px(7.0))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .transition_colors()
            .duration(110.0)
            .ease_out();

        if selected {
            seg = seg
                .bg(active_bg)
                .border_1()
                .border_color(active_border)
                .shadow_sm();
        } else {
            seg = seg
                .bg(with_alpha(theme.canvas_bg, 0.0))
                .hover(move |s| s.bg(inactive_hover));
        }

        if let Some(ic) = item.icon {
            seg = seg.child(svg(ic).size(px(13.0)).flex_shrink_0().text_color(fg));
        }
        seg = seg.child(
            text(item.label)
                .text_size(px(11.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(fg)
                .truncate(),
        );

        track = track.child(seg);
    }

    track.into_element()
}

/// Builds a curated volumetric 3D [`BotAvatar`] from a built-in gallery preset.
pub(crate) fn demo_bot_avatar(
    preset_id: &str,
    color_override: Option<BotAvatarColor>,
) -> BotAvatar {
    if let Some(preset) = gallery_preset_by_id(preset_id) {
        BotAvatar {
            kind: BotAvatarKind::Silhouette { spec: preset.spec },
            tile_color: color_override.unwrap_or(preset.default_color),
            outfit: None,
            revision: 1,
        }
    } else {
        BotAvatar {
            tile_color: color_override.unwrap_or(BotAvatarColor::Coral),
            ..BotAvatar::default()
        }
    }
}

pub use wiring::{build_onboarding_nsh_palette, render_onboarding_nsh_overlay};
