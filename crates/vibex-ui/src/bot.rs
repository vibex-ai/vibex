//! Shared visual tokens, semantic palettes, copy labels, and layered SVG asset
//! paths for Vibex Bots across desktop, mobile, and TUI clients.

use std::collections::HashMap;
use std::path::Path;

use vibex_core::{
    BotAutonomyPreset, BotAvatarColor, BotExecutionPolicy, BotExpressionState, BotItemFilter,
    BotItemStatus, BotOutfitId, BotReplyStyle, BotTemplateId, BotWorkerSummary, CommandStatus,
    FileOperationKind, TimelineItem, TimelinePayload, ToolCallStatus,
};
use vibex_locale::locale::Locale;

/// RGB color triplet + hex string for a semantic Bot identity tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotColorPalette {
    pub color: BotAvatarColor,
    pub label: &'static str,
    pub tile_hex: &'static str,
    pub tile_rgb: (u8, u8, u8),
    pub accent_hex: &'static str,
    pub accent_rgb: (u8, u8, u8),
    pub foreground_hex: &'static str,
    pub needs_light_stroke: bool,
}

pub const BOT_COLOR_PALETTES: [BotColorPalette; 11] = [
    BotColorPalette {
        color: BotAvatarColor::Slate,
        label: "Slate",
        tile_hex: "#475569",
        tile_rgb: (0x47, 0x55, 0x69),
        accent_hex: "#64748B",
        accent_rgb: (0x64, 0x74, 0x8B),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: true,
    },
    BotColorPalette {
        color: BotAvatarColor::Indigo,
        label: "Indigo",
        tile_hex: "#4338CA",
        tile_rgb: (0x43, 0x38, 0xCA),
        accent_hex: "#6366F1",
        accent_rgb: (0x63, 0x66, 0xF1),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: true,
    },
    BotColorPalette {
        color: BotAvatarColor::Sky,
        label: "Sky",
        tile_hex: "#0284C7",
        tile_rgb: (0x02, 0x84, 0xC7),
        accent_hex: "#38BDF8",
        accent_rgb: (0x38, 0xBD, 0xF8),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Teal,
        label: "Teal",
        tile_hex: "#0D9488",
        tile_rgb: (0x0D, 0x94, 0x88),
        accent_hex: "#14B8A6",
        accent_rgb: (0x14, 0xB8, 0xA6),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Emerald,
        label: "Emerald",
        tile_hex: "#059669",
        tile_rgb: (0x05, 0x96, 0x69),
        accent_hex: "#10B981",
        accent_rgb: (0x10, 0xB9, 0x81),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Amber,
        label: "Amber",
        tile_hex: "#D97706",
        tile_rgb: (0xD9, 0x77, 0x06),
        accent_hex: "#F59E0B",
        accent_rgb: (0xF5, 0x9E, 0x0B),
        foreground_hex: "#111827",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Coral,
        label: "Coral",
        tile_hex: "#EA580C",
        tile_rgb: (0xEA, 0x58, 0x0C),
        accent_hex: "#FB923C",
        accent_rgb: (0xFB, 0x92, 0x3C),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Rose,
        label: "Rose",
        tile_hex: "#E11D48",
        tile_rgb: (0xE1, 0x1D, 0x48),
        accent_hex: "#F43F5E",
        accent_rgb: (0xF4, 0x3F, 0x5E),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Plum,
        label: "Plum",
        tile_hex: "#7E22CE",
        tile_rgb: (0x7E, 0x22, 0xCE),
        accent_hex: "#A855F7",
        accent_rgb: (0xA8, 0x55, 0xF7),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: true,
    },
    BotColorPalette {
        color: BotAvatarColor::Obsidian,
        label: "Obsidian",
        tile_hex: "#1E293B",
        tile_rgb: (0x1E, 0x29, 0x3B),
        accent_hex: "#94A3B8",
        accent_rgb: (0x94, 0xA3, 0xB8),
        foreground_hex: "#F8FAFC",
        needs_light_stroke: true,
    },
    BotColorPalette {
        color: BotAvatarColor::Monochrome,
        label: "Monochrome",
        tile_hex: "#18181B",
        tile_rgb: (0x18, 0x18, 0x1B),
        accent_hex: "#F4F4F5",
        accent_rgb: (0xF4, 0xF4, 0xF5),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: true,
    },
];

pub fn bot_color_palette(color: BotAvatarColor) -> BotColorPalette {
    if let BotAvatarColor::Custom { r, g, b } = color {
        let dark = color.is_dark();
        let tile_rgb = (
            ((r as u16) * 82 / 100) as u8,
            ((g as u16) * 82 / 100) as u8,
            ((b as u16) * 82 / 100) as u8,
        );
        return BotColorPalette {
            color,
            label: "Custom",
            tile_hex: "#6366F1",
            tile_rgb,
            accent_hex: "#6366F1",
            accent_rgb: (r, g, b),
            foreground_hex: if dark { "#FFFFFF" } else { "#111827" },
            needs_light_stroke: dark,
        };
    }
    BOT_COLOR_PALETTES
        .iter()
        .copied()
        .find(|p| p.color == color)
        .unwrap_or(BOT_COLOR_PALETTES[1])
}

/// Semantic tone for rendering expression chips and status indicators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotExpressionTone {
    Neutral,
    Accent,
    Warning,
    Success,
    Muted,
}

pub fn bot_expression_label(state: BotExpressionState) -> &'static str {
    bot_expression_label_for_locale(state, Locale::En)
}

pub fn bot_expression_label_for_locale(state: BotExpressionState, locale: Locale) -> &'static str {
    match state {
        BotExpressionState::Idle => locale.text("Idle", "空闲", "閒置"),
        BotExpressionState::Working => locale.text("Working", "工作中", "工作中"),
        BotExpressionState::NeedsYou => locale.text("Needs you", "待你确认", "待你確認"),
        BotExpressionState::Waiting => locale.text("Waiting", "等待中", "等待中"),
        BotExpressionState::Paused => locale.text("Paused", "已暂停", "已暫停"),
        BotExpressionState::Celebration => locale.text("Done", "已完成", "已完成"),
    }
}

pub fn bot_expression_tone(state: BotExpressionState) -> BotExpressionTone {
    match state {
        BotExpressionState::Idle => BotExpressionTone::Neutral,
        BotExpressionState::Working => BotExpressionTone::Accent,
        BotExpressionState::NeedsYou => BotExpressionTone::Warning,
        BotExpressionState::Waiting => BotExpressionTone::Neutral,
        BotExpressionState::Paused => BotExpressionTone::Muted,
        BotExpressionState::Celebration => BotExpressionTone::Success,
    }
}

pub fn bot_outfit_label(outfit: BotOutfitId) -> &'static str {
    bot_outfit_label_for_locale(outfit, Locale::En)
}

pub fn bot_outfit_label_for_locale(outfit: BotOutfitId, locale: Locale) -> &'static str {
    match outfit {
        BotOutfitId::Headphones => locale.text("Headphones", "耳机", "耳機"),
        BotOutfitId::Reviewer => locale.text("Reviewer", "评审官", "評審官"),
        BotOutfitId::Detective => locale.text("Detective", "侦探", "偵探"),
        BotOutfitId::HardHat => locale.text("Hard Hat", "安全帽", "安全帽"),
        BotOutfitId::Release => locale.text("Release", "发布官", "發布官"),
        BotOutfitId::NightShift => locale.text("Night Shift", "夜班", "夜班"),
        BotOutfitId::Security => locale.text("Security", "安全", "安全"),
    }
}

pub fn bot_template_label(template: BotTemplateId) -> &'static str {
    bot_template_label_for_locale(template, Locale::En)
}

pub fn bot_template_label_for_locale(template: BotTemplateId, locale: Locale) -> &'static str {
    match template {
        BotTemplateId::EngineeringPartner => {
            locale.text("Engineering Partner", "工程搭档", "工程搭檔")
        }
        BotTemplateId::RepoSteward => locale.text("Repo Steward", "仓库管家", "倉庫管家"),
        BotTemplateId::PrReviewer => locale.text("PR Reviewer", "PR 评审", "PR 評審"),
        BotTemplateId::BugDetective => locale.text("Bug Detective", "Bug 侦探", "Bug 偵探"),
        BotTemplateId::RepoHealthWatcher => {
            locale.text("Repo Health Watcher", "仓库健康巡检", "倉庫健康巡檢")
        }
        BotTemplateId::ReleaseAssistant => locale.text("Release Assistant", "发布助手", "發布助手"),
        BotTemplateId::Custom => locale.text("Custom Bot", "自定义 Bot", "自訂 Bot"),
    }
}

pub fn bot_reply_style_label(style: BotReplyStyle) -> &'static str {
    bot_reply_style_label_for_locale(style, Locale::En)
}

pub fn bot_reply_style_label_for_locale(style: BotReplyStyle, locale: Locale) -> &'static str {
    match style {
        BotReplyStyle::Concise => locale.text("Concise", "简洁直接", "簡潔直接"),
        BotReplyStyle::WarmDetailed => locale.text("Warm & detailed", "温和详细", "溫和詳細"),
        BotReplyStyle::BulletPoints => {
            locale.text("Structured bullets", "结构化要点", "結構化要點")
        }
        BotReplyStyle::ChattyBurst => locale.text("Chatty bursts", "短句连发", "短句連發"),
    }
}

pub fn bot_autonomy_label(preset: BotAutonomyPreset) -> &'static str {
    bot_autonomy_label_for_locale(preset, Locale::En)
}

pub fn bot_autonomy_label_for_locale(preset: BotAutonomyPreset, locale: Locale) -> &'static str {
    match preset {
        BotAutonomyPreset::Cautious => locale.text(
            "Cautious (ask before risky actions)",
            "谨慎模式（高风险操作前先询问）",
            "謹慎模式（高風險操作前先詢問）",
        ),
        BotAutonomyPreset::StandardEngineering => locale.text(
            "Standard engineering (worktree edits + ask on push)",
            "标准工程模式（工作树修改 + 推送前确认）",
            "標準工程模式（工作樹修改 + 推送前確認）",
        ),
        BotAutonomyPreset::HighAutonomy => locale.text(
            "High autonomy (worktree + tests + draft PR)",
            "高自主模式（工作树 + 测试 + 草稿 PR）",
            "高自主模式（工作樹 + 測試 + 草稿 PR）",
        ),
    }
}

pub fn bot_execution_policy_label(policy: BotExecutionPolicy) -> &'static str {
    bot_execution_policy_label_for_locale(policy, Locale::En)
}

pub fn bot_execution_policy_label_for_locale(
    policy: BotExecutionPolicy,
    locale: Locale,
) -> &'static str {
    match policy {
        BotExecutionPolicy::DelegateCodeWork => locale.text(
            "Brain-hands separation (worktree workers)",
            "脑手分离（工作树 Worker 委派）",
            "腦手分離（工作樹 Worker 委派）",
        ),
        BotExecutionPolicy::DirectInWorkspace { .. } => locale.text(
            "Direct in workspace",
            "直接在工作区执行",
            "直接在工作區執行",
        ),
    }
}

/// Asset path for the layered SVG engineering outfit overlay.
pub fn bot_outfit_svg_path(outfit: BotOutfitId) -> &'static str {
    match outfit {
        BotOutfitId::Headphones => "bots/outfits/headphones.svg",
        BotOutfitId::Reviewer => "bots/outfits/reviewer.svg",
        BotOutfitId::Detective => "bots/outfits/detective.svg",
        BotOutfitId::HardHat => "bots/outfits/hard_hat.svg",
        BotOutfitId::Release => "bots/outfits/release.svg",
        BotOutfitId::NightShift => "bots/outfits/night_shift.svg",
        BotOutfitId::Security => "bots/outfits/security.svg",
    }
}

/// Asset path for the layered SVG state-driven expression overlay.
/// Ships all 6 canonical expressions (`idle`, `working`, `needs_you`,
/// `waiting`, `paused`, `celebration`).
pub fn bot_expression_svg_path(state: BotExpressionState) -> &'static str {
    match state {
        BotExpressionState::Idle => "bots/expressions/idle.svg",
        BotExpressionState::Working => "bots/expressions/working.svg",
        BotExpressionState::NeedsYou => "bots/expressions/needs_you.svg",
        BotExpressionState::Waiting => "bots/expressions/waiting.svg",
        BotExpressionState::Paused => "bots/expressions/paused.svg",
        BotExpressionState::Celebration => "bots/expressions/celebration.svg",
    }
}

/// Human-facing label for a `BotItemFilter` tab (never uses trailing ellipsis).
pub fn bot_item_filter_label(filter: BotItemFilter) -> &'static str {
    bot_item_filter_label_for_locale(filter, Locale::En)
}

pub fn bot_item_filter_label_for_locale(filter: BotItemFilter, locale: Locale) -> &'static str {
    match filter {
        BotItemFilter::All => locale.text("All", "全部", "全部"),
        BotItemFilter::NeedsYou => locale.text("Needs you", "待你确认", "待你確認"),
        BotItemFilter::InProgress => locale.text("In progress", "进行中", "進行中"),
        BotItemFilter::Waiting => locale.text("Waiting", "等待中", "等待中"),
        BotItemFilter::Planned => locale.text("Planned", "已计划", "已計劃"),
        BotItemFilter::Done => locale.text("Done", "已完成", "已完成"),
        BotItemFilter::Canceled => locale.text("Canceled", "已取消", "已取消"),
    }
}

pub fn bot_item_status_label_for_locale(status: BotItemStatus, locale: Locale) -> &'static str {
    match status {
        BotItemStatus::Planned => locale.text("Planned", "已计划", "已計劃"),
        BotItemStatus::Working => locale.text("Working", "工作中", "工作中"),
        BotItemStatus::Waiting => locale.text("Waiting", "等待中", "等待中"),
        BotItemStatus::NeedsYou => locale.text("Needs you", "待你确认", "待你確認"),
        BotItemStatus::Done => locale.text("Done", "已完成", "已完成"),
        BotItemStatus::Canceled => locale.text("Canceled", "已取消", "已取消"),
    }
}

/// Localized label for a smart local-timezone Snooze preset key.
pub fn bot_snooze_preset_label_for_locale(key: &str, fallback: &str, locale: Locale) -> String {
    match key {
        "today_18" => locale
            .text("Today 18:00", "今天 18:00", "今天 18:00")
            .to_string(),
        "in_3h" => locale
            .text("In 3 hours", "3 小时后", "3 小時後")
            .to_string(),
        "tomorrow_9" => locale
            .text("Tomorrow 09:00", "明天 09:00", "明天 09:00")
            .to_string(),
        "next_monday_9" => locale
            .text("Next Monday 09:00", "下周一 09:00", "下週一 09:00")
            .to_string(),
        _ => fallback.to_string(),
    }
}

/// Restraint-first micro-interaction hints for Bot avatars (`P2-T10`).
/// Always degrades to `false` when `reduced_motion == true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotAvatarMotionHint {
    pub allow_hover_blink: bool,
    pub allow_completion_pulse: bool,
    pub blink_duration_ms: u32,
}

impl BotAvatarMotionHint {
    pub fn for_state(state: BotExpressionState, reduced_motion: bool) -> Self {
        if reduced_motion {
            return Self {
                allow_hover_blink: false,
                allow_completion_pulse: false,
                blink_duration_ms: 0,
            };
        }
        Self {
            allow_hover_blink: !matches!(state, BotExpressionState::Paused),
            allow_completion_pulse: matches!(state, BotExpressionState::Celebration),
            blink_duration_ms: 140,
        }
    }
}

/// Width of the subtle Bot identity accent stripe on Bot-owned cards (px).
pub const BOT_CARD_ACCENT_STRIPE_PX: f32 = 2.0;

/// Embedded layered SVG assets shared across GPUI desktop (`AssetSource`) and
/// native mobile (`ImageSrc::svg_markup`).
pub const BOT_SVG_ASSETS: &[(&str, &[u8])] = &[
    (
        "bots/outfits/headphones.svg",
        include_bytes!("../assets/bots/outfits/headphones.svg"),
    ),
    (
        "bots/outfits/reviewer.svg",
        include_bytes!("../assets/bots/outfits/reviewer.svg"),
    ),
    (
        "bots/outfits/detective.svg",
        include_bytes!("../assets/bots/outfits/detective.svg"),
    ),
    (
        "bots/outfits/hard_hat.svg",
        include_bytes!("../assets/bots/outfits/hard_hat.svg"),
    ),
    (
        "bots/outfits/release.svg",
        include_bytes!("../assets/bots/outfits/release.svg"),
    ),
    (
        "bots/outfits/night_shift.svg",
        include_bytes!("../assets/bots/outfits/night_shift.svg"),
    ),
    (
        "bots/outfits/security.svg",
        include_bytes!("../assets/bots/outfits/security.svg"),
    ),
    (
        "bots/expressions/idle.svg",
        include_bytes!("../assets/bots/expressions/idle.svg"),
    ),
    (
        "bots/expressions/working.svg",
        include_bytes!("../assets/bots/expressions/working.svg"),
    ),
    (
        "bots/expressions/needs_you.svg",
        include_bytes!("../assets/bots/expressions/needs_you.svg"),
    ),
    (
        "bots/expressions/waiting.svg",
        include_bytes!("../assets/bots/expressions/waiting.svg"),
    ),
    (
        "bots/expressions/paused.svg",
        include_bytes!("../assets/bots/expressions/paused.svg"),
    ),
    (
        "bots/expressions/celebration.svg",
        include_bytes!("../assets/bots/expressions/celebration.svg"),
    ),
];

/// Look up an embedded Bot SVG layer by its asset path as UTF-8 markup.
pub fn bot_svg_markup(path: &str) -> Option<&'static str> {
    BOT_SVG_ASSETS
        .iter()
        .find(|(candidate, _)| *candidate == path)
        .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok())
}

/// Lifecycle state of one humanized tool or background-worker activity entry
/// within a Bot direct-chat turn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BotToolActivityState {
    Running,
    Completed,
    Failed,
}

/// One humanized tool/worker activity step shown inside the Bot's current-turn
/// activity capsule and detail popover/sheet.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BotToolActivityRow {
    pub key: String,
    pub label: String,
    pub detail: Option<String>,
    pub state: BotToolActivityState,
}

/// Aggregated humanized tool and background-worker activity for the active
/// direct-chat turn of a Bot, shared across Desktop and Mobile clients.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct TurnToolActivitySummary {
    pub turn_key: i64,
    pub items: Vec<BotToolActivityRow>,
    pub running_count: usize,
    pub failed_count: usize,
    pub latest_item_index: Option<usize>,
}

impl TurnToolActivitySummary {
    /// Returns the single most relevant latest activity row for the compact top
    /// capsule: prefers the latest running item, then the most recently updated
    /// item (`latest_item_index`), falling back to the last recorded item.
    pub fn latest_row(&self) -> Option<&BotToolActivityRow> {
        if let Some(active) = self
            .items
            .iter()
            .rev()
            .find(|row| row.state == BotToolActivityState::Running)
        {
            return Some(active);
        }
        self.latest_item_index
            .and_then(|idx| self.items.get(idx))
            .or_else(|| self.items.last())
    }

    /// Returns the single latest activity label to display in the Bot's top
    /// name capsule, or an empty string when there is no activity to show.
    pub fn latest_headline(&self, is_working: bool, locale: Locale) -> String {
        if let Some(active) = self
            .items
            .iter()
            .rev()
            .find(|row| row.state == BotToolActivityState::Running)
        {
            return active.label.clone();
        }
        if is_working {
            return locale
                .text(
                    "Thinking through your request…",
                    "正在思考并梳理回复…",
                    "正在思考並梳理回覆…",
                )
                .to_string();
        }
        if let Some(latest) = self.latest_row() {
            return latest.label.clone();
        }
        String::new()
    }

    /// Compact count badge shown next to the latest activity text when the turn
    /// contains more than one recorded activity step.
    pub fn count_badge_text(&self) -> Option<String> {
        let total = self.items.len();
        if total <= 1 {
            return None;
        }
        if self.running_count > 0 {
            Some(format!(
                "{}/{}",
                total.saturating_sub(self.running_count),
                total
            ))
        } else {
            Some(total.to_string())
        }
    }
}

/// Cleans a raw tool identifier or short summary into a readable fallback label.
pub fn clean_bot_tool_label(raw_name: &str, summary: &str) -> String {
    let summary = summary.trim();
    if !summary.is_empty() && summary.chars().count() <= 48 && !summary.contains('{') {
        return summary.to_string();
    }
    let stripped = raw_name
        .trim()
        .strip_prefix("Agent-delegation_")
        .or_else(|| raw_name.trim().strip_prefix("agent-delegation_"))
        .or_else(|| raw_name.trim().strip_prefix("mcp_"))
        .or_else(|| raw_name.trim().strip_prefix("vibex_"))
        .unwrap_or(raw_name.trim());
    let readable = stripped.replace(['_', '-'], " ").trim().to_string();
    if readable.is_empty() {
        "action".to_string()
    } else {
        readable
    }
}

/// Translates raw tool/MCP identifiers into warm, human-readable status text
/// suitable for a personal assistant chat. Returns `None` for silent UI-only
/// helpers (such as input-prediction placeholders) that should never surface as
/// visible tool chatter.
pub fn humanize_bot_tool_activity(
    tool_name: &str,
    summary: &str,
    running: bool,
    locale: Locale,
) -> Option<String> {
    let raw = tool_name.trim();
    let lower = raw.to_ascii_lowercase();

    // Suppress silent host-side UI helpers.
    if lower.contains("vibex_predict_input") || lower.contains("predict_input") {
        return None;
    }

    let friendly = if lower.contains("vibex_react") {
        if running {
            locale.text(
                "Reacting to your message…",
                "正在给你的消息回应表情…",
                "正在給你的訊息回應表情…",
            )
        } else {
            locale.text(
                "Reacted to your message",
                "已给你的消息回应表情",
                "已給你的訊息回應表情",
            )
        }
    } else if lower.contains("set_session_title") {
        if running {
            locale.text(
                "Tidying up the chat title…",
                "正在整理对话标题…",
                "正在整理對話標題…",
            )
        } else {
            locale.text("Updated chat title", "已更新对话标题", "已更新對話標題")
        }
    } else if lower.contains("vibex_delegate") || lower.contains("delegate_to_agent") {
        if running {
            locale.text(
                "Handing off work to a coding Agent…",
                "正在派发任务给后台工程 Agent…",
                "正在派發任務給後台工程 Agent…",
            )
        } else {
            locale.text(
                "Delegated work to a coding Agent",
                "已派发任务给后台工程 Agent",
                "已派發任務給後台工程 Agent",
            )
        }
    } else if lower.contains("vibex_wait")
        || lower.contains("vibex_get_tasks")
        || lower.contains("vibex_get_operation")
        || lower.contains("get_delegation_status")
    {
        if running {
            locale.text(
                "Checking in on background Agents…",
                "正在跟进后台 Agent 进度…",
                "正在跟進後台 Agent 進度…",
            )
        } else {
            locale.text(
                "Checked background Agent progress",
                "已跟进后台 Agent 进度",
                "已跟進後台 Agent 進度",
            )
        }
    } else if lower.contains("vibex_render_html") {
        if running {
            locale.text(
                "Building an interactive canvas for you…",
                "正在为你生成交互画布…",
                "正在為你產生互動畫布…",
            )
        } else {
            locale.text(
                "Prepared an interactive canvas",
                "已为你准备好交互画布",
                "已為你準備好互動畫布",
            )
        }
    } else if lower.contains("vibex_render_ui") || lower.contains("vibex_update_ui") {
        if running {
            locale.text(
                "Preparing an interactive card for you…",
                "正在为你准备交互卡片…",
                "正在為你準備互動卡片…",
            )
        } else {
            locale.text(
                "Prepared an interactive card",
                "已为你准备好交互卡片",
                "已為你準備好互動卡片",
            )
        }
    } else if lower.contains("bot_memory_save") || lower.contains("bot_memory_forget") {
        if running {
            locale.text(
                "Updating long-term memory…",
                "正在更新长期记忆…",
                "正在更新長期記憶…",
            )
        } else {
            locale.text(
                "Updated long-term memory",
                "已更新长期记忆",
                "已更新長期記憶",
            )
        }
    } else if lower.contains("bot_update_avatar") {
        if running {
            locale.text(
                "Sculpting a new 3D look…",
                "正在重塑 3D 形象…",
                "正在重塑 3D 形象…",
            )
        } else {
            locale.text("Updated 3D avatar", "已更新 3D 形象", "已更新 3D 形象")
        }
    } else if lower.contains("bot_routine_list") {
        if running {
            locale.text(
                "Checking your scheduled routines…",
                "正在查看定时任务列表…",
                "正在檢視定時任務清單…",
            )
        } else {
            locale.text(
                "Checked scheduled routines",
                "已查看定时任务列表",
                "已檢視定時任務清單",
            )
        }
    } else if lower.contains("bot_routine_update") {
        if running {
            locale.text(
                "Updating a scheduled routine…",
                "正在更新定时任务…",
                "正在更新定時任務…",
            )
        } else {
            locale.text(
                "Updated scheduled routine",
                "已更新定时任务",
                "已更新定時任務",
            )
        }
    } else if lower.contains("bot_routine_delete") {
        if running {
            locale.text(
                "Removing a scheduled routine…",
                "正在删除定时任务…",
                "正在刪除定時任務…",
            )
        } else {
            locale.text(
                "Removed scheduled routine",
                "已删除定时任务",
                "已刪除定時任務",
            )
        }
    } else if lower.contains("bot_routine") || lower.contains("bot_check_back") {
        if running {
            locale.text(
                "Scheduling a routine reminder…",
                "正在为你安排定时提醒…",
                "正在為你安排定時提醒…",
            )
        } else {
            locale.text(
                "Scheduled a routine reminder",
                "已安排好定时提醒",
                "已安排好定時提醒",
            )
        }
    } else if lower.contains("bot_create") {
        if running {
            locale.text(
                "Recruiting a collaborator Bot…",
                "正在创建新的协作 Bot…",
                "正在建立新的協作 Bot…",
            )
        } else {
            locale.text(
                "Created a collaborator Bot",
                "已创建协作 Bot",
                "已建立協作 Bot",
            )
        }
    } else if lower.contains("bot_message_peer") {
        if running {
            locale.text(
                "Checking in with a teammate Bot…",
                "正在联系其他协作 Bot…",
                "正在聯繫其他協作 Bot…",
            )
        } else {
            locale.text(
                "Coordinated with a teammate Bot",
                "已与其他协作 Bot 沟通",
                "已與其他協作 Bot 溝通",
            )
        }
    } else if lower.contains("bot_item_list") {
        if running {
            locale.text(
                "Checking your work items…",
                "正在查看工作事项列表…",
                "正在檢視工作事項清單…",
            )
        } else {
            locale.text(
                "Checked work items",
                "已查看工作事项列表",
                "已檢視工作事項清單",
            )
        }
    } else if lower.contains("bot_item_get") {
        if running {
            locale.text(
                "Checking work item details…",
                "正在查看工作事项详情…",
                "正在檢視工作事項詳情…",
            )
        } else {
            locale.text(
                "Checked work item details",
                "已查看工作事项详情",
                "已檢視工作事項詳情",
            )
        }
    } else if lower.contains("bot_item_upsert") {
        if running {
            locale.text(
                "Updating your work item list…",
                "正在更新工作事项…",
                "正在更新工作事項…",
            )
        } else {
            locale.text("Updated work item", "已更新工作事项", "已更新工作事項")
        }
    } else if lower.contains("bot_watch_pr") {
        if running {
            locale.text(
                "Setting up PR monitoring…",
                "正在设置 PR 盯盘…",
                "正在設定 PR 追蹤…",
            )
        } else {
            locale.text("Set up PR monitoring", "已开启 PR 盯盘", "已開啟 PR 追蹤")
        }
    } else if lower.contains("bot_topic_list") {
        if running {
            locale.text(
                "Checking your direct topics…",
                "正在查看直聊话题列表…",
                "正在檢視直聊話題清單…",
            )
        } else {
            locale.text(
                "Checked direct topics",
                "已查看直聊话题列表",
                "已檢視直聊話題清單",
            )
        }
    } else if lower.contains("bot_topic_create") {
        if running {
            locale.text(
                "Opening a parallel side topic…",
                "正在新开一个并行旁聊…",
                "正在新開一個並行旁聊…",
            )
        } else {
            locale.text(
                "Opened a parallel side topic",
                "已新开并行旁聊",
                "已新開並行旁聊",
            )
        }
    } else if lower.contains("bot_topic_rename") {
        if running {
            locale.text(
                "Renaming a direct topic…",
                "正在重命名直聊话题…",
                "正在重新命名直聊話題…",
            )
        } else {
            locale.text(
                "Renamed direct topic",
                "已重命名直聊话题",
                "已重新命名直聊話題",
            )
        }
    } else if lower.contains("bot_topic_archive") {
        if running {
            locale.text(
                "Updating side topic archive status…",
                "正在更新旁聊归档状态…",
                "正在更新旁聊封存狀態…",
            )
        } else {
            locale.text(
                "Updated side topic archive status",
                "已更新旁聊归档状态",
                "已更新旁聊封存狀態",
            )
        }
    } else if lower.starts_with("browser_") || lower.contains("_browser_") {
        if running {
            locale.text(
                "Browsing the web page…",
                "正在查看网页内容…",
                "正在檢視網頁內容…",
            )
        } else {
            locale.text("Checked the web page", "已查看网页内容", "已檢視網頁內容")
        }
    } else if lower.starts_with("phone_") || lower.contains("_phone_") {
        if running {
            locale.text(
                "Checking the phone screen…",
                "正在查看手机画面…",
                "正在檢視手機畫面…",
            )
        } else {
            locale.text(
                "Checked the phone screen",
                "已查看手机画面",
                "已檢視手機畫面",
            )
        }
    } else if lower.contains("read") || lower.contains("view_file") || lower.contains("cat") {
        if running {
            locale.text("Reading files…", "正在查阅相关文件…", "正在查閱相關檔案…")
        } else {
            locale.text("Read files", "已查阅相关文件", "已查閱相關檔案")
        }
    } else if lower.contains("search") || lower.contains("grep") || lower.contains("find") {
        if running {
            locale.text(
                "Searching for details…",
                "正在检索相关线索…",
                "正在檢索相關線索…",
            )
        } else {
            locale.text("Finished searching", "已完成内容检索", "已完成內容檢索")
        }
    } else if lower.contains("edit") || lower.contains("write") || lower.contains("replace") {
        if running {
            locale.text(
                "Updating notes or files…",
                "正在整理并写入内容…",
                "正在整理並寫入內容…",
            )
        } else {
            locale.text("Saved updates", "已完成内容更新", "已完成內容更新")
        }
    } else if lower.contains("bash") || lower.contains("command") || lower.contains("shell") {
        if running {
            locale.text(
                "Running a quick check…",
                "正在运行一条检查命令…",
                "正在執行一條檢查命令…",
            )
        } else {
            locale.text("Ran a check command", "已完成命令检查", "已完成命令檢查")
        }
    } else {
        let cleaned = clean_bot_tool_label(raw, summary);
        return Some(if running {
            locale.text_filled(
                "Working on {label}…",
                "正在处理 {label}…",
                "正在處理 {label}…",
                &[("label", cleaned)],
            )
        } else {
            locale.text_filled(
                "Finished {label}",
                "已完成 {label}",
                "已完成 {label}",
                &[("label", cleaned)],
            )
        });
    };

    Some(friendly.to_string())
}

/// Normalizes a raw tool/command detail line for compact single-line display.
pub fn clean_bot_activity_detail(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('{')
        || trimmed.starts_with('[')
        || trimmed.starts_with("Agent-delegation_")
        || trimmed.starts_with("Embedded-browser_")
        || trimmed.starts_with("Phone-virtual-screen_")
    {
        return None;
    }
    let single_line = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut chars = single_line.chars();
    for _ in 0..64 {
        if let Some(ch) = chars.next() {
            out.push(ch);
        } else {
            return Some(out);
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    Some(out)
}

fn tool_status_to_bot_activity_state(status: ToolCallStatus) -> BotToolActivityState {
    match status {
        ToolCallStatus::Started | ToolCallStatus::Progress => BotToolActivityState::Running,
        ToolCallStatus::Completed => BotToolActivityState::Completed,
        ToolCallStatus::Failed => BotToolActivityState::Failed,
    }
}

/// Collects humanized tool and background-worker activity for the current open
/// turn so Bot chats on Desktop and Mobile can surface the latest activity
/// directly inside the top Bot name capsule with full details on demand.
pub fn collect_bot_turn_tool_activities(
    timeline: &[TimelineItem],
    active_workers: &[BotWorkerSummary],
    locale: Locale,
) -> TurnToolActivitySummary {
    let turn_start = timeline
        .iter()
        .rposition(|item| matches!(item.payload, TimelinePayload::UserMessage(_)))
        .map(|idx| idx + 1)
        .unwrap_or(0);
    let turn_key = turn_start
        .checked_sub(1)
        .and_then(|idx| timeline.get(idx))
        .map(|item| item.sequence)
        .unwrap_or(0);

    let mut items: Vec<BotToolActivityRow> = Vec::new();
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    let mut latest_item_index: Option<usize> = None;

    let mut upsert = |row: BotToolActivityRow| {
        if let Some(&pos) = index_by_key.get(&row.key) {
            items[pos] = row;
            latest_item_index = Some(pos);
        } else {
            let pos = items.len();
            index_by_key.insert(row.key.clone(), pos);
            items.push(row);
            latest_item_index = Some(pos);
        }
    };

    for item in &timeline[turn_start..] {
        match &item.payload {
            TimelinePayload::ToolCall(tc) => {
                let state = tool_status_to_bot_activity_state(tc.status);
                let Some(label) = humanize_bot_tool_activity(
                    &tc.tool_name,
                    &tc.summary,
                    state == BotToolActivityState::Running,
                    locale,
                ) else {
                    continue;
                };
                let key = if tc.tool_call_id.trim().is_empty() {
                    format!("tool-seq:{}", item.sequence)
                } else {
                    format!("tool:{}", tc.tool_call_id)
                };
                let detail = clean_bot_activity_detail(&tc.summary)
                    .or_else(|| {
                        tc.input_summary
                            .as_deref()
                            .and_then(clean_bot_activity_detail)
                    })
                    .filter(|d| !d.eq_ignore_ascii_case(tc.tool_name.trim()) && d != &label);
                upsert(BotToolActivityRow {
                    key,
                    label,
                    detail,
                    state,
                });
            }
            TimelinePayload::Command(cmd) => {
                let state = match cmd.status {
                    CommandStatus::Started => BotToolActivityState::Running,
                    CommandStatus::Completed => BotToolActivityState::Completed,
                    CommandStatus::Failed => BotToolActivityState::Failed,
                };
                let label = match state {
                    BotToolActivityState::Running => locale
                        .text(
                            "Running a command…",
                            "正在执行终端命令…",
                            "正在執行終端命令…",
                        )
                        .to_string(),
                    BotToolActivityState::Completed => locale
                        .text("Ran a command", "已执行终端命令", "已執行終端命令")
                        .to_string(),
                    BotToolActivityState::Failed => locale
                        .text(
                            "Command ran into an issue",
                            "终端命令执行失败",
                            "終端命令執行失敗",
                        )
                        .to_string(),
                };
                let key = item
                    .provider_correlation_id
                    .as_deref()
                    .map(|c| format!("cmd-corr:{c}"))
                    .unwrap_or_else(|| format!("cmd:{}", cmd.command.trim()));
                upsert(BotToolActivityRow {
                    key,
                    label,
                    detail: clean_bot_activity_detail(&cmd.command),
                    state,
                });
            }
            TimelinePayload::FileOperation(op) => {
                let label = match op.operation {
                    FileOperationKind::Read => {
                        locale.text("Read a file", "已查阅文件", "已查閱檔案")
                    }
                    FileOperationKind::Write => {
                        locale.text("Wrote a file", "已写入文件", "已寫入檔案")
                    }
                    FileOperationKind::Edit => {
                        locale.text("Updated a file", "已修改文件", "已修改檔案")
                    }
                    FileOperationKind::Delete => {
                        locale.text("Removed a file", "已删除文件", "已刪除檔案")
                    }
                    FileOperationKind::Move => {
                        locale.text("Moved a file", "已移动文件", "已移動檔案")
                    }
                }
                .to_string();
                let basename = Path::new(op.path.trim())
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
                    .or_else(|| clean_bot_activity_detail(&op.path));
                let key = format!("file:{:?}:{}", op.operation, op.path.trim());
                upsert(BotToolActivityRow {
                    key,
                    label,
                    detail: basename,
                    state: BotToolActivityState::Completed,
                });
            }
            TimelinePayload::WebSearch(ws) => {
                let state = tool_status_to_bot_activity_state(ws.status);
                let label = match state {
                    BotToolActivityState::Running => locale
                        .text(
                            "Searching the web…",
                            "正在检索网页信息…",
                            "正在檢索網頁資訊…",
                        )
                        .to_string(),
                    BotToolActivityState::Completed => locale
                        .text("Searched the web", "已检索网页信息", "已檢索網頁資訊")
                        .to_string(),
                    BotToolActivityState::Failed => locale
                        .text("Web search failed", "网页检索失败", "網頁檢索失敗")
                        .to_string(),
                };
                upsert(BotToolActivityRow {
                    key: format!("search:{}", ws.query.trim()),
                    label,
                    detail: clean_bot_activity_detail(&ws.query),
                    state,
                });
            }
            TimelinePayload::ImageGeneration(img) => {
                let state = tool_status_to_bot_activity_state(img.status);
                let label = match state {
                    BotToolActivityState::Running => locale
                        .text(
                            "Generating an image…",
                            "正在生成图片素材…",
                            "正在生成圖片素材…",
                        )
                        .to_string(),
                    BotToolActivityState::Completed => locale
                        .text("Generated an image", "已生成图片素材", "已生成圖片素材")
                        .to_string(),
                    BotToolActivityState::Failed => locale
                        .text("Image generation failed", "图片生成失败", "圖片生成失敗")
                        .to_string(),
                };
                upsert(BotToolActivityRow {
                    key: format!("image:{}", item.id.as_str()),
                    label,
                    detail: clean_bot_activity_detail(&img.summary),
                    state,
                });
            }
            TimelinePayload::Collaboration(collab) => {
                let state = tool_status_to_bot_activity_state(collab.status);
                let label = match state {
                    BotToolActivityState::Running => locale
                        .text(
                            "Coordinating with a background Agent…",
                            "正在与协作 Agent 联动…",
                            "正在與協作 Agent 聯動…",
                        )
                        .to_string(),
                    BotToolActivityState::Completed => locale
                        .text(
                            "Coordinated with a background Agent",
                            "已与协作 Agent 完成联动",
                            "已與協作 Agent 完成聯動",
                        )
                        .to_string(),
                    BotToolActivityState::Failed => locale
                        .text(
                            "Agent coordination ran into an issue",
                            "协作 Agent 处理遇到问题",
                            "協作 Agent 處理遇到問題",
                        )
                        .to_string(),
                };
                let key = collab
                    .delegation_id
                    .as_ref()
                    .map(|id| format!("collab:{}", id.as_str()))
                    .unwrap_or_else(|| format!("collab-seq:{}", item.sequence));
                upsert(BotToolActivityRow {
                    key,
                    label,
                    detail: collab
                        .agent_label
                        .as_deref()
                        .and_then(clean_bot_activity_detail)
                        .or_else(|| clean_bot_activity_detail(&collab.summary)),
                    state,
                });
            }
            _ => {}
        }
    }

    for worker in active_workers {
        let title = worker.title.trim();
        let label = if title.is_empty() {
            locale
                .text(
                    "Background Agent is working…",
                    "后台工程 Agent 正在执行任务…",
                    "後台工程 Agent 正在執行任務…",
                )
                .to_string()
        } else {
            locale.text_filled(
                "Background Agent: {title}",
                "后台 Agent 处理中：{title}",
                "後台 Agent 處理中：{title}",
                &[("title", title.to_string())],
            )
        };
        upsert(BotToolActivityRow {
            key: format!("worker:{}", worker.delegation_id.as_str()),
            label,
            detail: clean_bot_activity_detail(&worker.status),
            state: BotToolActivityState::Running,
        });
    }

    let running_count = items
        .iter()
        .filter(|r| r.state == BotToolActivityState::Running)
        .count();
    let failed_count = items
        .iter()
        .filter(|r| r.state == BotToolActivityState::Failed)
        .count();

    TurnToolActivitySummary {
        turn_key,
        items,
        running_count,
        failed_count,
        latest_item_index,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_color_has_valid_palette_and_no_trailing_ellipsis_in_labels() {
        for color in BotAvatarColor::ALL {
            let p = bot_color_palette(color);
            assert_eq!(p.color, color);
            assert_eq!(p.needs_light_stroke, color.is_dark());
            assert!(p.tile_hex.starts_with('#') && p.tile_hex.len() == 7);
            assert!(!p.label.ends_with('…') && !p.label.ends_with("..."));
        }
        for template in BotTemplateId::ALL {
            let label = bot_template_label(template);
            assert!(!label.ends_with('…') && !label.ends_with("..."));
        }
        for outfit in BotOutfitId::ALL {
            let path = bot_outfit_svg_path(outfit);
            assert!(path.starts_with("bots/outfits/"));
            assert!(bot_svg_markup(path).is_some(), "missing {path}");
        }
        let mut distinct_expr_paths = std::collections::HashSet::new();
        for expr in [
            BotExpressionState::Idle,
            BotExpressionState::Working,
            BotExpressionState::NeedsYou,
            BotExpressionState::Waiting,
            BotExpressionState::Paused,
            BotExpressionState::Celebration,
        ] {
            let path = bot_expression_svg_path(expr);
            distinct_expr_paths.insert(path);
            assert!(bot_svg_markup(path).is_some(), "missing {path}");
        }
        assert_eq!(distinct_expr_paths.len(), 6);

        let reduced = BotAvatarMotionHint::for_state(BotExpressionState::Celebration, true);
        assert!(!reduced.allow_hover_blink);
        assert!(!reduced.allow_completion_pulse);

        let full = BotAvatarMotionHint::for_state(BotExpressionState::Celebration, false);
        assert!(full.allow_hover_blink);
        assert!(full.allow_completion_pulse);
    }

    #[test]
    fn localized_bot_labels_cover_all_shipped_locales() {
        let locales = [
            Locale::En,
            Locale::ZhCn,
            Locale::ZhTw,
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        for locale in locales {
            for expr in [
                BotExpressionState::Idle,
                BotExpressionState::Working,
                BotExpressionState::NeedsYou,
                BotExpressionState::Waiting,
                BotExpressionState::Paused,
                BotExpressionState::Celebration,
            ] {
                let label = bot_expression_label_for_locale(expr, locale);
                assert!(!label.is_empty());
                assert!(!label.ends_with('…') && !label.ends_with("..."));
            }
            for template in BotTemplateId::ALL {
                let label = bot_template_label_for_locale(template, locale);
                assert!(!label.is_empty());
                if locale != Locale::En {
                    assert_ne!(
                        label,
                        bot_template_label(template),
                        "{locale:?} {template:?}"
                    );
                }
            }
            for style in [
                BotReplyStyle::Concise,
                BotReplyStyle::WarmDetailed,
                BotReplyStyle::BulletPoints,
                BotReplyStyle::ChattyBurst,
            ] {
                let label = bot_reply_style_label_for_locale(style, locale);
                assert!(!label.is_empty());
                if locale != Locale::En {
                    assert_ne!(label, bot_reply_style_label(style), "{locale:?} {style:?}");
                }
            }
            for preset in [
                BotAutonomyPreset::Cautious,
                BotAutonomyPreset::StandardEngineering,
                BotAutonomyPreset::HighAutonomy,
            ] {
                let label = bot_autonomy_label_for_locale(preset, locale);
                assert!(!label.is_empty());
                if locale != Locale::En {
                    assert_ne!(label, bot_autonomy_label(preset), "{locale:?} {preset:?}");
                }
            }
            for policy in [
                BotExecutionPolicy::DelegateCodeWork,
                BotExecutionPolicy::DirectInWorkspace {
                    project_id: vibex_core::ProjectId::new(),
                },
            ] {
                let label = bot_execution_policy_label_for_locale(policy.clone(), locale);
                assert!(!label.is_empty());
                if locale != Locale::En {
                    assert_ne!(
                        label,
                        bot_execution_policy_label(policy.clone()),
                        "{locale:?} {policy:?}"
                    );
                }
            }
            for (key, english) in [
                ("today_18", "Today 18:00"),
                ("in_3h", "In 3 hours"),
                ("tomorrow_9", "Tomorrow 09:00"),
                ("next_monday_9", "Next Monday 09:00"),
            ] {
                let label = bot_snooze_preset_label_for_locale(key, english, locale);
                assert!(!label.is_empty());
                if locale != Locale::En {
                    assert_ne!(label, english, "{locale:?} {key}");
                }
            }
        }
    }

    #[test]
    fn turn_tool_activity_latest_headline_picks_single_latest_item() {
        let make_item = |seq: i64, payload: TimelinePayload| {
            let kind = match &payload {
                TimelinePayload::UserMessage(_) => vibex_core::TimelineItemKind::UserMessage,
                TimelinePayload::ToolCall(_) => vibex_core::TimelineItemKind::ToolCall,
                _ => vibex_core::TimelineItemKind::SystemNotice,
            };
            TimelineItem {
                id: vibex_core::TimelineItemId::new(),
                session_id: vibex_core::VibexSessionId::new(),
                sequence: seq,
                timestamp_ms: seq * 1_000,
                source: vibex_core::TimelineSource::Agent,
                kind,
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: vibex_core::TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Summary,
                payload,
            }
        };

        // 1. Multiple completed tools: latest_headline returns ONLY the single latest
        //    activity label (never a "Completed N steps" aggregate), and count badge shows total.
        let timeline = vec![
            make_item(
                1,
                TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "Check phone".into(),
                    ..Default::default()
                }),
            ),
            make_item(
                2,
                TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
                    tool_call_id: "tc-1".into(),
                    tool_name: "vibex_react".into(),
                    status: ToolCallStatus::Completed,
                    summary: "React".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            make_item(
                3,
                TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
                    tool_call_id: "tc-2".into(),
                    tool_name: "phone_observe".into(),
                    status: ToolCallStatus::Completed,
                    summary: "Observe phone".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
        ];
        let summary = collect_bot_turn_tool_activities(&timeline, &[], Locale::ZhCn);
        assert_eq!(summary.items.len(), 2);
        assert_eq!(
            summary.latest_headline(false, Locale::ZhCn),
            "已查看手机画面"
        );
        assert_eq!(summary.count_badge_text().as_deref(), Some("2"));

        // 2. Multiple running tools: latest_headline picks only the single latest running label.
        let running_timeline = vec![
            make_item(
                1,
                TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "Inspect".into(),
                    ..Default::default()
                }),
            ),
            make_item(
                2,
                TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
                    tool_call_id: "tc-1".into(),
                    tool_name: "read_file".into(),
                    status: ToolCallStatus::Started,
                    summary: "Cargo.toml".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            make_item(
                3,
                TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
                    tool_call_id: "tc-2".into(),
                    tool_name: "phone_observe".into(),
                    status: ToolCallStatus::Started,
                    summary: "Screen".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
        ];
        let running = collect_bot_turn_tool_activities(&running_timeline, &[], Locale::ZhCn);
        assert_eq!(running.running_count, 2);
        assert_eq!(
            running.latest_headline(true, Locale::ZhCn),
            "正在查看手机画面…"
        );
        assert_eq!(running.count_badge_text().as_deref(), Some("0/2"));

        // 3. No items yet: shows thinking copy while working, empty when idle.
        let empty = TurnToolActivitySummary::default();
        assert_eq!(
            empty.latest_headline(true, Locale::ZhCn),
            "正在思考并梳理回复…"
        );
        assert_eq!(empty.latest_headline(false, Locale::ZhCn), "");
        assert_eq!(empty.count_badge_text(), None);
    }
}
