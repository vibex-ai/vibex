//! Center IM chat stage for Direct Bot conversations, Multi-Bot Group Rooms,
//! and the inline `To:` New Group composer, rendered in Native Shell (`nsh`).

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use nsh_base::{button, input};
use nsh_core::{LineHeight, prelude::*};
use vibex_bot::{
    BotRoomDraftAudience, BotRoomMember, build_smart_snooze_presets, preview_room_draft_audience,
};
use vibex_core::{
    AgentMessagePhase, BotAvatar, BotAvatarColor, BotAvatarKind, BotBtwResponse,
    BotExpressionState, BotId, BotInboxMarkState, BotItemId, BotItemStatus, BotLiveCoPilotMode,
    BotLiveSummary, BotManagedSessionState, BotNeedsYouEntry, BotOfferCard, BotRoomMessage,
    BotRoomReplyMode, BotRoomSenderKind, BotSoulDriftResolution, BotStatusSnapshot,
    BotTimelineEventKind, BotTimelineEventPayload, BotWorkerSummary, CommandStatus,
    ElicitationRequest, ElicitationResolution, FileOperationKind, MessageAttachment,
    PlanStepPayload, PlanStepStatus, ProjectId, QualifiedBotRef, SessionRuntimeSelectionStatus,
    TimelineItem, TimelinePayload, ToolCallStatus, UiSurfaceId, UserMessagePayload,
    VIBEX_USE_REACTION_CORRELATION_PREFIX, VibexSessionId, bot_live_codes, is_bot_quiet_reply,
    is_hidden_system_user_message, is_potential_bot_quiet_prefix, parse_live_summary_notice,
    split_bot_message_bubbles, split_bot_message_bubbles_streaming, unix_timestamp_ms,
};

use vibex_ui::{
    agent::ElicitationFormDraft,
    bot_avatar::{AvatarMood, AvatarMotionState, GazeTarget},
    inline_token::KnownInlineEntity,
    ui_surface::{ResolvedUiSurface, UiSurfaceFormState, resolve_session_ui_surfaces},
};

use crate::{
    avatar::{
        AvatarLiveClock, bot_avatar_circle, bot_avatar_live_passive,
        bot_avatar_live_passive_motion, bot_group_avatar,
    },
    bridge::{
        BotBrandIcon, BotComposerQueueItem, BotRoomStreamingReply, BotSpaceAppearance,
        BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot, OverlayDismissScope,
    },
    composer_extras::{
        BotComposerInlineAttachmentState, BotMentionCandidate, BotSlashCommandKind,
        ComposerHistoryState, ComposerPopoverMode, INLINE_ATTACHMENT_MAX_PILL_WIDTH,
        INLINE_ATTACHMENT_MIN_PILL_WIDTH, INLINE_ATTACHMENT_OVERLAY_BLEED_X,
        apply_mention_insertion, composer_attachment_key, detect_composer_popover,
        filter_mention_candidates, filter_slash_commands, layout_inline_composer_attachments,
        render_composer_action_buttons, render_composer_queue_tray,
        render_inline_composer_attachments_overlay, render_mention_popover_card,
        render_slash_popover_card,
    },
    controls::{
        badge_pill, direct_topic_display_title, format_message_count, format_session_timestamp,
        format_time_hm, gradient_button, home_session_display_label, icon_btn,
        is_default_bot_home_title, pill_button,
    },
    forms::{
        humanize_permission_card, humanize_tool_activity, render_bot_elicitation_card,
        render_bot_ui_surface_card,
    },
    icons,
    inline_token::{
        BotTokenVisual, build_referenced_inline_context, extract_room_user_message_attachments,
        render_bot_markdown_with_tokens, render_user_message_thumbnail_strip,
        render_user_message_with_tokens_and_attachments, shift_inline_attachment_offsets,
        trim_message_preserving_inline_offsets,
    },
    runtime_picker::{
        BotRuntimePickerSignals, BotRuntimeSummary, render_brand_icon, render_runtime_popover_card,
        resolve_effective_selection, resolve_runtime_summary_icon, runtime_status_badge,
        summarize_runtime,
    },
    sidebar::clamp_menu_position,
    theme::{BotPalette, SpaceTheme, avatar_color_label, bot_palette, contrast_fg, with_alpha},
};

/// State for the floating localized context menu opened by right-clicking a
/// chat message bubble in either Direct Bot chat or a Multi-Bot Group Room.
#[derive(Clone)]
pub struct BubbleContextMenuState {
    pub x: f32,
    pub y: f32,
    pub sender_label: String,
    pub quote_excerpt: String,
    pub full_text: String,
    pub selected_text: String,
    pub text_ref: Option<ElementRef>,
}

impl PartialEq for BubbleContextMenuState {
    fn eq(&self, other: &Self) -> bool {
        self.x == other.x
            && self.y == other.y
            && self.sender_label == other.sender_label
            && self.quote_excerpt == other.quote_excerpt
            && self.full_text == other.full_text
            && self.selected_text == other.selected_text
            && self.text_ref.is_some() == other.text_ref.is_some()
    }
}

fn render_bubble_menu_row(
    label: impl Into<String>,
    icon: nsh_core::element::ImageSrc,
    shortcut: Option<&'static str>,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let mut row = button()
        .on_press(on_press)
        .w_full()
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .cursor_pointer()
        .hover(move |s| s.bg(theme.surface_hover))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    svg(icon)
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(label.into())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );
    if let Some(hint) = shortcut {
        row = row.child(
            text(hint)
                .flex_shrink_0()
                .text_size(px(10.5))
                .text_color(theme.fg_muted),
        );
    }
    row
}

/// Independent overlay layer mounted inside `BotMainRoot` for the localized
/// message-bubble right-click menu (`Reply`, `Copy` / `Copy selection`,
/// `Select all`), using sibling backdrop + menu card so clicks inside the menu
/// never bubble to the dismiss backdrop.
pub(crate) fn render_bubble_context_menu_overlay(
    snapshot: Signal<BotSpaceSnapshot>,
    bridge: Arc<BotSpaceBridge>,
    bubble_context_menu: Signal<Option<BubbleContextMenuState>>,
    stage_size: Signal<(f32, f32)>,
    reply_quote: Signal<Option<(String, String)>>,
) -> impl IntoElement + use<> {
    dynamic(move || {
        let Some(menu_state) = bubble_context_menu.get() else {
            return view().into_element();
        };
        let snap = snapshot.get_untracked();
        let theme = SpaceTheme::from_snapshot(&snap);
        let locale = snap.locale;

        let has_reply = !menu_state.quote_excerpt.trim().is_empty();
        let has_selection = !menu_state.selected_text.trim().is_empty();
        let has_full = !menu_state.full_text.trim().is_empty();
        let has_select_all = menu_state.text_ref.is_some() && has_full;

        let row_count = usize::from(has_reply)
            + if has_selection {
                2
            } else {
                usize::from(has_full)
            }
            + usize::from(has_select_all);
        if row_count == 0 {
            return view().into_element();
        }

        let menu_w = 188.0_f32;
        let estimated_h = 16.0 + (row_count as f32) * 32.0;
        let (sw, sh) = stage_size.get_untracked();
        let (left_px, top_px) = clamp_menu_position(
            menu_state.x + 2.0,
            menu_state.y + 2.0,
            menu_w,
            estimated_h.min(sh - 16.0).max(64.0),
            sw.max(240.0),
            sh.max(200.0),
        );

        let backdrop = view()
            .absolute()
            .inset(px(0.0))
            .on_press_down(move |_ev: &PressEvent| bubble_context_menu.set(None))
            .on_context_menu(move |_ev: &ContextMenuEvent| bubble_context_menu.set(None));

        let mut card = view()
            .absolute()
            .left(px(left_px))
            .top(px(top_px))
            .z_index(1)
            .w(px(menu_w))
            .p(px(6.0))
            .rounded(px(12.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border)
            .shadow_xl()
            .gap(px(2.0))
            .on_press_down(|_ev: &PressEvent| {})
            .on_press(|_ev: &PressEvent| {})
            .on_context_menu(|_ev: &ContextMenuEvent| {});

        if has_reply {
            let sender = menu_state.sender_label.clone();
            let excerpt = menu_state.quote_excerpt.clone();
            card = card.child(render_bubble_menu_row(
                locale.tr("Reply", "回复", "回覆"),
                icons::reply(),
                None,
                theme,
                move || {
                    reply_quote.set(Some((sender.clone(), excerpt.clone())));
                    bubble_context_menu.set(None);
                },
            ));
        }

        let copy_shortcut = if cfg!(target_os = "macos") {
            "⌘C"
        } else {
            "Ctrl+C"
        };
        let select_all_shortcut = if cfg!(target_os = "macos") {
            "⌘A"
        } else {
            "Ctrl+A"
        };

        if has_selection {
            let sel_txt = menu_state.selected_text.clone();
            let b_sel = bridge.clone();
            card = card.child(render_bubble_menu_row(
                locale.tr("Copy selection", "复制选中", "複製選取"),
                icons::copy(),
                Some(copy_shortcut),
                theme,
                move || {
                    b_sel.send(BotSpaceCommand::CopyText(sel_txt.clone()));
                    bubble_context_menu.set(None);
                },
            ));
            if has_full {
                let full_txt = menu_state.full_text.clone();
                let b_full = bridge.clone();
                card = card.child(render_bubble_menu_row(
                    locale.tr("Copy message", "复制全文", "複製全文"),
                    icons::copy(),
                    None,
                    theme,
                    move || {
                        b_full.send(BotSpaceCommand::CopyText(full_txt.clone()));
                        bubble_context_menu.set(None);
                    },
                ));
            }
        } else if has_full {
            let full_txt = menu_state.full_text.clone();
            let b_copy = bridge.clone();
            card = card.child(render_bubble_menu_row(
                locale.tr("Copy", "复制", "複製"),
                icons::copy(),
                Some(copy_shortcut),
                theme,
                move || {
                    b_copy.send(BotSpaceCommand::CopyText(full_txt.clone()));
                    bubble_context_menu.set(None);
                },
            ));
        }

        if let Some(text_ref) = menu_state.text_ref
            && has_full
        {
            card = card.child(render_bubble_menu_row(
                locale.tr("Select all", "全选", "全選"),
                icons::list_checks(),
                Some(select_all_shortcut),
                theme,
                move || {
                    bubble_context_menu.set(None);
                    text_ref.select_all();
                },
            ));
        }

        view()
            .absolute()
            .inset(px(0.0))
            .z_index(40)
            .child(backdrop)
            .child(card)
            .into_element()
    })
}

#[allow(clippy::too_many_arguments)]
fn attach_bubble_context_menu(
    bubble: View,
    msg_key: String,
    sender_label: String,
    quote_excerpt: String,
    full_text: String,
    bubble_selections: Stored<HashMap<String, String>>,
    bubble_context_menu: Signal<Option<BubbleContextMenuState>>,
    bridge: Arc<BotSpaceBridge>,
) -> View {
    let sel_ref = element_ref();
    let key_sel = msg_key.clone();
    let key_ctx = msg_key;
    let bridge_sel = bridge.clone();
    bubble
        .selectable(true)
        .element_ref(&sel_ref)
        .on_text_selection_change(move |ev: &TextSelectionEvent| {
            bubble_selections.with(|map| {
                if ev.text.is_empty() {
                    map.remove(&key_sel);
                } else {
                    map.insert(key_sel.clone(), ev.text.clone());
                }
            });
            bridge_sel.set_active_bubble_selection(&key_sel, &ev.text);
        })
        .on_context_menu(move |ev: &ContextMenuEvent| {
            bridge.dismiss_overlays(OverlayDismissScope::Sidebar);
            let selected_text =
                bubble_selections.with(|map| map.get(&key_ctx).cloned().unwrap_or_default());
            bubble_context_menu.set(Some(BubbleContextMenuState {
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                sender_label: sender_label.clone(),
                quote_excerpt: quote_excerpt.clone(),
                full_text: full_text.clone(),
                selected_text,
                text_ref: Some(sel_ref),
            }));
        })
}

fn content_max_w_length(appearance: &BotSpaceAppearance) -> Length {
    match appearance.resolved_content_max_width() {
        Some(w) => Length::from(px(w)),
        None => Length::from(relative(1.0)),
    }
}

fn bot_bubble_max_w_length(appearance: &BotSpaceAppearance) -> Length {
    match appearance.bot_bubble_max_width() {
        Some(w) => Length::from(px(w)),
        None => Length::from(percentage(0.86)),
    }
}

fn user_bubble_max_w_length(appearance: &BotSpaceAppearance) -> Length {
    match appearance.user_bubble_max_width() {
        Some(w) => Length::from(px(w)),
        None => Length::from(percentage(0.76)),
    }
}

/// Composer layout geometry constants aligned with the desktop project session
/// composer (`apps/desktop/src/app.rs`).
const BOT_COMPOSER_SLIM_HORIZONTAL_PADDING: f32 = 10.0;
const BOT_COMPOSER_SURFACE_BORDER: f32 = 2.0;
const BOT_COMPOSER_SLIM_ROW_GAP: f32 = 6.0;
const BOT_COMPOSER_SLIM_INPUT_MIN_HEIGHT: f32 = 32.0;
const BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT: f32 = 34.0;
const BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT: f32 = 80.0;
const BOT_COMPOSER_FULL_INPUT_MAX_HEIGHT: f32 = 220.0;
const BOT_COMPOSER_INPUT_HORIZONTAL_PADDING: f32 = 6.0;
const BOT_COMPOSER_SLIM_INPUT_VERTICAL_PADDING: f32 = 6.0;
const BOT_COMPOSER_FULL_INPUT_VERTICAL_PADDING: f32 = 3.0;
/// Explicit line-height multiple used in Full mode so wrapped lines and
/// overlaid inline attachment pills share identical, font-independent vertical
/// geometry (`13.5 * 1.6 = 21.6pt` at 1.0 font scale, matching project sessions).
const BOT_COMPOSER_FULL_LINE_HEIGHT_MULTIPLE: f32 = 1.6;
/// Horizontal text inset subtracted from the `input()` frame width before
/// measuring single-line fit: left + right padding (`2 * 6px`) plus a 2px
/// caret and subpixel rounding safety margin.
const BOT_COMPOSER_INPUT_TEXT_INSET: f32 = 2.0 * BOT_COMPOSER_INPUT_HORIZONTAL_PADDING + 2.0;
const BOT_COMPOSER_INPUT_FONT_SIZE: f32 = 13.5;
const BOT_COMPOSER_SLIM_DIRECT_LEADING_WIDTH: f32 = 60.0;
const BOT_COMPOSER_SLIM_ROOM_LEADING_WIDTH: f32 = 28.0;
const BOT_COMPOSER_SLIM_RUNTIME_CHIP_MAX_WIDTH: f32 = 260.0;
const BOT_COMPOSER_SLIM_PRIMARY_ACTION_WIDTH: f32 = 32.0;
const BOT_COMPOSER_SLIM_DUAL_ACTION_WIDTH: f32 = 65.0;
const BOT_COMPOSER_SLIM_STATUS_BADGE_WIDTH: f32 = 96.0;
const BOT_COMPOSER_SLIM_TAB_PILL_WIDTH: f32 = 36.0;

/// How much room a Bot chat composer gives itself (mirrors desktop project
/// session `ComposerDensity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BotComposerDensity {
    /// Single-row pill for a draft (and predicted placeholder) that fits on one line.
    Slim,
    /// Expanded multi-row card with bottom toolbar once content wraps past one
    /// line, contains a newline, or carries attachments / a reply quote.
    Full,
}

/// User override for Bot chat composer density (mirrors desktop session Slim/Full modes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)]
enum BotComposerDensityPref {
    #[default]
    Auto,
    ForceSlim,
    ForceFull,
}

/// Measured composer surface and Slim-bar input widths for one Bot chat stage.
///
/// Mirrors `apps/desktop/src/app.rs`: only measurements taken while `input()`
/// was actually laid out in Slim mode feed `slim_input_width`, so switching to
/// the wider Full card never feeds a wider width back into the density probe
/// and causes `Slim <-> Full` oscillation.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct BotComposerGeometry {
    surface_width: f32,
    /// `(surface_width, input_width)` recorded while `input()` was laid out in Slim mode.
    slim_input_width: Option<(f32, f32)>,
    /// Slim input width observed before the first `surface_width` arrived.
    pending_slim_input_width: Option<f32>,
    /// Ground-truth wrap cap calibrated when `input().on_content_size_change`
    /// observes multiline wrapping while laid out in Slim mode:
    /// `(surface_width, font_spec_hash, max_single_line_width)`.
    slim_wrap_cap: Option<(f32, u64, f32)>,
}

impl BotComposerGeometry {
    fn record_surface_width(&mut self, width: f32) -> bool {
        if width <= 1.0 || (self.surface_width - width).abs() <= 0.5 {
            return false;
        }
        let was_unmeasured = self.surface_width <= 1.0;
        self.surface_width = width;
        self.slim_wrap_cap = None;
        if was_unmeasured && let Some(pending) = self.pending_slim_input_width.take() {
            self.slim_input_width = Some((width, pending));
        } else {
            self.pending_slim_input_width = None;
        }
        true
    }

    fn record_slim_input_width(&mut self, input_width: f32) -> bool {
        if input_width <= 1.0 {
            return false;
        }
        if self.surface_width <= 1.0 {
            self.pending_slim_input_width = Some(input_width);
            return false;
        }
        self.pending_slim_input_width = None;
        let next = (self.surface_width, input_width);
        if let Some((prev_surface, prev_input)) = self.slim_input_width
            && (prev_surface - next.0).abs() <= 0.5
            && (prev_input - next.1).abs() <= 0.5
        {
            return false;
        }
        self.slim_input_width = Some(next);
        self.slim_wrap_cap = None;
        true
    }

    fn record_slim_wrap_cap(&mut self, measured_text_width: f32, font_spec_hash: u64) -> bool {
        if self.surface_width <= 1.0
            || !measured_text_width.is_finite()
            || measured_text_width <= 1.0
        {
            return false;
        }
        let cap = (measured_text_width - 0.5).max(1.0);
        if let Some((prev_surface, prev_hash, prev_cap)) = self.slim_wrap_cap
            && (prev_surface - self.surface_width).abs() <= 0.5
            && prev_hash == font_spec_hash
            && prev_cap <= cap + 0.5
        {
            return false;
        }
        self.slim_wrap_cap = Some((self.surface_width, font_spec_hash, cap));
        true
    }

    fn effective_wrap_width(&self, slim_width: f32, font_spec_hash: u64) -> f32 {
        let base = (slim_width - BOT_COMPOSER_INPUT_TEXT_INSET).max(1.0);
        if let Some((cap_surface, cap_hash, cap)) = self.slim_wrap_cap
            && (cap_surface - self.surface_width).abs() <= 0.5
            && cap_hash == font_spec_hash
        {
            base.min(cap).max(1.0)
        } else {
            base
        }
    }
}

fn is_css_generic_font_family(name: &str) -> bool {
    name.eq_ignore_ascii_case("serif")
        || name.eq_ignore_ascii_case("sans-serif")
        || name.eq_ignore_ascii_case("monospace")
        || name.eq_ignore_ascii_case("cursive")
        || name.eq_ignore_ascii_case("fantasy")
        || name.eq_ignore_ascii_case("system-ui")
        || name.eq_ignore_ascii_case("ui-serif")
        || name.eq_ignore_ascii_case("ui-sans-serif")
        || name.eq_ignore_ascii_case("ui-monospace")
        || name.eq_ignore_ascii_case("ui-rounded")
        || name.eq_ignore_ascii_case("emoji")
        || name.eq_ignore_ascii_case("math")
        || name.eq_ignore_ascii_case("fangsong")
}

/// Formats a comma-separated font family list into a CSS `font` shorthand
/// family clause that round-trips cleanly through `CanvasFont::parse`.
fn format_css_font_families(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for part in value.split(',') {
        let trimmed = part.trim();
        let unquoted = trimmed
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| {
                trimmed
                    .strip_prefix('\'')
                    .and_then(|s| s.strip_suffix('\''))
            });
        let (family, was_quoted) = match unquoted {
            Some(inner) => (inner.trim(), true),
            None => (trimmed, false),
        };
        if family.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        if !was_quoted && is_css_generic_font_family(family) {
            out.push_str(family);
        } else {
            out.push('"');
            for ch in family.chars().filter(|c| !c.is_control()) {
                if ch == '"' || ch == '\\' {
                    out.push('\\');
                }
                out.push(ch);
            }
            out.push('"');
        }
    }
    out
}

/// Builds the CSS `font` shorthand passed to `measure_text` / `text_metrics`
/// for the Bot composer `input()`, matching the effective scaled size
/// (`BOT_COMPOSER_INPUT_FONT_SIZE * font_scale`), interface font weight, and
/// interface font family used by `nsh-core` when shaping the real `input()`.
fn bot_composer_measure_font_spec(
    font_weight: u16,
    active_font_scale: f32,
    interface_font_family: Option<&str>,
) -> String {
    let scale = if active_font_scale.is_finite() && active_font_scale > 0.0 {
        active_font_scale.clamp(0.5, 4.0)
    } else {
        1.0
    };
    let scaled_px = (BOT_COMPOSER_INPUT_FONT_SIZE * scale).max(1.0);
    let family = interface_font_family
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(format_css_font_families)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "system-ui".to_string());
    format!("{font_weight} {scaled_px:.3}px {family}")
}

fn bot_composer_font_spec_hash(font_spec: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    font_spec.hash(&mut hasher);
    hasher.finish()
}

fn bot_composer_clamped_font_scale(active_font_scale: f32) -> f32 {
    if active_font_scale.is_finite() && active_font_scale > 0.0 {
        active_font_scale.clamp(0.5, 4.0)
    } else {
        1.0
    }
}

fn bot_composer_full_line_height(active_font_scale: f32) -> f32 {
    BOT_COMPOSER_FULL_LINE_HEIGHT_MULTIPLE
        * BOT_COMPOSER_INPUT_FONT_SIZE
        * bot_composer_clamped_font_scale(active_font_scale)
}

#[allow(clippy::too_many_arguments)]
fn bot_composer_sync_inline_attachments(
    scope_key: &str,
    atts: &[vibex_core::MessageAttachment],
    snapshot: Signal<BotSpaceSnapshot>,
    composer_text: Signal<String>,
    inline_attachments: Stored<BotComposerInlineAttachmentState>,
    inline_bindings_version: Signal<u64>,
    composer_caret_utf16: Stored<std::cell::Cell<u32>>,
    composer_last_selection: Stored<std::cell::Cell<(u32, u32)>>,
    composer_overlay_selection: Signal<(u32, u32)>,
    composer_geometry: Signal<BotComposerGeometry>,
    composer_input_viewport: Signal<(f32, f32)>,
    composer_input_ref: ElementRef,
) {
    let cur_text = composer_text.get_untracked();
    let caret = composer_caret_utf16.with(|c| c.get());
    let (font_weight, interface_font_family) = snapshot.with_untracked(|snap| {
        (
            snap.appearance.clamped_interface_font_weight(),
            snap.appearance.interface_font_family.clone(),
        )
    });
    let active_font_scale = font_scale();
    let input_font_spec = bot_composer_measure_font_spec(
        font_weight,
        active_font_scale,
        interface_font_family.as_deref(),
    );
    let label_font_spec = bot_composer_measure_font_spec(
        font_weight.max(500),
        active_font_scale,
        interface_font_family.as_deref(),
    );
    // Attachments always switch the composer to Full density, so prefer the
    // Full input width over a narrower Slim measurement captured prior to staging.
    let surface_w = composer_geometry.get_untracked().surface_width;
    let vp_w = composer_input_viewport.get_untracked().0;
    let estimated_full_w = if surface_w > 42.0 {
        (surface_w - 42.0).max(vp_w)
    } else {
        vp_w
    };
    let max_pill_width = if estimated_full_w > 1.0 {
        (estimated_full_w - 8.0).clamp(
            INLINE_ATTACHMENT_MIN_PILL_WIDTH,
            INLINE_ATTACHMENT_MAX_PILL_WIDTH,
        )
    } else {
        INLINE_ATTACHMENT_MAX_PILL_WIDTH
    };
    let (sync, rev) = inline_attachments.with(|state| {
        let sync = state.sync_from_host_attachments_with(
            scope_key,
            &cur_text,
            caret,
            atts,
            max_pill_width,
            |s| measure_text(&input_font_spec, s).0,
            |s| measure_text(&label_font_spec, s).0,
        );
        (sync, state.revision())
    });
    if inline_bindings_version.get_untracked() != rev {
        inline_bindings_version.set(rev);
    }
    if let Some(res) = sync {
        composer_caret_utf16.with(|c| c.set(res.next_caret_utf16));
        composer_last_selection.with(|c| c.set((res.next_caret_utf16, res.next_caret_utf16)));
        if composer_overlay_selection.get_untracked()
            != (res.next_caret_utf16, res.next_caret_utf16)
        {
            composer_overlay_selection.set((res.next_caret_utf16, res.next_caret_utf16));
        }
        composer_text.set(res.next_text);
        composer_input_ref.set_selection(res.next_caret_utf16, res.next_caret_utf16);
        if res.inserted_new {
            composer_input_ref.focus();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn bot_composer_handle_selection_change(
    sel: &Selection,
    composer_text: Signal<String>,
    inline_attachments: Stored<BotComposerInlineAttachmentState>,
    composer_caret_utf16: Stored<std::cell::Cell<u32>>,
    composer_last_selection: Stored<std::cell::Cell<(u32, u32)>>,
    composer_overlay_selection: Signal<(u32, u32)>,
    composer_input_ref: ElementRef,
) {
    let prev = composer_last_selection.with(|c| c.get());
    let next = (sel.start, sel.end);
    let has_bindings = inline_attachments.with(|state| !state.bindings().is_empty());
    let resolved = if has_bindings {
        let cur_text = composer_text.get_untracked();
        if let Some(snapped) = inline_attachments
            .with(|state| state.snap_selection_around_placeholders(&cur_text, prev, next))
        {
            composer_input_ref.set_selection(snapped.0, snapped.1);
            snapped
        } else {
            next
        }
    } else {
        next
    };
    composer_last_selection.with(|c| c.set(resolved));
    composer_caret_utf16.with(|c| c.set(resolved.1));
    if has_bindings {
        if composer_overlay_selection.get_untracked() != resolved {
            composer_overlay_selection.set(resolved);
        }
    } else if composer_overlay_selection.get_untracked() != (0, 0) {
        composer_overlay_selection.set((0, 0));
    }
}

#[allow(clippy::too_many_arguments)]
fn bot_composer_apply_inline_text_edit(
    scope_key: &str,
    prev: &str,
    next: &str,
    snapshot: Signal<BotSpaceSnapshot>,
    composer_text: Signal<String>,
    inline_attachments: Stored<BotComposerInlineAttachmentState>,
    inline_bindings_version: Signal<u64>,
    composer_caret_utf16: Stored<std::cell::Cell<u32>>,
    composer_last_selection: Stored<std::cell::Cell<(u32, u32)>>,
    composer_overlay_selection: Signal<(u32, u32)>,
    composer_input_ref: ElementRef,
    bridge: &Arc<BotSpaceBridge>,
) {
    let (edit_sync, rev) = inline_attachments.with(|state| {
        let sync = state.on_user_text_edit(prev, next);
        (sync, state.revision())
    });
    if inline_bindings_version.get_untracked() != rev {
        inline_bindings_version.set(rev);
    }
    if !edit_sync.removed_attachment_keys.is_empty() {
        let mut indices: Vec<usize> = snapshot.with_untracked(|snap| {
            snap.staged_attachments_for(scope_key)
                .iter()
                .enumerate()
                .filter_map(|(idx, att)| {
                    let key = composer_attachment_key(att);
                    edit_sync
                        .removed_attachment_keys
                        .contains(&key)
                        .then_some(idx)
                })
                .collect()
        });
        indices.sort_unstable_by(|a, b| b.cmp(a));
        for idx in indices {
            bridge.send(BotSpaceCommand::RemoveComposerAttachment {
                scope_key: scope_key.to_string(),
                index: idx,
            });
        }
    }
    composer_text.set(edit_sync.next_text);
    if let Some(caret) = edit_sync.next_caret_utf16 {
        composer_caret_utf16.with(|c| c.set(caret));
        composer_last_selection.with(|c| c.set((caret, caret)));
        if composer_overlay_selection.get_untracked() != (caret, caret) {
            composer_overlay_selection.set((caret, caret));
        }
        composer_input_ref.set_selection(caret, caret);
    }
}

#[allow(clippy::too_many_arguments)]
fn bot_composer_inline_attachments_overlay_slot(
    scope_key_fn: impl Fn() -> String + 'static,
    staged_attachments_memo: Memo<Vec<vibex_core::MessageAttachment>>,
    inline_attachments: Stored<BotComposerInlineAttachmentState>,
    inline_bindings_version: Signal<u64>,
    composer_text: Signal<String>,
    composer_composing_text: Signal<String>,
    composer_caret_utf16: Stored<std::cell::Cell<u32>>,
    composer_overlay_selection: Signal<(u32, u32)>,
    composer_input_scroll_y: Signal<f32>,
    composer_input_viewport: Signal<(f32, f32)>,
    is_slim_memo: Memo<bool>,
    theme_memo: Memo<SpaceTheme>,
    snapshot: Signal<BotSpaceSnapshot>,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let overlay_content = dynamic(move || {
        let atts = staged_attachments_memo.get();
        let _rev = inline_bindings_version.get();
        if atts.is_empty() {
            return view().pointer_events(PointerEvents::None).into_element();
        }
        let bindings = inline_attachments.with(|state| state.bindings().to_vec());
        if bindings.is_empty() {
            return view().pointer_events(PointerEvents::None).into_element();
        }
        let scope_key = scope_key_fn();
        let raw_text = composer_text.get();
        let composing_text = composer_composing_text.get();
        let caret_utf16 = composer_caret_utf16.with(|c| c.get());
        let selection_utf16 = composer_overlay_selection.get();
        let scroll_y = composer_input_scroll_y.get();
        let (vp_w, vp_h) = composer_input_viewport.get();
        let theme = theme_memo.get();
        let (locale, font_weight, interface_font_family) = snapshot.with(|snap| {
            (
                snap.locale,
                snap.appearance.clamped_interface_font_weight(),
                snap.appearance.interface_font_family.clone(),
            )
        });
        let active_font_scale = font_scale();
        let font_spec = bot_composer_measure_font_spec(
            font_weight,
            active_font_scale,
            interface_font_family.as_deref(),
        );
        let line_height = bot_composer_full_line_height(active_font_scale);
        let items = layout_inline_composer_attachments(
            &raw_text,
            &composing_text,
            caret_utf16,
            selection_utf16,
            &bindings,
            vp_w,
            vp_h,
            scroll_y,
            line_height,
            |s| measure_text(&font_spec, s).0,
        );
        if items.is_empty() {
            return view().pointer_events(PointerEvents::None).into_element();
        }
        render_inline_composer_attachments_overlay(
            &scope_key,
            &items,
            &atts,
            locale,
            theme,
            BOT_COMPOSER_INPUT_FONT_SIZE,
            bridge.clone(),
        )
        .into_element()
    });

    view()
        .absolute()
        .left(px(
            BOT_COMPOSER_INPUT_HORIZONTAL_PADDING - INLINE_ATTACHMENT_OVERLAY_BLEED_X
        ))
        .right(px(
            BOT_COMPOSER_INPUT_HORIZONTAL_PADDING - INLINE_ATTACHMENT_OVERLAY_BLEED_X
        ))
        .top(move || {
            px(if is_slim_memo.get() {
                BOT_COMPOSER_SLIM_INPUT_VERTICAL_PADDING
            } else {
                BOT_COMPOSER_FULL_INPUT_VERTICAL_PADDING
            })
        })
        .bottom(move || {
            px(if is_slim_memo.get() {
                BOT_COMPOSER_SLIM_INPUT_VERTICAL_PADDING
            } else {
                BOT_COMPOSER_FULL_INPUT_VERTICAL_PADDING
            })
        })
        .overflow_hidden()
        .pointer_events(PointerEvents::BoxNone)
        .child(overlay_content)
}

/// Ground-truth safety net fed by `input().on_content_size_change`: when the
/// real multiline `input()` wraps to 2+ lines while still laid out in Slim
/// mode (for example due to CJK fallback metrics, kerning, or word-break
/// rounding differences between single-line `measure_text` and wrapped layout),
/// latches a tighter `slim_wrap_cap` for the current surface width and font so
/// the composer expands immediately to Full mode without oscillating.
#[allow(clippy::too_many_arguments)]
fn bot_composer_handle_content_size_change(
    size: Size<Points>,
    input_laid_out_slim: bool,
    is_slim: bool,
    draft: &str,
    composing: &str,
    font_weight: u16,
    active_font_scale: f32,
    interface_font_family: Option<&str>,
    slim_single_line_height: &std::cell::Cell<Option<(f32, f32)>>,
    composer_geometry: Signal<BotComposerGeometry>,
) {
    if !input_laid_out_slim || !is_slim || !size.height.0.is_finite() || size.height.0 <= 0.0 {
        return;
    }
    let scale = if active_font_scale.is_finite() && active_font_scale > 0.0 {
        active_font_scale.clamp(0.5, 4.0)
    } else {
        1.0
    };
    let combined = if composing.is_empty() {
        std::borrow::Cow::Borrowed(draft)
    } else {
        std::borrow::Cow::Owned(format!("{draft}{composing}"))
    };
    if combined.contains('\n') {
        return;
    }
    let visible = combined.trim_end_matches(|ch: char| ch.is_whitespace());
    if visible.is_empty() || visible.chars().nth(1).is_none() {
        slim_single_line_height.set(Some((scale, size.height.0)));
        return;
    }
    let font_spec = bot_composer_measure_font_spec(font_weight, scale, interface_font_family);
    let metrics = text_metrics(&font_spec, visible);
    let observed_h = slim_single_line_height
        .get()
        .filter(|(recorded_scale, h)| (*recorded_scale - scale).abs() <= 1e-3 && *h > 1.0)
        .map(|(_, h)| h)
        .unwrap_or(0.0);
    let single_line_h = observed_h
        .max(metrics.height.0)
        .max(BOT_COMPOSER_INPUT_FONT_SIZE * scale);
    if size.height.0 <= single_line_h * 1.45 {
        return;
    }
    let measured_w = metrics.width.0;
    if !measured_w.is_finite() || measured_w <= 1.0 {
        return;
    }
    let font_spec_hash = bot_composer_font_spec_hash(&font_spec);
    let changed = composer_geometry.with_untracked(|g| {
        let mut probe = *g;
        probe.record_slim_wrap_cap(measured_w, font_spec_hash)
    });
    if changed {
        composer_geometry.update(|g| {
            g.record_slim_wrap_cap(measured_w, font_spec_hash);
        });
    }
}

/// The width the Slim pill gives its `input()` slot.
///
/// Mirrors `composer_slim_input_width` in `apps/desktop/src/app.rs`:
/// 1. Prefers the exact width `input()` painted while in Slim mode, provided
///    the surface width has not changed since that measurement.
/// 2. Otherwise falls back to a conservative estimate assuming variable-width
///    controls (such as the runtime chip) at their widest so a draft that wraps
///    on the real Slim bar never bounces between densities.
fn bot_composer_slim_input_width(
    surface_width: f32,
    leading_control_width: f32,
    trailing_control_width: f32,
    measured: Option<(f32, f32)>,
) -> f32 {
    if let Some((measured_surface_width, input_width)) = measured
        && input_width > 0.0
        && (measured_surface_width - surface_width).abs() <= 0.5
    {
        return input_width;
    }
    (surface_width
        - 2.0 * BOT_COMPOSER_SLIM_HORIZONTAL_PADDING
        - BOT_COMPOSER_SURFACE_BORDER
        - 2.0 * BOT_COMPOSER_SLIM_ROW_GAP
        - leading_control_width
        - trailing_control_width)
        .max(120.0)
}

/// Counts whether `text` occupies one row or wraps past one row at `wrap_width`
/// (in points) using the single-line advance measurer `measure_line`.
///
/// Matches `nsh-platform-gpui`'s `text_input::layout::wrap` and desktop's
/// `composer_draft_wrapped_rows`:
/// - Empty text occupies 1 row.
/// - Any explicit `\n` occupies `text.split('\n').count()` (>= 2) rows.
/// - A single paragraph with no `\n` wraps past 1 row iff its visible prefix
///   (stripping trailing whitespace, which hangs past the line edge) has at
///   least 2 characters and measures wider than `wrap_width`.
fn bot_composer_wrapped_rows_with(
    text: &str,
    wrap_width: f32,
    measure_line: impl Fn(&str) -> f32,
) -> usize {
    if text.is_empty() {
        return 1;
    }
    let explicit_lines = text.split('\n').count();
    if explicit_lines > 1 {
        return explicit_lines;
    }
    let visible = text.trim_end_matches(|ch: char| ch.is_whitespace());
    if visible.is_empty() || visible.chars().nth(1).is_none() {
        return 1;
    }
    if measure_line(visible) > wrap_width.max(1.0) + 0.01 {
        2
    } else {
        1
    }
}

/// Evaluates whether the Bot chat composer should render in single-row Slim pill
/// mode or expanded multi-row Full card mode, mirroring `composer_density` in
/// `apps/desktop/src/app.rs`.
fn bot_composer_density(
    wrapped_rows: usize,
    draft_empty: bool,
    has_inline_chrome: bool,
    pref: BotComposerDensityPref,
) -> BotComposerDensity {
    match pref {
        BotComposerDensityPref::ForceFull => BotComposerDensity::Full,
        BotComposerDensityPref::ForceSlim => BotComposerDensity::Slim,
        BotComposerDensityPref::Auto => {
            let one_line = draft_empty || wrapped_rows <= 1;
            if one_line && !has_inline_chrome {
                BotComposerDensity::Slim
            } else {
                BotComposerDensity::Full
            }
        }
    }
}

fn make_quote_excerpt(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    let mut chars = collapsed.chars();
    for _ in 0..108 {
        if let Some(ch) = chars.next() {
            out.push(ch);
        } else {
            return out;
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
fn compose_with_quote(body: &str, quote: Option<(String, String)>) -> String {
    let mut empty = [];
    compose_with_quote_and_attachments(body, quote, &mut empty)
}

fn compose_with_quote_and_attachments(
    body: &str,
    quote: Option<(String, String)>,
    attachments: &mut [MessageAttachment],
) -> String {
    let trimmed = trim_message_preserving_inline_offsets(body, attachments);
    match quote {
        Some((sender, excerpt)) if !excerpt.trim().is_empty() => {
            let prefix = if sender.trim().is_empty() {
                format!("> {}\n\n", excerpt.trim())
            } else {
                format!("> {}: {}\n\n", sender.trim(), excerpt.trim())
            };
            let prefix_utf16 = prefix.encode_utf16().count();
            let composed = format!("{prefix}{trimmed}");
            shift_inline_attachment_offsets(
                attachments,
                prefix_utf16,
                composed.encode_utf16().count(),
            );
            composed
        }
        _ => trimmed,
    }
}

fn render_quote_preview_bar(
    quote: (String, String),
    accent: Hsla,
    soft_tint: Hsla,
    max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_dismiss: impl Fn() + 'static,
) -> impl IntoElement {
    let (sender, excerpt) = quote;
    let heading = locale.tr_fmt(
        "Replying to {sender}",
        "回复 {sender}",
        "回覆 {sender}",
        &[("sender", sender)],
    );
    view()
        .w_full()
        .max_w(max_w)
        .mb(px(6.0))
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(14.0))
        .bg(soft_tint)
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .child(view().w(px(3.0)).h(px(28.0)).rounded_full().bg(accent))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(
                    text(heading)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(accent)
                        .truncate(),
                )
                .child(
                    text(excerpt)
                        .text_size(px(12.0))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        )
        .child(icon_btn(
            icons::x_mark(),
            22.0,
            12.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            on_dismiss,
        ))
}

fn render_quick_action_row(
    icon: nsh_core::element::ImageSrc,
    label: &str,
    hint: &str,
    accent: Hsla,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .px(px(10.0))
        .py(px(7.5))
        .rounded(px(10.0))
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .cursor_pointer()
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(theme.surface_hover))
        .active(|s| s.scale(0.99))
        .child(
            view()
                .size(px(26.0))
                .rounded(px(8.0))
                .bg(with_alpha(accent, 0.12))
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(svg(icon).size(px(13.5)).text_color(accent)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(
                    text(label.to_string())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    text(hint.to_string())
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
}

fn is_hidden_internal_bot_trigger(msg: &UserMessagePayload) -> bool {
    is_hidden_system_user_message(msg)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DirectEntryKind {
    User,
    Bot,
    Form,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DirectRenderEntry {
    TimelineItem {
        orig_idx: usize,
        kind: DirectEntryKind,
        ts_ms: i64,
    },
    BotBubble {
        #[allow(dead_code)]
        orig_idx: usize,
        text: String,
        ts_ms: i64,
    },
    UiSurface {
        surface_id: UiSurfaceId,
        ts_ms: i64,
    },
    StreamingBot {
        text: String,
        ts_ms: i64,
    },
}

#[cfg(test)]
impl DirectRenderEntry {
    fn kind(&self) -> DirectEntryKind {
        match self {
            Self::TimelineItem { kind, .. } => *kind,
            Self::BotBubble { .. } | Self::StreamingBot { .. } => DirectEntryKind::Bot,
            Self::UiSurface { .. } => DirectEntryKind::Form,
        }
    }
}

/// Projects raw direct-session timeline items into visible render entries,
/// coalescing incremental [`TimelinePayload::AgentMessageDelta`] chunks into
/// live streaming Bot bubble(s) whenever no finalized [`TimelinePayload::AgentMessage`]
/// has superseded that turn yet. Internal host continuation triggers (greetings,
/// worker wakes, timers, routines) and `[[QUIET]]` replies are hidden,
/// `[[NEXT]]` bursts split into consecutive bubbles, while interactive
/// elicitation forms and deduplicated `UiSurface` cards are surfaced inline.
fn collect_direct_chat_entries(timeline: &[TimelineItem]) -> (Vec<DirectRenderEntry>, bool) {
    let mut entries = Vec::new();
    let mut ui_surface_positions: HashMap<UiSurfaceId, usize> = HashMap::new();
    let mut pending_text = String::new();
    let mut pending_ts: Option<i64> = None;
    let mut pending_saw_final_answer = false;

    let flush_pending = |entries: &mut Vec<DirectRenderEntry>,
                         pending_text: &mut String,
                         pending_ts: &mut Option<i64>,
                         pending_saw_final_answer: &mut bool| {
        let raw = std::mem::take(pending_text);
        let ts_ms = pending_ts.unwrap_or(0);
        for bubble in split_bot_message_bubbles_streaming(&raw) {
            entries.push(DirectRenderEntry::StreamingBot {
                text: bubble,
                ts_ms,
            });
        }
        *pending_ts = None;
        *pending_saw_final_answer = false;
    };

    for (idx, item) in timeline.iter().enumerate() {
        match &item.payload {
            TimelinePayload::UserMessage(msg) => {
                flush_pending(
                    &mut entries,
                    &mut pending_text,
                    &mut pending_ts,
                    &mut pending_saw_final_answer,
                );
                if is_hidden_internal_bot_trigger(msg)
                    || (msg.text.trim().is_empty() && msg.attachments.is_empty())
                {
                    continue;
                }
                entries.push(DirectRenderEntry::TimelineItem {
                    orig_idx: idx,
                    kind: DirectEntryKind::User,
                    ts_ms: item.timestamp_ms,
                });
            }
            TimelinePayload::AgentMessageDelta(delta) => {
                if delta.phase == Some(AgentMessagePhase::Commentary) {
                    continue;
                }
                if delta.phase == Some(AgentMessagePhase::FinalAnswer) {
                    if !pending_saw_final_answer {
                        pending_text.clear();
                        pending_saw_final_answer = true;
                    }
                    pending_text.push_str(&delta.text_delta);
                    pending_ts.get_or_insert(item.timestamp_ms);
                } else if !pending_saw_final_answer {
                    pending_text.push_str(&delta.text_delta);
                    pending_ts.get_or_insert(item.timestamp_ms);
                }
            }
            TimelinePayload::AgentMessage(msg) => {
                pending_text.clear();
                pending_ts = None;
                pending_saw_final_answer = false;
                if msg.text.trim().is_empty() || is_bot_quiet_reply(&msg.text) {
                    continue;
                }
                let bubbles = split_bot_message_bubbles(&msg.text);
                if bubbles.is_empty() {
                    continue;
                }
                if bubbles.len() == 1 {
                    entries.push(DirectRenderEntry::TimelineItem {
                        orig_idx: idx,
                        kind: DirectEntryKind::Bot,
                        ts_ms: item.timestamp_ms,
                    });
                } else {
                    for bubble in bubbles {
                        entries.push(DirectRenderEntry::BotBubble {
                            orig_idx: idx,
                            text: bubble,
                            ts_ms: item.timestamp_ms,
                        });
                    }
                }
            }
            TimelinePayload::ElicitationRequest(_) => {
                flush_pending(
                    &mut entries,
                    &mut pending_text,
                    &mut pending_ts,
                    &mut pending_saw_final_answer,
                );
                entries.push(DirectRenderEntry::TimelineItem {
                    orig_idx: idx,
                    kind: DirectEntryKind::Form,
                    ts_ms: item.timestamp_ms,
                });
            }
            TimelinePayload::UiSurface(payload) => {
                flush_pending(
                    &mut entries,
                    &mut pending_text,
                    &mut pending_ts,
                    &mut pending_saw_final_answer,
                );
                if !ui_surface_positions.contains_key(&payload.surface_id) {
                    let pos = entries.len();
                    ui_surface_positions.insert(payload.surface_id.clone(), pos);
                    entries.push(DirectRenderEntry::UiSurface {
                        surface_id: payload.surface_id.clone(),
                        ts_ms: item.timestamp_ms,
                    });
                }
            }
            TimelinePayload::SystemNotice(notice) => {
                let correlation = item
                    .provider_correlation_id
                    .as_deref()
                    .or_else(|| item.correlation_id.as_ref().map(|c| c.as_str()));
                if BotTimelineEventPayload::try_parse_from_notice(correlation, &notice.message)
                    .is_none()
                {
                    continue;
                }
                entries.push(DirectRenderEntry::TimelineItem {
                    orig_idx: idx,
                    kind: DirectEntryKind::System,
                    ts_ms: item.timestamp_ms,
                });
            }
            TimelinePayload::Error(_) => {
                flush_pending(
                    &mut entries,
                    &mut pending_text,
                    &mut pending_ts,
                    &mut pending_saw_final_answer,
                );
                entries.push(DirectRenderEntry::TimelineItem {
                    orig_idx: idx,
                    kind: DirectEntryKind::System,
                    ts_ms: item.timestamp_ms,
                });
            }
            _ => continue,
        }
    }

    flush_pending(
        &mut entries,
        &mut pending_text,
        &mut pending_ts,
        &mut pending_saw_final_answer,
    );

    let has_active_streaming =
        matches!(entries.last(), Some(DirectRenderEntry::StreamingBot { .. }));
    (entries, has_active_streaming)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BotToolActivityState {
    Running,
    Completed,
    Failed,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct BotToolActivityRow {
    key: String,
    label: String,
    detail: Option<String>,
    state: BotToolActivityState,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
struct TurnToolActivitySummary {
    turn_key: i64,
    items: Vec<BotToolActivityRow>,
    running_count: usize,
    failed_count: usize,
}

impl TurnToolActivitySummary {
    fn headline(&self, is_working: bool, locale: BotSpaceLocale) -> String {
        if let Some(active) = self
            .items
            .iter()
            .rev()
            .find(|row| row.state == BotToolActivityState::Running)
        {
            if self.running_count > 1 {
                return format!("{} (+{})", active.label, self.running_count - 1);
            }
            return active.label.clone();
        }
        if is_working {
            return locale
                .tr(
                    "Thinking through your request…",
                    "正在思考并梳理回复…",
                    "正在思考並梳理回覆…",
                )
                .to_string();
        }
        if self.items.len() == 1 {
            return self.items[0].label.clone();
        }
        if !self.items.is_empty() {
            return locale.tr_fmt(
                "Completed {n} steps",
                "本轮已完成 {n} 项操作",
                "本輪已完成 {n} 項操作",
                &[("n", self.items.len().to_string())],
            );
        }
        String::new()
    }
}

fn clean_activity_detail(raw: &str) -> Option<String> {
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

fn tool_status_to_activity_state(status: ToolCallStatus) -> BotToolActivityState {
    match status {
        ToolCallStatus::Started | ToolCallStatus::Progress => BotToolActivityState::Running,
        ToolCallStatus::Completed => BotToolActivityState::Completed,
        ToolCallStatus::Failed => BotToolActivityState::Failed,
    }
}

/// Collects humanized tool/worker activity for the current open turn so the
/// Bot chat can display a compact mini-Bot status pill above the composer
/// instead of flooding the message stream with raw tool-call cards.
fn collect_turn_tool_activities(
    timeline: &[TimelineItem],
    active_workers: &[BotWorkerSummary],
    locale: BotSpaceLocale,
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

    let upsert = |items: &mut Vec<BotToolActivityRow>,
                  index_by_key: &mut HashMap<String, usize>,
                  row: BotToolActivityRow| {
        if let Some(&pos) = index_by_key.get(&row.key) {
            items[pos] = row;
        } else {
            let pos = items.len();
            index_by_key.insert(row.key.clone(), pos);
            items.push(row);
        }
    };

    for item in &timeline[turn_start..] {
        match &item.payload {
            TimelinePayload::ToolCall(tc) => {
                let state = tool_status_to_activity_state(tc.status);
                let Some(label) = humanize_tool_activity(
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
                let detail = clean_activity_detail(&tc.summary)
                    .or_else(|| tc.input_summary.as_deref().and_then(clean_activity_detail))
                    .filter(|d| !d.eq_ignore_ascii_case(tc.tool_name.trim()) && d != &label);
                upsert(
                    &mut items,
                    &mut index_by_key,
                    BotToolActivityRow {
                        key,
                        label,
                        detail,
                        state,
                    },
                );
            }
            TimelinePayload::Command(cmd) => {
                let state = match cmd.status {
                    CommandStatus::Started => BotToolActivityState::Running,
                    CommandStatus::Completed => BotToolActivityState::Completed,
                    CommandStatus::Failed => BotToolActivityState::Failed,
                };
                let label = match state {
                    BotToolActivityState::Running => locale
                        .tr(
                            "Running a command…",
                            "正在执行终端命令…",
                            "正在執行終端命令…",
                        )
                        .to_string(),
                    BotToolActivityState::Completed => locale
                        .tr("Ran a command", "已执行终端命令", "已執行終端命令")
                        .to_string(),
                    BotToolActivityState::Failed => locale
                        .tr(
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
                upsert(
                    &mut items,
                    &mut index_by_key,
                    BotToolActivityRow {
                        key,
                        label,
                        detail: clean_activity_detail(&cmd.command),
                        state,
                    },
                );
            }
            TimelinePayload::FileOperation(op) => {
                let label = match op.operation {
                    FileOperationKind::Read => locale.tr("Read a file", "已查阅文件", "已查閱檔案"),
                    FileOperationKind::Write => {
                        locale.tr("Wrote a file", "已写入文件", "已寫入檔案")
                    }
                    FileOperationKind::Edit => {
                        locale.tr("Updated a file", "已修改文件", "已修改檔案")
                    }
                    FileOperationKind::Delete => {
                        locale.tr("Removed a file", "已删除文件", "已刪除檔案")
                    }
                    FileOperationKind::Move => {
                        locale.tr("Moved a file", "已移动文件", "已移動檔案")
                    }
                }
                .to_string();
                let basename = std::path::Path::new(op.path.trim())
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
                    .or_else(|| clean_activity_detail(&op.path));
                let key = format!("file:{:?}:{}", op.operation, op.path.trim());
                upsert(
                    &mut items,
                    &mut index_by_key,
                    BotToolActivityRow {
                        key,
                        label,
                        detail: basename,
                        state: BotToolActivityState::Completed,
                    },
                );
            }
            TimelinePayload::WebSearch(ws) => {
                let state = tool_status_to_activity_state(ws.status);
                let label = match state {
                    BotToolActivityState::Running => locale
                        .tr(
                            "Searching the web…",
                            "正在检索网页信息…",
                            "正在檢索網頁資訊…",
                        )
                        .to_string(),
                    BotToolActivityState::Completed => locale
                        .tr("Searched the web", "已检索网页信息", "已檢索網頁資訊")
                        .to_string(),
                    BotToolActivityState::Failed => locale
                        .tr("Web search failed", "网页检索失败", "網頁檢索失敗")
                        .to_string(),
                };
                upsert(
                    &mut items,
                    &mut index_by_key,
                    BotToolActivityRow {
                        key: format!("search:{}", ws.query.trim()),
                        label,
                        detail: clean_activity_detail(&ws.query),
                        state,
                    },
                );
            }
            TimelinePayload::ImageGeneration(img) => {
                let state = tool_status_to_activity_state(img.status);
                let label = match state {
                    BotToolActivityState::Running => locale
                        .tr(
                            "Generating an image…",
                            "正在生成图片素材…",
                            "正在生成圖片素材…",
                        )
                        .to_string(),
                    BotToolActivityState::Completed => locale
                        .tr("Generated an image", "已生成图片素材", "已生成圖片素材")
                        .to_string(),
                    BotToolActivityState::Failed => locale
                        .tr("Image generation failed", "图片生成失败", "圖片生成失敗")
                        .to_string(),
                };
                upsert(
                    &mut items,
                    &mut index_by_key,
                    BotToolActivityRow {
                        key: format!("image:{}", item.id.as_str()),
                        label,
                        detail: clean_activity_detail(&img.summary),
                        state,
                    },
                );
            }
            TimelinePayload::Collaboration(collab) => {
                let state = tool_status_to_activity_state(collab.status);
                let label = match state {
                    BotToolActivityState::Running => locale
                        .tr(
                            "Coordinating with a background Agent…",
                            "正在与协作 Agent 联动…",
                            "正在與協作 Agent 聯動…",
                        )
                        .to_string(),
                    BotToolActivityState::Completed => locale
                        .tr(
                            "Coordinated with a background Agent",
                            "已与协作 Agent 完成联动",
                            "已與協作 Agent 完成聯動",
                        )
                        .to_string(),
                    BotToolActivityState::Failed => locale
                        .tr(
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
                upsert(
                    &mut items,
                    &mut index_by_key,
                    BotToolActivityRow {
                        key,
                        label,
                        detail: collab
                            .agent_label
                            .as_deref()
                            .and_then(clean_activity_detail)
                            .or_else(|| clean_activity_detail(&collab.summary)),
                        state,
                    },
                );
            }
            _ => {}
        }
    }

    for worker in active_workers {
        let title = worker.title.trim();
        let label = if title.is_empty() {
            locale
                .tr(
                    "Background Agent is working…",
                    "后台工程 Agent 正在执行任务…",
                    "後台工程 Agent 正在執行任務…",
                )
                .to_string()
        } else {
            locale.tr_fmt(
                "Background Agent: {title}",
                "后台 Agent 处理中：{title}",
                "後台 Agent 處理中：{title}",
                &[("title", title.to_string())],
            )
        };
        upsert(
            &mut items,
            &mut index_by_key,
            BotToolActivityRow {
                key: format!("worker:{}", worker.delegation_id.as_str()),
                label,
                detail: clean_activity_detail(&worker.status),
                state: BotToolActivityState::Running,
            },
        );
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
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct BotActivePlan {
    plan_key: String,
    title: String,
    steps: Vec<PlanStepPayload>,
    completed_count: usize,
    total_count: usize,
    running_step: Option<String>,
    all_completed: bool,
}

/// Extracts the latest non-empty `Plan` or `TodoUpdate` from the Bot's direct
/// timeline so it can be pinned as a sleek collapsible checklist above the
/// composer instead of scrolling out of sight.
fn collect_active_plan(timeline: &[TimelineItem]) -> Option<BotActivePlan> {
    for item in timeline.iter().rev() {
        let (raw_title, steps) = match &item.payload {
            TimelinePayload::Plan(plan) if !plan.steps.is_empty() => {
                (plan.title.as_str(), plan.steps.clone())
            }
            TimelinePayload::TodoUpdate(todo) if !todo.items.is_empty() => {
                (todo.title.as_str(), todo.items.clone())
            }
            _ => continue,
        };

        let total_count = steps.len();
        let completed_count = steps
            .iter()
            .filter(|s| s.status == PlanStepStatus::Completed)
            .count();
        let running_step = steps
            .iter()
            .find(|s| s.status == PlanStepStatus::Running)
            .or_else(|| steps.iter().find(|s| s.status == PlanStepStatus::Pending))
            .map(|s| s.title.clone());
        let all_completed = total_count > 0 && completed_count == total_count;

        return Some(BotActivePlan {
            plan_key: format!("plan:{}", item.id.as_str()),
            title: raw_title.trim().to_string(),
            steps,
            completed_count,
            total_count,
            running_step,
            all_completed,
        });
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn render_bot_plan_dock(
    plan: &BotActivePlan,
    pal: BotPalette,
    theme: SpaceTheme,
    locale: BotSpaceLocale,
    max_w: Length,
    plan_collapsed_override: Signal<Option<(String, bool)>>,
    dismissed_plan_key: Signal<Option<String>>,
) -> AnyElement {
    let is_collapsed = match plan_collapsed_override.get() {
        Some((ref key, collapsed)) if key == &plan.plan_key => collapsed,
        _ => plan.all_completed,
    };

    let heading = if plan.title.is_empty() {
        locale.tr("Plan", "当前计划", "目前計畫").to_string()
    } else {
        plan.title.clone()
    };

    let progress_pct = if plan.total_count == 0 {
        0.0
    } else {
        (plan.completed_count as f32 / plan.total_count as f32).clamp(0.0, 1.0)
    };
    let progress_text = format!("{}/{}", plan.completed_count, plan.total_count);
    let collapsed_hint = if plan.all_completed {
        locale
            .tr(
                "All steps completed",
                "计划步骤已全部完成",
                "計畫步驟已全部完成",
            )
            .to_string()
    } else {
        plan.running_step.clone().unwrap_or_default()
    };

    let toggle_key = plan.plan_key.clone();
    let next_collapsed = !is_collapsed;
    let dismiss_key = plan.plan_key.clone();

    let mut header_row = view()
        .w_full()
        .min_w(px(0.0))
        .px(px(12.0))
        .py(px(8.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            button()
                .on_press(move || {
                    plan_collapsed_override.set(Some((toggle_key.clone(), next_collapsed)));
                })
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .child(
                    view()
                        .size(px(20.0))
                        .rounded(px(6.0))
                        .bg(if plan.all_completed {
                            with_alpha(theme.success, 0.14)
                        } else {
                            pal.soft_tint
                        })
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(
                            svg(if plan.all_completed {
                                icons::check()
                            } else {
                                icons::list_checks()
                            })
                            .size(px(12.0))
                            .text_color(if plan.all_completed {
                                theme.success
                            } else {
                                pal.accent
                            }),
                        ),
                )
                .child(
                    text(heading)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .flex_shrink_0(),
                )
                .child(if is_collapsed && !collapsed_hint.is_empty() {
                    text(format!("· {collapsed_hint}"))
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .truncate()
                        .into_element()
                } else {
                    view().flex_1().into_element()
                })
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(
                            view()
                                .w(px(40.0))
                                .h(px(4.0))
                                .rounded_full()
                                .bg(theme.surface_subtle)
                                .overflow_hidden()
                                .child(
                                    view()
                                        .h_full()
                                        .w(percentage(progress_pct))
                                        .rounded_full()
                                        .bg(if plan.all_completed {
                                            theme.success
                                        } else {
                                            pal.accent
                                        }),
                                ),
                        )
                        .child(
                            text(progress_text)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            svg(if is_collapsed {
                                icons::chevron_up()
                            } else {
                                icons::chevron_down()
                            })
                            .size(px(12.0))
                            .text_color(theme.fg_muted),
                        ),
                ),
        );

    if plan.all_completed {
        header_row = header_row.child(icon_btn(
            icons::x_mark(),
            20.0,
            11.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || dismissed_plan_key.set(Some(dismiss_key.clone())),
        ));
    }

    let mut card = view()
        .w_full()
        .max_w(max_w)
        .mb(px(6.0))
        .rounded(px(14.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .overflow_hidden()
        .child(header_row);

    if !is_collapsed {
        let mut steps_col = view().w_full().px(px(12.0)).pb(px(9.0)).gap(px(5.0));
        for step in &plan.steps {
            let (icon_el, title_color, weight) = match step.status {
                PlanStepStatus::Completed => (
                    view()
                        .size(px(15.0))
                        .rounded_full()
                        .bg(with_alpha(theme.success, 0.16))
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(svg(icons::check()).size(px(9.5)).text_color(theme.success))
                        .into_element(),
                    theme.fg_muted,
                    FontWeight::NORMAL,
                ),
                PlanStepStatus::Running => (
                    view()
                        .size(px(15.0))
                        .rounded_full()
                        .bg(pal.soft_tint)
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(
                            view()
                                .size(px(6.5))
                                .rounded_full()
                                .bg(pal.accent)
                                .animate_pulse(),
                        )
                        .into_element(),
                    theme.fg,
                    FontWeight::MEDIUM,
                ),
                PlanStepStatus::Failed => (
                    view()
                        .size(px(15.0))
                        .rounded_full()
                        .bg(with_alpha(theme.danger, 0.14))
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(
                            svg(icons::alert_triangle())
                                .size(px(9.5))
                                .text_color(theme.danger),
                        )
                        .into_element(),
                    theme.danger,
                    FontWeight::MEDIUM,
                ),
                PlanStepStatus::Pending => (
                    view()
                        .size(px(15.0))
                        .rounded_full()
                        .border(px(1.5))
                        .border_color(theme.border)
                        .flex_shrink_0()
                        .into_element(),
                    theme.fg_secondary,
                    FontWeight::NORMAL,
                ),
            };

            steps_col = steps_col.child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon_el)
                    .child(
                        text(step.title.clone())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .font_weight(weight)
                            .text_color(title_color)
                            .truncate(),
                    ),
            );
        }

        card = card
            .child(view().w_full().h(px(1.0)).bg(theme.border_subtle))
            .child(
                scroll()
                    .w_full()
                    .max_h(px(164.0))
                    .pt(px(7.0))
                    .child(steps_col),
            );
    }

    card.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_bot_tool_activity_bar(
    bot_id: &BotId,
    avatar: &BotAvatar,
    expression: BotExpressionState,
    activity: &TurnToolActivitySummary,
    is_working: bool,
    pal: BotPalette,
    theme: SpaceTheme,
    locale: BotSpaceLocale,
    max_w: Length,
    tool_drawer_open: Signal<bool>,
    on_open_drawer: impl Fn() + 'static,
    avatar_clock: AvatarLiveClock,
) -> AnyElement {
    let has_items = !activity.items.is_empty();
    let is_running = activity.running_count > 0 || is_working;
    let headline = activity.headline(is_working, locale);
    let drawer_open = has_items && tool_drawer_open.get();

    let mini_motion = if is_running {
        AvatarMotionState::Working
    } else if activity.failed_count > 0 {
        AvatarMotionState::Blocked
    } else {
        AvatarMotionState::Idle
    };

    let mut wrapper = view()
        .w_full()
        .max_w(max_w)
        .items_start()
        .pointer_events(PointerEvents::None);

    if drawer_open {
        let mut list = view().w_full().p(px(10.0)).gap(px(6.0));
        for row in &activity.items {
            let dot = match row.state {
                BotToolActivityState::Running => view()
                    .size(px(14.0))
                    .rounded_full()
                    .bg(pal.soft_tint)
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(
                        view()
                            .size(px(6.0))
                            .rounded_full()
                            .bg(pal.accent)
                            .animate_pulse(),
                    )
                    .into_element(),
                BotToolActivityState::Completed => view()
                    .size(px(14.0))
                    .rounded_full()
                    .bg(with_alpha(theme.success, 0.14))
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(svg(icons::check()).size(px(9.0)).text_color(theme.success))
                    .into_element(),
                BotToolActivityState::Failed => view()
                    .size(px(14.0))
                    .rounded_full()
                    .bg(with_alpha(theme.danger, 0.14))
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(
                        svg(icons::alert_triangle())
                            .size(px(9.0))
                            .text_color(theme.danger),
                    )
                    .into_element(),
            };

            let mut text_col = view().flex_1().min_w(px(0.0)).gap(px(1.0)).child(
                text(row.label.clone())
                    .text_size(px(12.0))
                    .font_weight(if row.state == BotToolActivityState::Running {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if row.state == BotToolActivityState::Failed {
                        theme.danger
                    } else if row.state == BotToolActivityState::Running {
                        theme.fg
                    } else {
                        theme.fg_secondary
                    })
                    .truncate(),
            );
            if let Some(detail) = row.detail.as_ref() {
                text_col = text_col.child(
                    text(detail.clone())
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );
            }

            list = list.child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(dot)
                    .child(text_col),
            );
        }

        let header_title = locale.tr("Recent activity", "本轮动态", "本輪動態");
        wrapper = wrapper.child(
            view()
                .w_full()
                .max_w(px(420.0))
                .mb(px(6.0))
                .rounded(px(14.0))
                .bg(with_alpha(theme.surface_elevated, 0.98))
                .border(px(1.0))
                .border_color(theme.border_subtle)
                .shadow_md()
                .overflow_hidden()
                .pointer_events(PointerEvents::Auto)
                .on_press(|| {})
                .child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.5))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(header_title)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg_muted),
                        )
                        .child(icon_btn(
                            icons::x_mark(),
                            18.0,
                            10.0,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || tool_drawer_open.set(false),
                        )),
                )
                .child(view().w_full().h(px(1.0)).bg(theme.border_subtle))
                .child(scroll().w_full().max_h(px(168.0)).child(list)),
        );
    }

    let pill_border = if is_running {
        with_alpha(pal.accent, 0.36)
    } else {
        theme.border_subtle
    };
    let pill_bg = with_alpha(theme.surface_elevated, 0.96);
    let pill_hover = theme.surface_hover;

    let avatar_el = view().flex_shrink_0().child(bot_avatar_live_passive_motion(
        bot_id.as_str(),
        avatar,
        expression,
        mini_motion,
        AvatarMood::Neutral,
        None,
        22.0,
        theme.dark,
        false,
        avatar_clock,
    ));
    let headline_el = view()
        .flex_col()
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .max_w(px(320.0))
        .overflow_hidden()
        .child(
            text(headline)
                .min_w(px(0.0))
                .max_w(px(320.0))
                .text_size(px(12.0))
                .font_weight(if is_running {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_running {
                    theme.fg
                } else {
                    theme.fg_secondary
                })
                .truncate(),
        );

    let pill: AnyElement = if has_items {
        let count_text = if activity.running_count > 0 {
            format!(
                "{}/{}",
                activity.items.len().saturating_sub(activity.running_count),
                activity.items.len()
            )
        } else {
            activity.items.len().to_string()
        };
        button()
            .pointer_events(PointerEvents::Auto)
            .on_press(move || {
                let next = !tool_drawer_open.get_untracked();
                if next {
                    on_open_drawer();
                }
                tool_drawer_open.set(next);
            })
            .h(px(30.0))
            .max_w(max_w)
            .min_w(px(0.0))
            .pl(px(5.0))
            .pr(px(10.0))
            .rounded_full()
            .bg(pill_bg)
            .border(px(1.0))
            .border_color(pill_border)
            .shadow_sm()
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .cursor_pointer()
            .transition_all()
            .duration(130.0)
            .ease_out()
            .hover(move |s| s.bg(pill_hover))
            .active(|s| s.scale(0.98))
            .child(avatar_el)
            .child(headline_el)
            .child(
                view()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(if is_running {
                        pal.soft_tint
                    } else {
                        theme.surface_subtle
                    })
                    .child(
                        text(count_text)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_running {
                                pal.accent
                            } else {
                                theme.fg_muted
                            }),
                    ),
            )
            .child(
                svg(if drawer_open {
                    icons::chevron_down()
                } else {
                    icons::chevron_up()
                })
                .flex_shrink_0()
                .size(px(11.5))
                .text_color(theme.fg_muted),
            )
            .into_element()
    } else {
        view()
            .pointer_events(PointerEvents::None)
            .h(px(30.0))
            .max_w(max_w)
            .min_w(px(0.0))
            .pl(px(5.0))
            .pr(px(11.0))
            .rounded_full()
            .bg(pill_bg)
            .border(px(1.0))
            .border_color(pill_border)
            .shadow_sm()
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .child(avatar_el)
            .child(headline_el)
            .into_element()
    };

    wrapper.child(pill).into_element()
}

fn latest_direct_user_message_ts_ms(timeline: &[TimelineItem]) -> i64 {
    timeline
        .iter()
        .filter_map(|item| match &item.payload {
            TimelinePayload::UserMessage(_) => Some(item.timestamp_ms),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

fn visible_direct_inline_offers(
    offers: &[BotOfferCard],
    active_session_id: Option<&VibexSessionId>,
    latest_user_ts_ms: i64,
    last_user_send_ms: i64,
) -> Vec<BotOfferCard> {
    offers
        .iter()
        .filter(|offer| {
            if offer.accepted || offer.dismissed || offer.kind == "authorize_project" {
                return false;
            }
            if let (Some(offer_sid), Some(active_sid)) =
                (offer.session_id.as_ref(), active_session_id)
                && offer_sid != active_sid
            {
                return false;
            }
            // Hide stale offers once the user has sent a newer message in this conversation
            // so old cards never remain permanently glued to the chat tail.
            if offer.created_at_ms > 0 && latest_user_ts_ms > offer.created_at_ms {
                return false;
            }
            if last_user_send_ms > 0 && offer.created_at_ms <= last_user_send_ms {
                return false;
            }
            true
        })
        .cloned()
        .collect()
}

/// Collects the latest emoji reaction attached to each user message item ID
/// from hidden `SystemNotice` timeline entries tagged with
/// [`VIBEX_USE_REACTION_CORRELATION_PREFIX`]. When the Bot updates its reaction
/// on the same message, the highest `sequence` wins.
fn collect_user_message_reactions(timeline: &[TimelineItem]) -> HashMap<String, String> {
    let mut by_target: HashMap<String, (i64, String)> = HashMap::new();
    for item in timeline {
        let TimelinePayload::SystemNotice(notice) = &item.payload else {
            continue;
        };
        let Some(target_id) = item
            .provider_correlation_id
            .as_deref()
            .and_then(|corr| corr.strip_prefix(VIBEX_USE_REACTION_CORRELATION_PREFIX))
        else {
            continue;
        };
        let emoji = notice.message.trim();
        if emoji.is_empty() {
            continue;
        }
        match by_target.get(target_id) {
            Some((prev_seq, _)) if *prev_seq > item.sequence => {}
            _ => {
                by_target.insert(target_id.to_string(), (item.sequence, emoji.to_string()));
            }
        }
    }
    by_target
        .into_iter()
        .map(|(target_id, (_, emoji))| (target_id, emoji))
        .collect()
}

/// Smooth ease-out top fade veil rendered with GPUI-native multi-stop linear
/// gradients (note: `mask_linear` is not drawn on GPUI). Two overlapping
/// vertical ramps approximate a cubic ease-out scrim so scrolled messages
/// dissolve seamlessly upward without any visible edge or banding. This veil
/// intentionally remains visible even when the right inspector opens and hides
/// the floating Bot/Group emblem.
fn render_top_fade_glass(theme: SpaceTheme) -> impl IntoElement {
    view()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .h(px(138.0))
        .z_index(1)
        .pointer_events(PointerEvents::None)
        // Long, gentle ease-out tail so the lower edge melts invisibly into the canvas.
        // Note: `nsh_core::geometry::percentage(v)` takes a 0.0..=1.0 fraction (0.5 == 50%).
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(138.0))
                .bg_linear_to_b()
                .gradient_from(with_alpha(theme.canvas_bg, 0.88))
                .gradient_from_position(percentage(0.0))
                .gradient_via(with_alpha(theme.canvas_bg, 0.24))
                .gradient_via_position(percentage(0.50))
                .gradient_to(with_alpha(theme.canvas_bg, 0.0))
                .gradient_to_position(percentage(1.0))
                .pointer_events(PointerEvents::None),
        )
        // Upper densification band so messages fade all the way out at y = 0.
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(92.0))
                .bg_linear_to_b()
                .gradient_from(with_alpha(theme.canvas_bg, 0.92))
                .gradient_from_position(percentage(0.0))
                .gradient_via(with_alpha(theme.canvas_bg, 0.26))
                .gradient_via_position(percentage(0.45))
                .gradient_to(with_alpha(theme.canvas_bg, 0.0))
                .gradient_to_position(percentage(1.0))
                .pointer_events(PointerEvents::None),
        )
}

const STICKY_BOTTOM_THRESHOLD_PX: f32 = 56.0;
const USER_SCROLL_UP_EPSILON_PX: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoScrollAction {
    None,
    ScrollToEnd { animated: bool },
}

/// Deterministic stick-to-bottom & send-to-bottom state machine for chat scroll views.
///
/// - Initial mount jumps straight to the latest message (`animated: false`).
/// - Sending a message forces a smooth scroll to the bottom (`animated: true`)
///   even if the user had scrolled up to read earlier history.
/// - While pinned at the bottom, growing content (optimistic bubble, typing
///   indicator, incoming/streaming replies) tracks the bottom seamlessly.
/// - Any upward scroll immediately unpins so we never fight the user; scrolling
///   back within [`STICKY_BOTTOM_THRESHOLD_PX`] of the bottom re-pins.
#[derive(Debug, Clone)]
struct AutoScrollState {
    pinned_to_bottom: bool,
    initialized: bool,
    pending_send_scroll: bool,
    pending_send_animated: bool,
    programmatic_target_y: Option<f32>,
    /// Tracks the lowest `overflow` observed while `offset_y > overflow`.
    /// `nsh-core` defers clamping `offset_y` downward to the next animation frame
    /// whenever content shrinks or the viewport grows; remembering that floor lets
    /// us distinguish a delayed platform clamp (even after a transient shrink-then-
    /// regrow race during streaming) from a genuine user upward scroll.
    pending_clamp_floor_y: Option<f32>,
    last_offset_y: f32,
    last_viewport_h: f32,
    last_content_h: f32,
}

impl AutoScrollState {
    fn new() -> Self {
        Self {
            pinned_to_bottom: true,
            initialized: false,
            pending_send_scroll: false,
            pending_send_animated: false,
            programmatic_target_y: None,
            pending_clamp_floor_y: None,
            last_offset_y: 0.0,
            last_viewport_h: 0.0,
            last_content_h: 0.0,
        }
    }

    fn request_scroll_to_end(&mut self) {
        self.pinned_to_bottom = true;
        self.pending_send_scroll = true;
        self.pending_send_animated = true;
        self.pending_clamp_floor_y = None;
    }

    fn request_scroll_to_end_immediate(&mut self) {
        self.pinned_to_bottom = true;
        self.pending_send_scroll = true;
        self.pending_send_animated = false;
        self.pending_clamp_floor_y = None;
    }

    fn take_pending_send_scroll(&mut self) -> Option<bool> {
        if self.pending_send_scroll {
            self.pending_send_scroll = false;
            let animated = self.pending_send_animated;
            self.pending_send_animated = false;
            Some(animated)
        } else {
            None
        }
    }

    fn on_geometry_or_scroll(
        &mut self,
        offset_y: f32,
        viewport_h: f32,
        content_h: f32,
    ) -> AutoScrollAction {
        if viewport_h <= 0.5 || content_h <= 0.5 {
            return AutoScrollAction::None;
        }

        let overflow = (content_h - viewport_h).max(0.0);
        let near_bottom = overflow <= 4.0 || (overflow - offset_y) <= STICKY_BOTTOM_THRESHOLD_PX;

        if !self.initialized {
            self.initialized = true;
            self.last_offset_y = offset_y;
            self.last_viewport_h = viewport_h;
            self.last_content_h = content_h;
            let animated = self.pending_send_scroll && self.pending_send_animated && !near_bottom;
            self.pending_send_scroll = false;
            self.pending_send_animated = false;
            self.pending_clamp_floor_y = None;
            if overflow > 1.0 && (overflow - offset_y) > 1.0 {
                self.programmatic_target_y = Some(overflow);
                return AutoScrollAction::ScrollToEnd { animated };
            }
            self.programmatic_target_y = None;
            return AutoScrollAction::None;
        }

        let prev_offset_y = self.last_offset_y;
        let prev_overflow = (self.last_content_h - self.last_viewport_h).max(0.0);
        let content_changed = (content_h - self.last_content_h).abs() > 0.5;
        let viewport_changed = (viewport_h - self.last_viewport_h).abs() > 0.5;
        let scrolled_up = offset_y < prev_offset_y - USER_SCROLL_UP_EPSILON_PX;
        self.last_offset_y = offset_y;
        self.last_viewport_h = viewport_h;
        self.last_content_h = content_h;

        if offset_y > overflow + 0.5 {
            let floor = self
                .pending_clamp_floor_y
                .map_or(overflow, |prev| prev.min(overflow));
            self.pending_clamp_floor_y = Some(floor);
        } else if offset_y > prev_offset_y + 0.5 {
            self.pending_clamp_floor_y = None;
        }

        if self.pending_send_scroll {
            self.pending_send_scroll = false;
            let want_animated = self.pending_send_animated;
            self.pending_send_animated = false;
            self.pinned_to_bottom = true;
            self.pending_clamp_floor_y = None;
            if overflow > 1.0 && (overflow - offset_y) > 1.0 {
                self.programmatic_target_y = Some(overflow);
                return AutoScrollAction::ScrollToEnd {
                    animated: want_animated && !near_bottom,
                };
            }
            self.programmatic_target_y = None;
            return AutoScrollAction::None;
        }

        // Upward movement is user intent UNLESS it matches a same-frame or
        // next-frame deferred platform clamp triggered when content shrinks
        // (e.g. typing indicator replaced by first streaming chunk, markdown
        // reflow) or the viewport grows (e.g. composer dock collapses).
        if scrolled_up {
            let is_platform_clamp = (prev_offset_y > overflow + 0.5 && offset_y >= overflow - 2.0)
                || self
                    .pending_clamp_floor_y
                    .is_some_and(|floor| offset_y >= floor - 2.0)
                || ((content_changed || viewport_changed)
                    && overflow < prev_overflow - 0.5
                    && near_bottom);
            if !is_platform_clamp {
                self.pinned_to_bottom = false;
                self.programmatic_target_y = None;
                self.pending_clamp_floor_y = None;
                return AutoScrollAction::None;
            }
            if offset_y <= overflow + 0.5 {
                self.pending_clamp_floor_y = None;
            }
            if self.pinned_to_bottom && overflow > 1.0 && (overflow - offset_y) > 1.0 {
                self.programmatic_target_y = Some(overflow);
                return AutoScrollAction::ScrollToEnd { animated: false };
            }
            return AutoScrollAction::None;
        }

        if content_changed || viewport_changed {
            if self.pinned_to_bottom {
                if overflow > 1.0 && (overflow - offset_y) > 1.0 {
                    self.programmatic_target_y = Some(overflow);
                    return AutoScrollAction::ScrollToEnd { animated: false };
                }
                self.programmatic_target_y = None;
            } else if overflow <= 4.0 {
                self.pinned_to_bottom = true;
                self.programmatic_target_y = None;
            }
            return AutoScrollAction::None;
        }

        if let Some(target_y) = self.programmatic_target_y {
            if offset_y >= target_y - 6.0 || near_bottom {
                self.programmatic_target_y = None;
                self.pinned_to_bottom = true;
            }
        } else if offset_y > prev_offset_y + 0.5 || !near_bottom {
            self.pinned_to_bottom = near_bottom;
        }

        AutoScrollAction::None
    }
}

#[derive(Clone)]
struct ChatAutoScroll {
    state: Rc<RefCell<AutoScrollState>>,
    send_rev: Signal<u64>,
}

impl ChatAutoScroll {
    fn scroll_to_end_on_send(&self) {
        self.state.borrow_mut().request_scroll_to_end();
        self.send_rev.update(|rev| *rev = rev.wrapping_add(1));
    }

    fn scroll_to_end_immediate(&self) {
        self.state.borrow_mut().request_scroll_to_end_immediate();
        self.send_rev.update(|rev| *rev = rev.wrapping_add(1));
    }
}

fn bind_chat_autoscroll(scroll_ref: ElementRef) -> ChatAutoScroll {
    let state = Rc::new(RefCell::new(AutoScrollState::new()));
    let send_rev = signal(0u64);

    let watch_state = state.clone();
    watch_scroll(
        move || scroll_ref.node(),
        move |event: &ScrollEvent| {
            let action = watch_state.borrow_mut().on_geometry_or_scroll(
                event.offset.y.0,
                event.size.height.0,
                event.content_size.height.0,
            );
            if let AutoScrollAction::ScrollToEnd { animated } = action {
                scroll_ref.scroll_to_end(animated);
            }
        },
    );

    // Fallback in case a send occurs when total scroll content height happens
    // not to change on the next layout commit (so `watch_scroll` does not fire).
    let fallback_state = state.clone();
    effect(move || {
        let rev = send_rev.get();
        if rev == 0 {
            return;
        }
        let st = fallback_state.clone();
        set_timeout(Duration::from_millis(16), move || {
            if send_rev.get_untracked() == rev
                && let Some(animated) = st.borrow_mut().take_pending_send_scroll()
            {
                scroll_ref.scroll_to_end(animated);
            }
        });
    });

    ChatAutoScroll { state, send_rev }
}

/// Optimistic outgoing user message payload rendered immediately on Send before
/// the runtime persists it into `direct_timeline` or `room_messages`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct OptimisticUserMessage {
    text: String,
    attachments: Vec<MessageAttachment>,
}

/// Optimistic outgoing user messages and immediate generating-indicator state
/// for a mounted Direct or Room chat stage.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PendingOutgoingState {
    /// Queued user messages not yet reflected in the persisted snapshot, each
    /// paired with the expected persisted user-message count once committed.
    pending_messages: Vec<(OptimisticUserMessage, usize)>,
    /// True from the moment the user submits a message until a streaming reply,
    /// finalized bot reply, error, or backend turn completion resolves it.
    awaiting_reply: bool,
    baseline_reply_count: usize,
    saw_backend_activity: bool,
    saw_bot_working: bool,
    baseline_error: Option<String>,
    baseline_error_revision: u64,
    suppressed_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct EffectivePendingView {
    optimistic_messages: Vec<OptimisticUserMessage>,
    awaiting_reply: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PendingReconcileOutcome {
    changed: bool,
    /// Unsent optimistic user messages rejected before they were persisted to
    /// the timeline, so the composer can restore them instead of swallowing
    /// user input.
    rejected_messages: Vec<OptimisticUserMessage>,
}

impl PendingOutgoingState {
    fn record_send(
        &mut self,
        text: String,
        attachments: Vec<MessageAttachment>,
        persisted_user_count: usize,
        persisted_reply_count: usize,
        action_error: Option<&str>,
        action_error_revision: u64,
    ) {
        let expected_user_count = persisted_user_count + self.pending_messages.len() + 1;
        self.pending_messages.push((
            OptimisticUserMessage { text, attachments },
            expected_user_count,
        ));
        self.awaiting_reply = true;
        self.baseline_reply_count = persisted_reply_count;
        self.saw_backend_activity = false;
        self.saw_bot_working = false;
        self.baseline_error = action_error.map(str::to_string);
        self.baseline_error_revision = action_error_revision;
        self.suppressed_error = None;
    }

    fn suppress_action_error(&mut self, message: String) {
        self.suppressed_error = Some(message);
    }

    fn clear(&mut self) {
        self.pending_messages.clear();
        self.awaiting_reply = false;
        self.baseline_reply_count = 0;
        self.saw_backend_activity = false;
        self.saw_bot_working = false;
        self.baseline_error = None;
        self.baseline_error_revision = 0;
        self.suppressed_error = None;
    }

    fn detect_new_error(
        &mut self,
        action_error: Option<&str>,
        action_error_revision: u64,
        saw_activity: bool,
    ) -> bool {
        if let Some(err) = action_error
            && self.suppressed_error.as_deref() == Some(err)
        {
            self.baseline_error = self.suppressed_error.take();
            self.baseline_error_revision = action_error_revision;
            return false;
        }
        if action_error.is_none() && saw_activity {
            // Once the host clears the previous error toast after accepting the
            // new send, a subsequent identical error string is a fresh failure.
            self.baseline_error = None;
            self.baseline_error_revision = action_error_revision;
            return false;
        }
        action_error.is_some()
            && (action_error_revision != self.baseline_error_revision
                || action_error != self.baseline_error.as_deref())
    }

    fn effective_direct(
        &self,
        persisted_user_count: usize,
        persisted_reply_count: usize,
        has_active_streaming: bool,
        backend_busy: bool,
        action_error: Option<&str>,
        action_error_revision: u64,
    ) -> EffectivePendingView {
        let mut next = self.clone();
        next.reconcile_direct(
            persisted_user_count,
            persisted_reply_count,
            has_active_streaming,
            backend_busy,
            action_error,
            action_error_revision,
        );
        EffectivePendingView {
            optimistic_messages: next
                .pending_messages
                .into_iter()
                .map(|(msg, _)| msg)
                .collect(),
            awaiting_reply: next.awaiting_reply,
        }
    }

    fn reconcile_direct(
        &mut self,
        persisted_user_count: usize,
        persisted_reply_count: usize,
        has_active_streaming: bool,
        backend_busy: bool,
        action_error: Option<&str>,
        action_error_revision: u64,
    ) -> PendingReconcileOutcome {
        let before = self.clone();
        self.pending_messages
            .retain(|(_, expected)| persisted_user_count < *expected);
        let mut rejected_messages = Vec::new();

        if self.awaiting_reply {
            if backend_busy || has_active_streaming {
                self.saw_backend_activity = true;
            }
            let new_error = self.detect_new_error(
                action_error,
                action_error_revision,
                self.saw_backend_activity,
            );
            if new_error {
                rejected_messages = self
                    .pending_messages
                    .drain(..)
                    .map(|(msg, _)| msg)
                    .collect();
            }
            if has_active_streaming
                || persisted_reply_count > self.baseline_reply_count
                || new_error
                || (self.saw_backend_activity && !backend_busy && self.pending_messages.is_empty())
            {
                self.awaiting_reply = false;
                self.saw_backend_activity = false;
            }
        }

        PendingReconcileOutcome {
            changed: *self != before,
            rejected_messages,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn effective_room(
        &self,
        persisted_user_count: usize,
        persisted_reply_count: usize,
        latest_user_routed_empty: bool,
        has_active_streaming: bool,
        working_count: usize,
        is_sending: bool,
        action_error: Option<&str>,
        action_error_revision: u64,
    ) -> EffectivePendingView {
        let mut next = self.clone();
        next.reconcile_room(
            persisted_user_count,
            persisted_reply_count,
            latest_user_routed_empty,
            has_active_streaming,
            working_count,
            is_sending,
            action_error,
            action_error_revision,
        );
        EffectivePendingView {
            optimistic_messages: next
                .pending_messages
                .into_iter()
                .map(|(msg, _)| msg)
                .collect(),
            awaiting_reply: next.awaiting_reply,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn reconcile_room(
        &mut self,
        persisted_user_count: usize,
        persisted_reply_count: usize,
        latest_user_routed_empty: bool,
        has_active_streaming: bool,
        working_count: usize,
        is_sending: bool,
        action_error: Option<&str>,
        action_error_revision: u64,
    ) -> PendingReconcileOutcome {
        let before = self.clone();
        self.pending_messages
            .retain(|(_, expected)| persisted_user_count < *expected);
        let mut rejected_messages = Vec::new();

        if self.awaiting_reply {
            if is_sending || working_count > 0 || has_active_streaming {
                self.saw_backend_activity = true;
            }
            if working_count > 0 {
                self.saw_bot_working = true;
            }
            let new_error = self.detect_new_error(
                action_error,
                action_error_revision,
                self.saw_backend_activity,
            );
            if new_error {
                rejected_messages = self
                    .pending_messages
                    .drain(..)
                    .map(|(msg, _)| msg)
                    .collect();
            }
            let unrouted_done =
                self.pending_messages.is_empty() && !is_sending && latest_user_routed_empty;
            let bots_finished =
                self.saw_bot_working && working_count == 0 && !is_sending && !has_active_streaming;

            if has_active_streaming
                || persisted_reply_count > self.baseline_reply_count
                || new_error
                || unrouted_done
                || bots_finished
            {
                self.awaiting_reply = false;
                self.saw_backend_activity = false;
                self.saw_bot_working = false;
            }
        }

        PendingReconcileOutcome {
            changed: *self != before,
            rejected_messages,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn restore_rejected_bot_messages_to_composer(
    scope_key: &str,
    mut rejected_messages: Vec<OptimisticUserMessage>,
    staged_attachments_empty: bool,
    composer_text: Signal<String>,
    inline_attachments: Stored<BotComposerInlineAttachmentState>,
    composer_caret_utf16: Stored<std::cell::Cell<u32>>,
    composer_input_ref: ElementRef,
    bridge: &Arc<BotSpaceBridge>,
) {
    if rejected_messages.is_empty()
        || !staged_attachments_empty
        || !composer_text.with_untracked(|t| t.trim().is_empty())
    {
        return;
    }
    let (restored_text, attachments) = if rejected_messages.len() == 1 {
        let msg = rejected_messages.remove(0);
        let restored = inline_attachments.with(|state| {
            state.rehydrate_from_queued_message(scope_key, &msg.text, &msg.attachments)
        });
        (restored, msg.attachments)
    } else {
        let mut combined_text = String::new();
        let mut combined_attachments = Vec::new();
        for msg in rejected_messages {
            if !msg.text.trim().is_empty() {
                if !combined_text.is_empty() {
                    combined_text.push('\n');
                }
                combined_text.push_str(&msg.text);
            }
            for mut att in msg.attachments {
                att.inline_text_offset = None;
                combined_attachments.push(att);
            }
        }
        let restored = inline_attachments.with(|state| {
            state.rehydrate_from_queued_message(scope_key, &combined_text, &combined_attachments)
        });
        (restored, combined_attachments)
    };
    if restored_text.trim().is_empty() && attachments.is_empty() {
        return;
    }
    let caret_end = u32::try_from(restored_text.encode_utf16().count()).unwrap_or(u32::MAX);
    composer_caret_utf16.with(|c| c.set(caret_end));
    composer_text.set(restored_text.clone());
    composer_input_ref.set_selection(caret_end, caret_end);
    bridge.send(BotSpaceCommand::SetComposerDraft {
        scope_key: scope_key.to_string(),
        text: restored_text,
    });
    if !attachments.is_empty() {
        bridge.send(BotSpaceCommand::RestoreComposerAttachments {
            scope_key: scope_key.to_string(),
            attachments,
        });
    }
}

fn direct_timeline_counts(timeline: &[TimelineItem]) -> (usize, usize) {
    let mut user_count = 0usize;
    let mut reply_count = 0usize;
    for item in timeline {
        match &item.payload {
            TimelinePayload::UserMessage(msg)
                if !is_hidden_internal_bot_trigger(msg)
                    && (!msg.text.trim().is_empty() || !msg.attachments.is_empty()) =>
            {
                user_count += 1;
            }
            TimelinePayload::AgentMessage(msg)
                if !msg.text.trim().is_empty() && !is_bot_quiet_reply(&msg.text) =>
            {
                reply_count += 1;
            }
            TimelinePayload::Error(_) => {
                reply_count += 1;
            }
            _ => {}
        }
    }
    (user_count, reply_count)
}

fn room_message_counts(messages: &[BotRoomMessage]) -> (usize, usize, bool) {
    let mut user_count = 0usize;
    let mut bot_count = 0usize;
    let mut latest_user_routed_empty = false;
    for msg in messages {
        match msg.sender_kind {
            BotRoomSenderKind::User => {
                user_count += 1;
                latest_user_routed_empty = msg.routed_bot_ids.is_empty();
            }
            BotRoomSenderKind::Bot => {
                bot_count += 1;
            }
            BotRoomSenderKind::System => {}
        }
    }
    (user_count, bot_count, latest_user_routed_empty)
}

/// Evaluates the staggered opacity & radius wave for one dot (`0..3`) in the
/// compact 3-dot generating indicator bubble.
fn typing_dot_wave(time_secs: f32, index: usize, reduced: bool) -> (f32, f32) {
    if reduced {
        let alpha = if index == 1 { 0.72 } else { 0.34 };
        return (alpha, 3.1);
    }
    const PERIOD_SECS: f32 = 1.25;
    let phase = time_secs.rem_euclid(PERIOD_SECS) / PERIOD_SECS;
    let center = 0.16 + (index as f32) * 0.24;
    let mut dist = (phase - center).abs();
    if dist > 0.5 {
        dist = 1.0 - dist;
    }
    let wave = if dist < 0.26 {
        0.5 * (1.0 + (std::f32::consts::PI * dist / 0.26).cos())
    } else {
        0.0
    };
    let alpha = 0.28 + 0.58 * wave;
    let radius = 3.0 + 0.45 * wave;
    (alpha, radius)
}

fn render_typing_dots_canvas(dot_color: Hsla, avatar_clock: AvatarLiveClock) -> impl IntoElement {
    canvas(move || {
        let reduced = crate::effective_reduce_motion();
        let t = avatar_clock.time_secs();
        let mut p = Painter::new();
        for i in 0..3 {
            let (alpha, r) = typing_dot_wave(t, i, reduced);
            let cx = 5.0 + (i as f32) * 11.0;
            let cy = 5.0;
            p = p
                .begin_path()
                .arc(cx, cy, r, 0.0, std::f32::consts::TAU)
                .fill_style(with_alpha(dot_color, alpha))
                .fill();
        }
        p
    })
    .w(px(32.0))
    .h(px(10.0))
}

/// Compact left-aligned rounded Bot bubble with 3 neutral gray pulsing dots,
/// rendered immediately after sending a message while waiting for the first
/// streamed token or final reply.
fn render_typing_indicator(theme: SpaceTheme, avatar_clock: AvatarLiveClock) -> impl IntoElement {
    view()
        .w_full()
        .pt(px(10.0))
        .flex_row()
        .items_center()
        .child(
            view()
                .px(px(15.0))
                .py(px(12.0))
                .rounded(px(19.0))
                .rounded_bl(px(5.0))
                .bg(theme.bot_bubble_bg)
                .items_center()
                .justify_center()
                .child(render_typing_dots_canvas(theme.fg_secondary, avatar_clock)),
        )
}

/// Renders an optimistic outgoing user bubble matching the persisted user
/// message styling (including right-aligned image thumbnail strip and inline
/// attachment chips) so replacement is visually seamless.
#[allow(clippy::too_many_arguments)]
fn render_optimistic_user_row(
    msg: &OptimisticUserMessage,
    known_entities: &[vibex_ui::inline_token::KnownInlineEntity],
    bot_visuals: &[BotTokenVisual],
    locale: BotSpaceLocale,
    appearance: &BotSpaceAppearance,
    bridge: Arc<BotSpaceBridge>,
    top_gap: Points,
    same_as_prev: bool,
    same_as_next: bool,
    user_max_w: Length,
    theme: SpaceTheme,
) -> impl IntoElement {
    let mut bubble = view()
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .overflow_hidden()
        .px(px(14.0))
        .py(px(9.5))
        .rounded(px(19.0))
        .bg(theme.user_bubble_bg);
    if !msg.text.trim().is_empty() || !msg.attachments.is_empty() {
        bubble = bubble.child(render_user_message_with_tokens_and_attachments(
            &msg.text,
            &msg.attachments,
            known_entities,
            bot_visuals,
            locale,
            theme,
            appearance,
            bridge.clone(),
        ));
    }
    if same_as_prev {
        bubble = bubble.rounded_tr(px(7.0));
    }
    if same_as_next {
        bubble = bubble.rounded_br(px(7.0));
    } else {
        bubble = bubble.rounded_br(px(5.0));
    }

    let bubble_wrap = view()
        .relative()
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .max_w(user_max_w)
        .child(bubble);

    let mut col = view()
        .w_full()
        .min_w(px(0.0))
        .pt(top_gap)
        .flex_col()
        .items_end();

    if let Some(strip) =
        render_user_message_thumbnail_strip(&msg.text, &msg.attachments, theme, bridge)
    {
        col = col.child(view().max_w(user_max_w).child(strip));
    }

    col.child(
        view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .child(bubble_wrap),
    )
}

/// Derives the Direct Bot header avatar's animated behavioral state, mood, and
/// optional gaze override from the live conversation state.
fn worker_belongs_to_direct_topic(
    worker: &BotWorkerSummary,
    active_session_id: Option<&VibexSessionId>,
) -> bool {
    match (active_session_id, worker.parent_session_id.as_ref()) {
        (Some(active_sid), Some(parent_sid)) => parent_sid == active_sid,
        _ => true,
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn derive_direct_avatar_behavior(
    status: &BotStatusSnapshot,
    timeline: &[TimelineItem],
    has_active_streaming: bool,
    is_sending: bool,
    awaiting_reply: bool,
    has_soul_drift: bool,
    has_action_error: bool,
    user_is_typing: bool,
) -> (AvatarMotionState, AvatarMood, Option<GazeTarget>) {
    derive_direct_avatar_behavior_with_session_state(
        status,
        timeline,
        has_active_streaming,
        is_sending,
        awaiting_reply,
        has_soul_drift,
        has_action_error,
        user_is_typing,
        None,
        None,
        &[],
    )
}

#[allow(clippy::too_many_arguments)]
fn derive_direct_avatar_behavior_with_session_state(
    status: &BotStatusSnapshot,
    timeline: &[TimelineItem],
    has_active_streaming: bool,
    is_sending: bool,
    awaiting_reply: bool,
    has_soul_drift: bool,
    has_action_error: bool,
    user_is_typing: bool,
    active_session_id: Option<&VibexSessionId>,
    direct_session_running: Option<bool>,
    suppressed_permission_ids: &[String],
) -> (AvatarMotionState, AvatarMood, Option<GazeTarget>) {
    if status.bot.paused || matches!(status.expression, BotExpressionState::Paused) {
        return (AvatarMotionState::Paused, AvatarMood::Neutral, None);
    }

    // Inspect the current open turn (items after the last user message).
    let turn_start = timeline
        .iter()
        .rposition(|item| matches!(item.payload, TimelinePayload::UserMessage(_)))
        .map(|idx| idx + 1)
        .unwrap_or(0);
    let mut turn_has_final_answer = false;
    let mut turn_has_tool_activity = false;
    let mut turn_has_reasoning = false;
    let mut pending_permission_ids = HashSet::new();
    let mut pending_elicitation_depth = 0isize;
    for item in &timeline[turn_start..] {
        match &item.payload {
            TimelinePayload::AgentMessage(msg)
                if !msg.text.trim().is_empty() && !is_bot_quiet_reply(&msg.text) =>
            {
                turn_has_final_answer = true;
            }
            TimelinePayload::ToolCall(_)
            | TimelinePayload::Command(_)
            | TimelinePayload::FileOperation(_)
            | TimelinePayload::WebSearch(_)
            | TimelinePayload::ImageGeneration(_) => {
                turn_has_tool_activity = true;
            }
            TimelinePayload::Reasoning(_) | TimelinePayload::Plan(_) => {
                turn_has_reasoning = true;
            }
            TimelinePayload::PermissionRequest(req) => {
                let req_id = req.id.as_str();
                if !suppressed_permission_ids.iter().any(|id| id == req_id) {
                    pending_permission_ids.insert(req_id);
                }
            }
            TimelinePayload::PermissionResolution(res) => {
                pending_permission_ids.remove(res.request_id.as_str());
            }
            TimelinePayload::ElicitationRequest(_) => {
                pending_elicitation_depth += 1;
            }
            TimelinePayload::ElicitationResolution(_) => {
                pending_elicitation_depth = (pending_elicitation_depth - 1).max(0);
            }
            _ => {}
        }
    }

    let has_blocking_ui_surface = resolve_session_ui_surfaces(timeline)
        .values()
        .any(|surface| surface.is_blocking() && !surface.is_settled());

    if !status.needs_you.is_empty()
        || matches!(status.expression, BotExpressionState::NeedsYou)
        || has_action_error
        || has_soul_drift
        || !pending_permission_ids.is_empty()
        || pending_elicitation_depth > 0
        || has_blocking_ui_surface
    {
        return (AvatarMotionState::Blocked, AvatarMood::Neutral, None);
    }

    // When the desktop host reports the 1:1 home session's exact running state,
    // trust it over `status.expression` so group-room replies never leak a
    // Thinking (3-dot) state into an idle 1:1 direct chat.
    let backend_working =
        direct_session_running.unwrap_or(matches!(status.expression, BotExpressionState::Working));
    let active_turn_in_flight =
        !turn_has_final_answer && (is_sending || awaiting_reply || backend_working);
    let has_topic_active_workers = status
        .active_workers
        .iter()
        .any(|worker| worker_belongs_to_direct_topic(worker, active_session_id));

    if has_active_streaming
        || has_topic_active_workers
        || (active_turn_in_flight && turn_has_tool_activity)
    {
        return (AvatarMotionState::Working, AvatarMood::Neutral, None);
    }

    if active_turn_in_flight
        || (is_sending || awaiting_reply || backend_working)
        || (!turn_has_final_answer && turn_has_reasoning)
    {
        return (AvatarMotionState::Thinking, AvatarMood::Neutral, None);
    }

    let has_topic_pending_waits = status
        .pending_waits
        .iter()
        .any(|wait| active_session_id.is_none_or(|sid| &wait.session_id == sid));
    if has_topic_pending_waits
        || (matches!(status.expression, BotExpressionState::Waiting)
            && (active_session_id.is_none() || status.pending_waits.is_empty()))
    {
        return (AvatarMotionState::Waiting, AvatarMood::Neutral, None);
    }

    if matches!(status.expression, BotExpressionState::Celebration) {
        return (AvatarMotionState::Done, AvatarMood::Happy, None);
    }

    if user_is_typing {
        return (
            AvatarMotionState::Idle,
            AvatarMood::Eager,
            Some(GazeTarget { x: 0.0, y: 0.42 }),
        );
    }

    (AvatarMotionState::Idle, AvatarMood::Neutral, None)
}

#[derive(Clone, PartialEq)]
struct DirectHeaderMemo {
    bot_id: BotId,
    name: String,
    avatar: BotAvatar,
    expression: BotExpressionState,
    motion_state: AvatarMotionState,
    base_mood: AvatarMood,
    gaze: Option<GazeTarget>,
    is_busy: bool,
    has_active_workers: bool,
    has_soul_drift: bool,
    managed_count: usize,
    managed_controlled_count: usize,
    home_session_count: usize,
    active_session_id: Option<VibexSessionId>,
    active_topic_title: String,
    active_topic_raw_title: String,
    active_topic_is_home: bool,
    active_topic_is_archived: bool,
    left_sidebar_visible: bool,
    live_active_here: bool,
    live_active_other_bot: Option<String>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

fn is_btw_command(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    bytes.len() >= 5
        && bytes[..4].eq_ignore_ascii_case(b"/btw")
        && trimmed[4..].starts_with(char::is_whitespace)
}

#[derive(Clone, PartialEq)]
struct DirectComposerStyleMemo {
    bot_name: String,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

#[derive(Clone, PartialEq)]
struct ComposerQueueTrayMemo {
    scope_key: String,
    items: Vec<BotComposerQueueItem>,
    paused: bool,
    steering_queue_id: Option<u64>,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

#[derive(Clone, PartialEq)]
struct ComposerReplyQuoteMemo {
    quote: (String, String),
    accent: Hsla,
    tint: Hsla,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

fn direct_composer_queue_tray_memo(
    snap: &BotSpaceSnapshot,
    bot_id: &BotId,
    theme: SpaceTheme,
) -> Option<ComposerQueueTrayMemo> {
    if !snap.statuses.iter().any(|s| s.bot.id == *bot_id) {
        return None;
    }
    let scope_key = snap.direct_scope_key_for(bot_id);
    let items = snap.queued_messages_for(&scope_key);
    if items.is_empty() {
        return None;
    }
    Some(ComposerQueueTrayMemo {
        paused: snap.is_queue_paused(&scope_key),
        steering_queue_id: snap.steering_queue_item_id(&scope_key),
        items: items.to_vec(),
        scope_key,
        content_max_w: content_max_w_length(&snap.appearance),
        locale: snap.locale,
        theme,
    })
}

fn room_composer_queue_tray_memo(
    snap: &BotSpaceSnapshot,
    room_id: &str,
    room_scope_key: &str,
    theme: SpaceTheme,
) -> Option<ComposerQueueTrayMemo> {
    if !snap.rooms.iter().any(|r| r.id == room_id) {
        return None;
    }
    let items = snap.queued_messages_for(room_scope_key);
    if items.is_empty() {
        return None;
    }
    Some(ComposerQueueTrayMemo {
        scope_key: room_scope_key.to_string(),
        items: items.to_vec(),
        paused: snap.is_queue_paused(room_scope_key),
        steering_queue_id: snap.steering_queue_item_id(room_scope_key),
        content_max_w: content_max_w_length(&snap.appearance),
        locale: snap.locale,
        theme,
    })
}

#[derive(Clone, PartialEq)]
struct DirectOffersMemo {
    bot_id: BotId,
    tile_color: BotAvatarColor,
    offers: Vec<BotOfferCard>,
    content_max_w: Length,
    theme: SpaceTheme,
}

/// Constant bottom padding reserved on the direct conversation stream so the
/// floating bottom-left activity pill never occludes the final bubble and
/// toggling pill visibility never alters scroll content height or invalidates
/// the stream memo.
const DIRECT_STREAM_BOTTOM_PADDING_PX: f32 = 48.0;
const ACTIVITY_PILL_COMPOSER_GAP_PX: f32 = 2.0;

#[derive(Clone, PartialEq)]
struct BotVisualRef {
    name: String,
    avatar: BotAvatar,
}

#[derive(Clone, PartialEq)]
enum DirectStreamEntry {
    UserMessage {
        item_id: String,
        text: String,
        attachments: Vec<MessageAttachment>,
        reaction: Option<String>,
        ts_ms: i64,
    },
    AgentMessage {
        item_id: String,
        text: String,
        ts_ms: i64,
    },
    BotBubble {
        text: String,
        ts_ms: i64,
    },
    StreamingBot {
        text: String,
        ts_ms: i64,
    },
    UiSurface {
        surface: Box<ResolvedUiSurface>,
        ts_ms: i64,
    },
    BotEvent {
        event: BotTimelineEventPayload,
        target_visual: Option<BotVisualRef>,
        ts_ms: i64,
    },
    AvatarUpdated {
        item_id: String,
        event: BotTimelineEventPayload,
        target_visual: Option<BotVisualRef>,
        ts_ms: i64,
    },
    LiveCoPilotSummary {
        item_id: String,
        summary: Box<BotLiveSummary>,
        ts_ms: i64,
    },
    Elicitation {
        request: ElicitationRequest,
        resolution: Option<ElicitationResolution>,
        ts_ms: i64,
    },
    Error {
        message: String,
        ts_ms: i64,
    },
}

impl DirectStreamEntry {
    fn kind(&self) -> DirectEntryKind {
        match self {
            Self::UserMessage { .. } => DirectEntryKind::User,
            Self::AgentMessage { .. } | Self::BotBubble { .. } | Self::StreamingBot { .. } => {
                DirectEntryKind::Bot
            }
            Self::UiSurface { .. } | Self::Elicitation { .. } => DirectEntryKind::Form,
            Self::BotEvent { .. }
            | Self::AvatarUpdated { .. }
            | Self::LiveCoPilotSummary { .. }
            | Self::Error { .. } => DirectEntryKind::System,
        }
    }

    fn ts_ms(&self) -> i64 {
        match self {
            Self::UserMessage { ts_ms, .. }
            | Self::AgentMessage { ts_ms, .. }
            | Self::BotBubble { ts_ms, .. }
            | Self::StreamingBot { ts_ms, .. }
            | Self::UiSurface { ts_ms, .. }
            | Self::BotEvent { ts_ms, .. }
            | Self::AvatarUpdated { ts_ms, .. }
            | Self::LiveCoPilotSummary { ts_ms, .. }
            | Self::Elicitation { ts_ms, .. }
            | Self::Error { ts_ms, .. } => *ts_ms,
        }
    }
}

#[derive(Clone, PartialEq)]
struct DirectNeedsYouCardMemo {
    entry: BotNeedsYouEntry,
    is_other_topic: bool,
}

#[derive(Clone, PartialEq)]
struct DirectEmptyHeroMemo {
    avatar: BotAvatar,
    expression: BotExpressionState,
    description: String,
}

#[derive(Clone, PartialEq)]
struct DirectBannersMemo {
    bot_id: BotId,
    tile_color: BotAvatarColor,
    fresh_chat_undo: Option<(VibexSessionId, usize)>,
    paused: bool,
    has_soul_drift: bool,
    active_worker_links: Vec<(VibexSessionId, String)>,
    is_initial_empty: bool,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

fn direct_banners_memo(
    snap: &BotSpaceSnapshot,
    bot_id: &BotId,
    is_initial_empty: bool,
    theme: SpaceTheme,
) -> Option<DirectBannersMemo> {
    let status = snap.statuses.iter().find(|s| s.bot.id == *bot_id)?;
    let bot = &status.bot;
    let active_session_id = snap.active_session_id_for(bot_id);
    let has_soul_drift = snap
        .direct_memory
        .as_ref()
        .is_some_and(|m| m.soul_drift.is_some());

    let fresh_chat_undo = snap
        .direct_undo_previous_home_session_id
        .as_ref()
        .filter(|sid| bot.home_session_id.as_ref() != Some(*sid))
        .map(|prev_sid| {
            let prev_msg_count = snap
                .direct_home_sessions
                .iter()
                .find(|s| s.bot_id == bot.id && &s.session_id == prev_sid)
                .map(|s| s.message_count)
                .unwrap_or(0);
            (prev_sid.clone(), prev_msg_count)
        });

    let active_worker_links: Vec<(VibexSessionId, String)> = status
        .active_workers
        .iter()
        .filter(|worker| worker_belongs_to_direct_topic(worker, active_session_id.as_ref()))
        .filter_map(|worker| {
            worker
                .child_session_id
                .clone()
                .map(|sid| (sid, worker.title.clone()))
        })
        .collect();

    Some(DirectBannersMemo {
        bot_id: bot.id.clone(),
        tile_color: bot.avatar.tile_color,
        fresh_chat_undo,
        paused: bot.paused,
        has_soul_drift,
        active_worker_links,
        is_initial_empty,
        content_max_w: content_max_w_length(&snap.appearance),
        locale: snap.locale,
        theme,
    })
}

#[derive(Clone, PartialEq)]
struct DirectNeedsYouMemo {
    bot_id: BotId,
    bot_name: String,
    tile_color: BotAvatarColor,
    needs_you: Vec<DirectNeedsYouCardMemo>,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

fn direct_needs_you_memo(
    snap: &BotSpaceSnapshot,
    bot_id: &BotId,
    theme: SpaceTheme,
) -> Option<DirectNeedsYouMemo> {
    let status = snap.statuses.iter().find(|s| s.bot.id == *bot_id)?;
    let bot = &status.bot;
    let active_session_id = snap.active_session_id_for(bot_id);
    let topics_for_bot = if status.needs_you.is_empty() {
        &[][..]
    } else {
        snap.topics_for_bot(&bot.id)
    };
    let needs_you: Vec<DirectNeedsYouCardMemo> = status
        .needs_you
        .iter()
        .map(|entry| {
            let is_other_topic = active_session_id
                .as_ref()
                .is_some_and(|cur| cur != &entry.session_id)
                && topics_for_bot
                    .iter()
                    .any(|t| t.session_id == entry.session_id);
            DirectNeedsYouCardMemo {
                entry: entry.clone(),
                is_other_topic,
            }
        })
        .collect();

    Some(DirectNeedsYouMemo {
        bot_id: bot.id.clone(),
        bot_name: bot.name.clone(),
        tile_color: bot.avatar.tile_color,
        needs_you,
        content_max_w: content_max_w_length(&snap.appearance),
        locale: snap.locale,
        theme,
    })
}

#[derive(Clone, PartialEq)]
struct DirectStreamMemo {
    bot_id: BotId,
    bot_name: String,
    tile_color: BotAvatarColor,
    active_session_id: Option<VibexSessionId>,
    entries: Vec<DirectStreamEntry>,
    optimistic_messages: Vec<OptimisticUserMessage>,
    btw: Option<BotBtwResponse>,
    show_pending_reset_divider: bool,
    can_undo_pending_reset: bool,
    show_typing: bool,
    show_proactive_greeting_chips: bool,
    empty_hero: Option<DirectEmptyHeroMemo>,
    known_entities: Vec<KnownInlineEntity>,
    bot_visuals: Vec<BotTokenVisual>,
    appearance: BotSpaceAppearance,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

fn direct_stream_memo(
    snap: &BotSpaceSnapshot,
    bot_id: &BotId,
    pending: &PendingOutgoingState,
    theme: SpaceTheme,
) -> Option<DirectStreamMemo> {
    let status = snap.statuses.iter().find(|s| s.bot.id == *bot_id)?;
    let bot = &status.bot;
    let active_session_id = snap.active_session_id_for(bot_id);
    let is_working = snap.is_direct_session_generating(bot_id, active_session_id.as_ref(), status);

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let (visible_entries, has_active_streaming) =
        collect_direct_chat_entries(&snap.direct_timeline);
    let (persisted_user_count, persisted_reply_count) =
        direct_timeline_counts(&snap.direct_timeline);
    let effective_pending = pending.effective_direct(
        persisted_user_count,
        persisted_reply_count,
        has_active_streaming,
        is_working,
        snap.action_error.as_deref(),
        snap.action_error_revision,
    );
    let user_reactions = if snap.appearance.message_reactions_enabled {
        collect_user_message_reactions(&snap.direct_timeline)
    } else {
        HashMap::new()
    };
    let elicitation_resolutions: HashMap<&str, &ElicitationResolution> = snap
        .direct_timeline
        .iter()
        .filter_map(|item| match &item.payload {
            TimelinePayload::ElicitationResolution(res) => Some((res.request_id.as_str(), res)),
            _ => None,
        })
        .collect();
    let resolved_ui_surfaces = resolve_session_ui_surfaces(&snap.direct_timeline);
    let has_pending_elicitation = snap.direct_timeline.iter().any(|item| {
        matches!(
            &item.payload,
            TimelinePayload::ElicitationRequest(req)
                if req.status == vibex_core::ElicitationRequestStatus::Pending
                    && !elicitation_resolutions.contains_key(req.id.as_str())
        )
    });
    let has_blocking_ui_surface = resolved_ui_surfaces
        .values()
        .any(|surface| surface.is_blocking() && !surface.is_settled());
    let has_blocking_form = has_pending_elicitation || has_blocking_ui_surface;

    let mut entries = Vec::with_capacity(visible_entries.len());
    for entry in visible_entries {
        match entry {
            DirectRenderEntry::UiSurface { surface_id, ts_ms } => {
                if let Some(surface) = resolved_ui_surfaces.get(&surface_id).cloned() {
                    entries.push(DirectStreamEntry::UiSurface {
                        surface: Box::new(surface),
                        ts_ms,
                    });
                }
            }
            DirectRenderEntry::StreamingBot { text, ts_ms } => {
                entries.push(DirectStreamEntry::StreamingBot { text, ts_ms });
            }
            DirectRenderEntry::BotBubble { text, ts_ms, .. } => {
                entries.push(DirectStreamEntry::BotBubble { text, ts_ms });
            }
            DirectRenderEntry::TimelineItem {
                orig_idx, ts_ms, ..
            } => {
                let item = &snap.direct_timeline[orig_idx];
                match &item.payload {
                    TimelinePayload::UserMessage(msg) => {
                        let item_id = item.id.as_str().to_string();
                        let reaction = user_reactions.get(item_id.as_str()).cloned();
                        entries.push(DirectStreamEntry::UserMessage {
                            item_id,
                            text: msg.text.clone(),
                            attachments: msg.attachments.clone(),
                            reaction,
                            ts_ms,
                        });
                    }
                    TimelinePayload::AgentMessage(msg) => {
                        entries.push(DirectStreamEntry::AgentMessage {
                            item_id: item.id.as_str().to_string(),
                            text: msg.text.clone(),
                            ts_ms,
                        });
                    }
                    TimelinePayload::SystemNotice(notice) => {
                        let correlation = item
                            .provider_correlation_id
                            .as_deref()
                            .or_else(|| item.correlation_id.as_ref().map(|c| c.as_str()));
                        if let Some(event) = BotTimelineEventPayload::try_parse_from_notice(
                            correlation,
                            &notice.message,
                        ) {
                            let target_visual = event
                                .bot_id
                                .as_ref()
                                .and_then(|id| status_by_id.get(id))
                                .map(|s| BotVisualRef {
                                    name: s.bot.name.clone(),
                                    avatar: s.bot.avatar.clone(),
                                });
                            if event.kind == BotTimelineEventKind::UpdatedAvatar {
                                entries.push(DirectStreamEntry::AvatarUpdated {
                                    item_id: item.id.as_str().to_string(),
                                    event,
                                    target_visual,
                                    ts_ms,
                                });
                            } else {
                                entries.push(DirectStreamEntry::BotEvent {
                                    event,
                                    target_visual,
                                    ts_ms,
                                });
                            }
                        } else if let Some(summary) =
                            parse_live_summary_notice(correlation, &notice.message)
                        {
                            entries.push(DirectStreamEntry::LiveCoPilotSummary {
                                item_id: item.id.as_str().to_string(),
                                summary: Box::new(summary),
                                ts_ms,
                            });
                        }
                    }
                    TimelinePayload::ElicitationRequest(req) => {
                        entries.push(DirectStreamEntry::Elicitation {
                            request: req.clone(),
                            resolution: elicitation_resolutions
                                .get(req.id.as_str())
                                .copied()
                                .cloned(),
                            ts_ms,
                        });
                    }
                    TimelinePayload::Error(err) => {
                        entries.push(DirectStreamEntry::Error {
                            message: err.message.clone(),
                            ts_ms,
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    let btw = snap
        .direct_btw
        .as_ref()
        .filter(|b| b.bot_id == bot.id)
        .cloned();

    let pending_reset_at_ms =
        snap.pending_context_reset_at_ms_for(&bot.id, active_session_id.as_ref());
    let already_rendered_reset_divider = pending_reset_at_ms.is_some_and(|pending_ms| {
        snap.direct_timeline.iter().any(|item| {
            let correlation = item
                .provider_correlation_id
                .as_deref()
                .or_else(|| item.correlation_id.as_ref().map(|c| c.as_str()));
            item.timestamp_ms >= pending_ms
                && matches!(
                    &item.payload,
                    TimelinePayload::SystemNotice(notice)
                        if BotTimelineEventPayload::try_parse_from_notice(
                            correlation,
                            &notice.message,
                        )
                        .is_some_and(|ev| ev.kind == BotTimelineEventKind::ContextReset)
                )
        })
    });
    let show_pending_reset_divider =
        pending_reset_at_ms.is_some() && !already_rendered_reset_divider;
    let can_undo_pending_reset = show_pending_reset_divider
        && effective_pending.optimistic_messages.is_empty()
        && !is_working
        && !effective_pending.awaiting_reply
        && active_session_id.is_some();

    let is_direct_topic_needs_you = |entry: &BotNeedsYouEntry| -> bool {
        entry.worker_session_id.is_none()
            && active_session_id
                .as_ref()
                .is_none_or(|sid| &entry.session_id == sid)
    };
    let has_direct_topic_needs_you = status.needs_you.iter().any(is_direct_topic_needs_you);
    let has_pending_approval = status
        .needs_you
        .iter()
        .any(|entry| entry.approval_request_id.is_some() && is_direct_topic_needs_you(entry));
    let show_typing = (is_working || effective_pending.awaiting_reply)
        && !has_active_streaming
        && !has_pending_approval
        && !has_blocking_form;

    let show_proactive_greeting_chips = !entries.is_empty()
        && persisted_user_count == 0
        && effective_pending.optimistic_messages.is_empty()
        && !has_active_streaming
        && !show_typing
        && !has_direct_topic_needs_you
        && !has_blocking_form;

    let is_initial_empty = entries.is_empty()
        && effective_pending.optimistic_messages.is_empty()
        && !has_direct_topic_needs_you
        && !show_typing
        && !show_pending_reset_divider;
    let empty_hero = is_initial_empty.then(|| DirectEmptyHeroMemo {
        avatar: bot.avatar.clone(),
        expression: status.expression,
        description: bot.description.clone(),
    });

    let (known_entities, bot_visuals) = build_referenced_inline_context(
        snap,
        entries
            .iter()
            .filter_map(|entry| match entry {
                DirectStreamEntry::UserMessage { text, .. }
                | DirectStreamEntry::AgentMessage { text, .. }
                | DirectStreamEntry::BotBubble { text, .. }
                | DirectStreamEntry::StreamingBot { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .chain(
                effective_pending
                    .optimistic_messages
                    .iter()
                    .map(|msg| msg.text.as_str()),
            ),
    );

    Some(DirectStreamMemo {
        bot_id: bot.id.clone(),
        bot_name: bot.name.clone(),
        tile_color: bot.avatar.tile_color,
        active_session_id,
        entries,
        optimistic_messages: effective_pending.optimistic_messages,
        btw,
        show_pending_reset_divider,
        can_undo_pending_reset,
        show_typing,
        show_proactive_greeting_chips,
        empty_hero,
        known_entities,
        bot_visuals,
        appearance: snap.appearance.clone(),
        locale: snap.locale,
        theme,
    })
}

#[derive(Clone, PartialEq)]
struct DirectComposerTopMemo {
    actionable_error_text: Option<String>,
    active_plan: Option<BotActivePlan>,
    tile_color: BotAvatarColor,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

fn direct_composer_top_memo(
    snap: &BotSpaceSnapshot,
    bot_id: &BotId,
    dismissed_plan_key: Option<&str>,
    theme: SpaceTheme,
) -> Option<DirectComposerTopMemo> {
    let status = snap.statuses.iter().find(|s| s.bot.id == *bot_id)?;
    let actionable_error_text = snap
        .active_bot_runtime_state
        .as_ref()
        .and_then(|st| st.actionable_error.as_ref())
        .map(|err| {
            let mut msg = err.message.clone();
            if let Some(detail) = err.detail.as_deref()
                && !detail.trim().is_empty()
            {
                msg = format!("{msg} ({detail})");
            }
            msg
        });
    let active_plan = collect_active_plan(&snap.direct_timeline)
        .filter(|plan| dismissed_plan_key != Some(plan.plan_key.as_str()));

    if actionable_error_text.is_none() && active_plan.is_none() {
        return None;
    }

    Some(DirectComposerTopMemo {
        actionable_error_text,
        active_plan,
        tile_color: status.bot.avatar.tile_color,
        content_max_w: content_max_w_length(&snap.appearance),
        locale: snap.locale,
        theme,
    })
}

#[derive(Clone, PartialEq)]
struct DirectActivityPillMemo {
    bot_id: BotId,
    avatar: BotAvatar,
    expression: BotExpressionState,
    activity: TurnToolActivitySummary,
    is_working_indicator: bool,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

fn direct_activity_pill_memo(
    snap: &BotSpaceSnapshot,
    bot_id: &BotId,
    theme: SpaceTheme,
) -> Option<DirectActivityPillMemo> {
    let status = snap.statuses.iter().find(|s| s.bot.id == *bot_id)?;
    let active_session_id = snap.active_session_id_for(bot_id);
    let locale = snap.locale;
    let is_working = snap.is_direct_session_generating(bot_id, active_session_id.as_ref(), status);
    let (_, has_active_streaming) = collect_direct_chat_entries(&snap.direct_timeline);
    let has_pending_approval = status.needs_you.iter().any(|entry| {
        entry.approval_request_id.is_some()
            && active_session_id
                .as_ref()
                .is_none_or(|sid| &entry.session_id == sid)
    });
    let topic_active_workers: Vec<BotWorkerSummary> = status
        .active_workers
        .iter()
        .filter(|worker| worker_belongs_to_direct_topic(worker, active_session_id.as_ref()))
        .cloned()
        .collect();
    let activity =
        collect_turn_tool_activities(&snap.direct_timeline, &topic_active_workers, locale);
    let show_activity_bar = !activity.items.is_empty()
        || activity.running_count > 0
        || (is_working && !has_active_streaming && !has_pending_approval);
    if !show_activity_bar {
        return None;
    }

    Some(DirectActivityPillMemo {
        bot_id: status.bot.id.clone(),
        avatar: status.bot.avatar.clone(),
        expression: status.expression,
        activity,
        is_working_indicator: is_working && !has_active_streaming,
        content_max_w: content_max_w_length(&snap.appearance),
        locale,
        theme,
    })
}

#[derive(Clone, PartialEq)]
struct DirectRuntimeChipMemo {
    summary: BotRuntimeSummary,
    icon: Option<BotBrandIcon>,
    status_badge: Option<(&'static str, Hsla, Hsla)>,
}

fn direct_runtime_chip_memo(
    snap: &BotSpaceSnapshot,
    bot_id: &BotId,
    theme: SpaceTheme,
) -> DirectRuntimeChipMemo {
    let bot_default = snap
        .statuses
        .iter()
        .find(|s| s.bot.id == *bot_id)
        .and_then(|s| s.bot.default_runtime.as_ref());
    let effective = resolve_effective_selection(
        snap.runtime_catalog.as_ref(),
        snap.active_bot_runtime.as_ref().or(bot_default),
    );
    let summary = summarize_runtime(
        snap.runtime_catalog.as_ref(),
        effective.as_ref(),
        snap.locale,
    );
    let icon = resolve_runtime_summary_icon(
        &summary,
        &snap.runtime_agent_icons,
        &snap.runtime_model_icons,
    )
    .cloned();
    let status_badge = runtime_status_badge(
        snap.active_bot_runtime_state.as_ref(),
        snap.locale,
        theme,
        theme.fg_secondary,
        theme.surface_subtle,
    );
    DirectRuntimeChipMemo {
        summary,
        icon,
        status_badge,
    }
}

#[derive(Clone, PartialEq)]
struct RoomStreamMemo {
    messages: Vec<BotRoomMessage>,
    optimistic_messages: Vec<OptimisticUserMessage>,
    streaming: Vec<BotRoomStreamingReply>,
    bot_visuals_by_id: HashMap<BotId, BotVisualRef>,
    known_entities: Vec<KnownInlineEntity>,
    bot_visuals: Vec<BotTokenVisual>,
    unreachable_members: Vec<QualifiedBotRef>,
    show_typing: bool,
    empty_room_title: Option<String>,
    appearance: BotSpaceAppearance,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
}

fn room_stream_memo(
    snap: &BotSpaceSnapshot,
    room_id: &str,
    pending: &PendingOutgoingState,
    theme: SpaceTheme,
) -> Option<RoomStreamMemo> {
    let room = snap.rooms.iter().find(|r| r.id == room_id)?;
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let working_count = room
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .filter(|s| {
            matches!(s.expression, BotExpressionState::Working) || !s.active_workers.is_empty()
        })
        .count();

    let streaming: Vec<BotRoomStreamingReply> = snap
        .room_streaming_replies
        .iter()
        .filter(|r| r.room_id == room.id)
        .cloned()
        .collect();

    let (persisted_user_count, persisted_reply_count, latest_user_routed_empty) =
        room_message_counts(&snap.room_messages);
    let is_sending_room = snap.is_sending_room(&room.id);
    let effective_pending = pending.effective_room(
        persisted_user_count,
        persisted_reply_count,
        latest_user_routed_empty,
        !streaming.is_empty(),
        working_count,
        is_sending_room,
        snap.action_error.as_deref(),
        snap.action_error_revision,
    );

    let show_typing = (working_count > 0 || is_sending_room || effective_pending.awaiting_reply)
        && streaming.is_empty();
    let empty_room_title = (snap.room_messages.is_empty()
        && effective_pending.optimistic_messages.is_empty()
        && streaming.is_empty()
        && !show_typing)
        .then(|| room.title.clone());

    let mut bot_visuals_by_id = HashMap::new();
    for msg in &snap.room_messages {
        if let Some(bid) = msg.sender_bot_id.as_ref()
            && !bot_visuals_by_id.contains_key(bid)
            && let Some(st) = status_by_id.get(bid)
        {
            bot_visuals_by_id.insert(
                bid.clone(),
                BotVisualRef {
                    name: st.bot.name.clone(),
                    avatar: st.bot.avatar.clone(),
                },
            );
        }
    }
    for reply in &streaming {
        if !bot_visuals_by_id.contains_key(&reply.bot_id)
            && let Some(st) = status_by_id.get(&reply.bot_id)
        {
            bot_visuals_by_id.insert(
                reply.bot_id.clone(),
                BotVisualRef {
                    name: st.bot.name.clone(),
                    avatar: st.bot.avatar.clone(),
                },
            );
        }
    }

    let (known_entities, bot_visuals) = build_referenced_inline_context(
        snap,
        snap.room_messages
            .iter()
            .filter(|msg| msg.sender_kind != BotRoomSenderKind::System)
            .map(|msg| msg.text.as_str())
            .chain(
                effective_pending
                    .optimistic_messages
                    .iter()
                    .map(|msg| msg.text.as_str()),
            )
            .chain(streaming.iter().map(|reply| reply.text.as_str())),
    );

    Some(RoomStreamMemo {
        messages: snap.room_messages.clone(),
        optimistic_messages: effective_pending.optimistic_messages,
        streaming,
        bot_visuals_by_id,
        known_entities,
        bot_visuals,
        unreachable_members: snap
            .room_unreachable_members
            .get(&room.id)
            .cloned()
            .unwrap_or_default(),
        show_typing,
        empty_room_title,
        appearance: snap.appearance.clone(),
        locale: snap.locale,
        theme,
    })
}

#[derive(Clone, PartialEq)]
struct RoomMentionPillMemo {
    name: String,
    avatar: BotAvatar,
    expression: BotExpressionState,
    working: bool,
}

#[derive(Clone, PartialEq)]
struct RoomComposerTopMemo {
    mention_pills: Vec<RoomMentionPillMemo>,
    audience_caption: Option<(String, bool)>,
    content_max_w: Length,
    theme: SpaceTheme,
}

fn room_composer_top_memo(
    snap: &BotSpaceSnapshot,
    room_id: &str,
    draft: &str,
    theme: SpaceTheme,
) -> Option<RoomComposerTopMemo> {
    let room = snap.rooms.iter().find(|r| r.id == room_id)?;
    let locale = snap.locale;
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let mut mention_pills = Vec::with_capacity(room.member_bot_ids.len());
    let mut room_members = Vec::with_capacity(room.member_bot_ids.len());
    for mid in &room.member_bot_ids {
        if let Some(st) = status_by_id.get(mid) {
            mention_pills.push(RoomMentionPillMemo {
                name: st.bot.name.clone(),
                avatar: st.bot.avatar.clone(),
                expression: st.expression,
                working: matches!(st.expression, BotExpressionState::Working)
                    || !st.active_workers.is_empty(),
            });
            room_members.push(BotRoomMember {
                bot_id: st.bot.id.clone(),
                slug: st.bot.slug.clone(),
                name: st.bot.name.clone(),
            });
        }
    }

    let audience = preview_room_draft_audience(room, &room_members, draft);
    let bot_names_csv = |ids: &[BotId]| -> String {
        let names: Vec<String> = ids
            .iter()
            .filter_map(|id| status_by_id.get(id).map(|st| format!("@{}", st.bot.name)))
            .collect();
        if names.len() <= 3 {
            names.join(", ")
        } else {
            format!("{}, +{}", names[..2].join(", "), names.len() - 2)
        }
    };
    let audience_caption: Option<(String, bool)> = match audience {
        BotRoomDraftAudience::AllMembers {
            bot_ids,
            explicit_everyone,
        } => {
            let count = bot_ids.len();
            let label = if !explicit_everyone && room.reply_mode == BotRoomReplyMode::All {
                format!(
                    "{} ({})",
                    locale.tr(
                        "Replying: All members · quiet enabled",
                        "将回复：全员 · 自动静默",
                        "將回覆：全員 · 自動靜默",
                    ),
                    count
                )
            } else {
                format!(
                    "{} ({})",
                    locale.tr("Replying: All members", "将回复：全员", "將回覆：全員"),
                    count
                )
            };
            Some((label, false))
        }
        BotRoomDraftAudience::Mentioned { bot_ids } | BotRoomDraftAudience::Others { bot_ids } => {
            let names = bot_names_csv(&bot_ids);
            if names.is_empty() {
                None
            } else {
                Some((
                    format!(
                        "{}{}",
                        locale.tr("Replying: ", "将回复：", "將回覆："),
                        names
                    ),
                    false,
                ))
            }
        }
        BotRoomDraftAudience::DefaultTarget { bot_id, .. } => status_by_id.get(&bot_id).map(|st| {
            (
                format!(
                    "{}@{}",
                    locale.tr("Replying: ", "将回复：", "將回覆："),
                    st.bot.name
                ),
                false,
            )
        }),
        BotRoomDraftAudience::SilentMentionsOnly => Some((
            locale
                .tr(
                    "Mentions only · @mention a Bot to wake",
                    "仅 @提及模式 · @成员 才会唤醒回复",
                    "僅 @提及模式 · @成員 才會喚醒回覆",
                )
                .to_string(),
            true,
        )),
        BotRoomDraftAudience::None => None,
    };

    Some(RoomComposerTopMemo {
        mention_pills,
        audience_caption,
        content_max_w: content_max_w_length(&snap.appearance),
        theme,
    })
}

/// Renders the Direct Bot IM conversation stage with a persistent `scroll()`
/// container and composer `input()` that stay mounted across snapshot updates.
#[allow(clippy::too_many_arguments)]
pub fn render_direct_chat_stage(
    bot_id: BotId,
    snapshot: Signal<BotSpaceSnapshot>,
    theme_memo: Memo<SpaceTheme>,
    bridge: Arc<BotSpaceBridge>,
    composer_text: Signal<String>,
    reply_quote: Signal<Option<(String, String)>>,
    bubble_context_menu: Signal<Option<BubbleContextMenuState>>,
    quick_menu_open: Signal<bool>,
    runtime_menu_open: Signal<bool>,
    history_menu_open: Signal<bool>,
    renaming_topic: Signal<bool>,
    runtime_picker: BotRuntimePickerSignals,
    inspector_open: Signal<bool>,
    inspector_tab: Signal<usize>,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let scroll_ref = element_ref();
    let auto_scroll = bind_chat_autoscroll(scroll_ref);
    let pending_outgoing = signal(PendingOutgoingState::default());
    let hovered_msg_key = signal(Option::<String>::None);
    let bubble_selections = stored(HashMap::<String, String>::new());
    let composer_focused = signal(false);
    let composer_height = signal(72.0f32);
    let composer_geometry = signal(BotComposerGeometry::default());
    let composer_input_laid_out_slim = stored(std::cell::Cell::new(false));
    let composer_slim_line_height = stored(std::cell::Cell::new(Option::<(f32, f32)>::None));
    let composer_composing_text = signal(String::new());
    let elicitation_drafts = signal(HashMap::<String, ElicitationFormDraft>::new());
    let elicitation_errors = signal(HashMap::<String, String>::new());
    let ui_surface_forms = signal(HashMap::<String, UiSurfaceFormState>::new());
    let tool_drawer_open = signal(false);
    let last_user_send_ms = signal(0i64);
    let plan_collapsed_override = signal(Option::<(String, bool)>::None);
    let live_summary_collapsed = signal(HashSet::<String>::new());
    let dismissed_plan_key = signal(Option::<String>::None);
    let expanded_approval_tech = signal(HashSet::<String>::new());
    let reply_quote_item = signal(Option::<(BotId, BotItemId, VibexSessionId)>::None);
    let needs_you_work_expanded = signal(Option::<bool>::None);
    let expanded_needs_you_more = signal(Option::<String>::None);
    let needs_you_tray_height = signal(0.0f32);
    let composer_history = stored(ComposerHistoryState::default());
    let inline_attachments = stored(BotComposerInlineAttachmentState::default());
    let inline_bindings_version = signal(0u64);
    let composer_caret_utf16 = stored(std::cell::Cell::new(0u32));
    let composer_last_selection = stored(std::cell::Cell::new((0u32, 0u32)));
    let composer_overlay_selection = signal((0u32, 0u32));
    let composer_input_scroll_y = signal(0.0f32);
    let composer_input_viewport = signal((0.0f32, 0.0f32));
    let composer_input_ref = element_ref();
    watch_scroll(
        move || composer_input_ref.node(),
        move |ev: &ScrollEvent| {
            let next_y = ev.offset.y.0;
            let next_vp = (ev.size.width.0, ev.size.height.0);
            if (composer_input_scroll_y.get_untracked() - next_y).abs() > 0.25 {
                composer_input_scroll_y.set(next_y);
            }
            let cur_vp = composer_input_viewport.get_untracked();
            if (cur_vp.0 - next_vp.0).abs() > 0.25 || (cur_vp.1 - next_vp.1).abs() > 0.25 {
                composer_input_viewport.set(next_vp);
            }
        },
    );
    let popover_selected_idx = signal(0usize);
    let popover_dismissed_text = signal(Option::<String>::None);
    let renaming_topic_draft = signal(String::new());
    let direct_scope_key_memo = {
        let bot_id = bot_id.clone();
        computed(move || snapshot.with(|snap| snap.direct_scope_key_for(&bot_id)))
    };

    // Clear transient chat state, bubble selections, and overlays whenever the
    // active Bot's selected topic session switches.
    {
        let bot_id = bot_id.clone();
        let bridge = bridge.clone();
        let auto_scroll = auto_scroll.clone();
        let last_active_session_id =
            stored(snapshot.with_untracked(|snap| snap.active_session_id_for(&bot_id)));
        effect(move || {
            let current_session = snapshot.with(|snap| snap.active_session_id_for(&bot_id));
            let changed = last_active_session_id.with(|slot| {
                if *slot != current_session {
                    *slot = current_session.clone();
                    true
                } else {
                    false
                }
            });
            if changed {
                pending_outgoing.set(PendingOutgoingState::default());
                reply_quote.set(None);
                reply_quote_item.set(None);
                expanded_needs_you_more.set(None);
                bubble_context_menu.set(None);
                bubble_selections.with(|map| map.clear());
                bridge.clear_active_bubble_selection();
                history_menu_open.set(false);
                quick_menu_open.set(false);
                runtime_menu_open.set(false);
                last_user_send_ms.set(0);
                renaming_topic.set(false);
                tool_drawer_open.set(false);
                auto_scroll.scroll_to_end_immediate();
            }
        });
    }

    // Auto-close the top-right Topics dropdown whenever the desktop left
    // sidebar becomes docked and visible so no dangling popover stays open.
    effect(move || {
        if snapshot.with(|snap| snap.left_sidebar_visible) && history_menu_open.get_untracked() {
            history_menu_open.set(false);
        }
    });

    // Reconcile optimistic user messages, awaiting-reply indicator, and celebrate
    // newly completed assistant replies with a brief joyful avatar hop.
    {
        let bot_id = bot_id.clone();
        let bridge = bridge.clone();
        let reply_tracker = Rc::new(RefCell::new((
            Option::<VibexSessionId>::None,
            false,
            0usize,
            false,
        )));
        effect(move || {
            let snap = snapshot.get();
            let Some(status) = snap.statuses.iter().find(|s| s.bot.id == bot_id) else {
                return;
            };
            let (_, has_active_streaming) = collect_direct_chat_entries(&snap.direct_timeline);
            let (persisted_user_count, persisted_reply_count) =
                direct_timeline_counts(&snap.direct_timeline);
            let active_session_id = snap.active_session_id_for(&bot_id);
            let backend_busy =
                snap.is_direct_session_generating(&bot_id, active_session_id.as_ref(), status);
            let changed = pending_outgoing.with_untracked(|cur| {
                let mut probe = cur.clone();
                probe
                    .reconcile_direct(
                        persisted_user_count,
                        persisted_reply_count,
                        has_active_streaming,
                        backend_busy,
                        snap.action_error.as_deref(),
                        snap.action_error_revision,
                    )
                    .changed
            });
            if changed {
                let mut rejected_messages = Vec::new();
                pending_outgoing.update(|state| {
                    rejected_messages = state
                        .reconcile_direct(
                            persisted_user_count,
                            persisted_reply_count,
                            has_active_streaming,
                            backend_busy,
                            snap.action_error.as_deref(),
                            snap.action_error_revision,
                        )
                        .rejected_messages;
                });
                if !rejected_messages.is_empty() {
                    let scope_key = snap.direct_scope_key_for(&bot_id);
                    restore_rejected_bot_messages_to_composer(
                        &scope_key,
                        rejected_messages,
                        snap.staged_attachments_for(&scope_key).is_empty(),
                        composer_text,
                        inline_attachments,
                        composer_caret_utf16,
                        composer_input_ref,
                        &bridge,
                    );
                }
            }

            let awaiting_now = pending_outgoing.with_untracked(|s| s.awaiting_reply);
            let busy_now = backend_busy || has_active_streaming || awaiting_now;
            let mut tracker = reply_tracker.borrow_mut();
            let same_session = tracker.0 == active_session_id;
            let (initialized, prev_replies, was_busy) = (tracker.1, tracker.2, tracker.3);
            if same_session
                && initialized
                && was_busy
                && !busy_now
                && persisted_reply_count > prev_replies
            {
                avatar_clock.trigger_happy();
            }
            *tracker = (active_session_id, true, persisted_reply_count, busy_now);
        });
    }

    let stop_direct_bot: Rc<dyn Fn()> = {
        let bot_id = bot_id.clone();
        let bridge = bridge.clone();
        Rc::new(move || {
            pending_outgoing.update(|state| {
                state.awaiting_reply = false;
            });
            let session_id = snapshot.with_untracked(|snap| snap.active_session_id_for(&bot_id));
            bridge.send(BotSpaceCommand::StopDirectBot {
                bot_id: bot_id.clone(),
                session_id,
            });
        })
    };

    let execute_direct_slash: Rc<dyn Fn(BotSlashCommandKind)> = {
        let bot_id = bot_id.clone();
        let bridge = bridge.clone();
        let stop_fn = stop_direct_bot.clone();
        Rc::new(move |kind: BotSlashCommandKind| {
            popover_dismissed_text.set(None);
            popover_selected_idx.set(0);
            match kind {
                BotSlashCommandKind::Btw => {
                    composer_text.set("/btw ".to_string());
                }
                BotSlashCommandKind::NewChat => {
                    inline_attachments.with(BotComposerInlineAttachmentState::clear);
                    composer_caret_utf16.with(|c| c.set(0));
                    composer_text.set(String::new());
                    bridge.send(BotSpaceCommand::CreateDirectTopic {
                        bot_id: bot_id.clone(),
                        title: None,
                    });
                }
                BotSlashCommandKind::Reset => {
                    inline_attachments.with(BotComposerInlineAttachmentState::clear);
                    composer_caret_utf16.with(|c| c.set(0));
                    composer_text.set(String::new());
                    let (active_session_id, is_busy, locale) = snapshot.with_untracked(|snap| {
                        let sid = snap.active_session_id_for(&bot_id);
                        let status = snap.statuses.iter().find(|s| s.bot.id == bot_id);
                        let (_, has_streaming) = collect_direct_chat_entries(&snap.direct_timeline);
                        let has_blocking_input =
                            has_direct_blocking_input(&snap.direct_timeline, status, sid.as_ref());
                        let busy = status.is_some_and(|st| {
                            snap.is_direct_session_busy_for_reset(&bot_id, sid.as_ref(), st)
                        }) || has_streaming
                            || has_blocking_input
                            || pending_outgoing.with_untracked(|p| p.awaiting_reply);
                        (sid, busy, snap.locale)
                    });
                    if is_busy {
                        let message = direct_reset_busy_error_message(locale).to_string();
                        pending_outgoing.update(|state| {
                            state.suppress_action_error(message.clone());
                        });
                        bridge.send(BotSpaceCommand::ShowActionError { message });
                    } else if let Some(session_id) = active_session_id {
                        bridge.send(BotSpaceCommand::RequestDirectContextReset {
                            bot_id: bot_id.clone(),
                            session_id,
                        });
                    }
                }
                BotSlashCommandKind::Soul => {
                    inline_attachments.with(BotComposerInlineAttachmentState::clear);
                    composer_caret_utf16.with(|c| c.set(0));
                    composer_text.set(String::new());
                    bridge.send(BotSpaceCommand::OpenSoulDoc(bot_id.clone()));
                }
                BotSlashCommandKind::Memory => {
                    inline_attachments.with(BotComposerInlineAttachmentState::clear);
                    composer_caret_utf16.with(|c| c.set(0));
                    composer_text.set(String::new());
                    bridge.send(BotSpaceCommand::OpenGlobalMemory(bot_id.clone()));
                }
                BotSlashCommandKind::TogglePause => {
                    let is_paused = snapshot.with_untracked(|snap| {
                        snap.statuses
                            .iter()
                            .find(|s| s.bot.id == bot_id)
                            .is_some_and(|s| s.bot.paused)
                    });
                    inline_attachments.with(BotComposerInlineAttachmentState::clear);
                    composer_caret_utf16.with(|c| c.set(0));
                    composer_text.set(String::new());
                    bridge.send(BotSpaceCommand::SetBotPaused {
                        bot_id: bot_id.clone(),
                        paused: !is_paused,
                    });
                }
                BotSlashCommandKind::Stop => {
                    inline_attachments.with(BotComposerInlineAttachmentState::clear);
                    composer_caret_utf16.with(|c| c.set(0));
                    composer_text.set(String::new());
                    stop_fn();
                }
            }
        })
    };

    type DirectSendFn = Rc<dyn Fn(&str, bool)>;
    let dispatch_direct_send: DirectSendFn = {
        let bot_id = bot_id.clone();
        let bridge = bridge.clone();
        let auto_scroll = auto_scroll.clone();
        let exec_slash = execute_direct_slash.clone();
        Rc::new(move |raw_text: &str, use_quote: bool| {
            let raw_trimmed = raw_text.trim();
            let (scope_key, active_session_id, staged_attachments, active_topic_archived) =
                snapshot.with_untracked(|snap| {
                    let sk = snap.direct_scope_key_for(&bot_id);
                    let sid = snap.active_session_id_for(&bot_id);
                    let atts = snap.staged_attachments_for(&sk).to_vec();
                    let archived = sid.as_ref().is_some_and(|active_sid| {
                        snap.topics_for_bot(&bot_id)
                            .iter()
                            .find(|t| &t.session_id == active_sid)
                            .is_some_and(|t| t.archived_at_ms.is_some())
                    });
                    (sk, sid, atts, archived)
                });
            if raw_trimmed.is_empty() && staged_attachments.is_empty() {
                return;
            }
            if staged_attachments.is_empty() {
                if raw_trimmed.eq_ignore_ascii_case("/reset") {
                    if !active_topic_archived {
                        exec_slash(BotSlashCommandKind::Reset);
                    }
                    return;
                }
                match raw_trimmed {
                    "/new" => {
                        exec_slash(BotSlashCommandKind::NewChat);
                        return;
                    }
                    "/soul" => {
                        exec_slash(BotSlashCommandKind::Soul);
                        return;
                    }
                    "/memory" => {
                        exec_slash(BotSlashCommandKind::Memory);
                        return;
                    }
                    "/pause" | "/resume" => {
                        exec_slash(BotSlashCommandKind::TogglePause);
                        return;
                    }
                    "/stop" => {
                        exec_slash(BotSlashCommandKind::Stop);
                        return;
                    }
                    _ => {}
                }
            }
            if active_topic_archived {
                return;
            }
            let (clean_text, mut attachments) = inline_attachments
                .with(|state| state.resolve_submission(raw_text, &staged_attachments));
            let trimmed = clean_text.trim();
            if trimmed.is_empty() && attachments.is_empty() {
                return;
            }
            let active_quote = if use_quote && (!trimmed.is_empty() || !attachments.is_empty()) {
                reply_quote.get_untracked()
            } else {
                None
            };
            let active_quote_item = if active_quote.is_some() {
                reply_quote_item.get_untracked()
            } else {
                None
            };
            let is_btw = is_btw_command(trimmed) && active_quote.is_none();
            let full_text =
                compose_with_quote_and_attachments(&clean_text, active_quote, &mut attachments);
            let (
                persisted_user_count,
                persisted_reply_count,
                desired_runtime,
                action_error,
                action_error_revision,
                is_generating,
            ) = snapshot.with_untracked(|snap| {
                let (u, r) = direct_timeline_counts(&snap.direct_timeline);
                let status = snap.statuses.iter().find(|s| s.bot.id == bot_id);
                let bot_default = status.and_then(|s| s.bot.default_runtime.as_ref());
                let rt = resolve_effective_selection(
                    snap.runtime_catalog.as_ref(),
                    snap.active_bot_runtime.as_ref().or(bot_default),
                );
                let (_, has_streaming) = collect_direct_chat_entries(&snap.direct_timeline);
                let busy = status.is_some_and(|st| {
                    snap.is_direct_session_generating(&bot_id, active_session_id.as_ref(), st)
                }) || has_streaming
                    || pending_outgoing.with_untracked(|p| p.awaiting_reply);
                (
                    u,
                    r,
                    rt,
                    snap.action_error.clone(),
                    snap.action_error_revision,
                    busy,
                )
            });

            if !trimmed.is_empty() {
                composer_history.with(|h| h.record(trimmed));
            }
            composer_caret_utf16.with(|c| c.set(0));
            composer_text.set(String::new());
            reply_quote.set(None);
            reply_quote_item.set(None);
            quick_menu_open.set(false);
            runtime_menu_open.set(false);
            popover_dismissed_text.set(None);
            popover_selected_idx.set(0);

            if let Some((q_bot_id, q_item_id, _)) = active_quote_item
                && q_bot_id == bot_id
                && !is_btw
            {
                bridge.send(BotSpaceCommand::UpdateItemStatus {
                    bot_id: q_bot_id,
                    item_id: q_item_id,
                    status: BotItemStatus::Working,
                });
            }

            if is_generating && !is_btw {
                bridge.send(BotSpaceCommand::EnqueueComposerMessage {
                    scope_key,
                    text: full_text,
                    attachments,
                });
                return;
            }

            if (!full_text.trim().is_empty() || !attachments.is_empty()) && !is_btw {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(1);
                last_user_send_ms.set(now_ms);
                pending_outgoing.update(|state| {
                    state.record_send(
                        full_text.clone(),
                        attachments.clone(),
                        persisted_user_count,
                        persisted_reply_count,
                        action_error.as_deref(),
                        action_error_revision,
                    );
                });
            }
            auto_scroll.scroll_to_end_on_send();
            bridge.send(BotSpaceCommand::SendDirectMessage {
                bot_id: bot_id.clone(),
                session_id: active_session_id,
                text: full_text,
                attachments,
                desired_runtime,
            });
        })
    };

    // 1. Floating standalone Bot avatar above a compact name capsule pill.
    //    The outer animated wrapper stays permanently mounted so opening or
    //    closing the right inspector animates smoothly even during streaming.
    let header_memo = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            let user_is_typing = composer_text.with(|t| !t.trim().is_empty());
            let awaiting_reply = pending_outgoing.with(|p| p.awaiting_reply);
            snapshot.with(|snap| {
                let status = snap.statuses.iter().find(|s| s.bot.id == bot_id)?;
                let active_session_id = snap.active_session_id_for(&bot_id);
                let topics = snap.topics_for_bot(&bot_id);
                let active_topic = active_session_id
                    .as_ref()
                    .and_then(|sid| topics.iter().find(|t| &t.session_id == sid));
                let active_topic_is_home = active_topic.map(|t| t.is_home).unwrap_or_else(|| {
                    active_session_id.is_none() || active_session_id == status.bot.home_session_id
                });
                let active_topic_is_archived =
                    active_topic.is_some_and(|t| t.archived_at_ms.is_some());
                let active_topic_title = active_topic
                    .map(|t| direct_topic_display_title(t, &status.bot.name, snap.locale))
                    .unwrap_or_else(|| {
                        if active_topic_is_home {
                            snap.locale.tr("Main", "主话题", "主話題").to_string()
                        } else {
                            snap.locale.tr("New Topic", "新话题", "新話題").to_string()
                        }
                    });
                let active_topic_raw_title = active_topic
                    .map(|t| t.title.trim())
                    .filter(|t| !is_default_bot_home_title(t, &status.bot.name))
                    .unwrap_or("")
                    .to_string();
                let is_sending_active = active_session_id
                    .as_ref()
                    .is_some_and(|sid| snap.is_sending_session(sid))
                    || (active_session_id.is_none() && snap.is_sending_bot(&bot_id));
                let has_soul_drift = snap
                    .direct_memory
                    .as_ref()
                    .is_some_and(|m| m.soul_drift.is_some());
                let (_, has_active_streaming) = collect_direct_chat_entries(&snap.direct_timeline);
                let (motion_state, base_mood, gaze) =
                    derive_direct_avatar_behavior_with_session_state(
                        status,
                        &snap.direct_timeline,
                        has_active_streaming,
                        is_sending_active,
                        awaiting_reply,
                        has_soul_drift,
                        snap.action_error.is_some(),
                        user_is_typing,
                        active_session_id.as_ref(),
                        snap.direct_session_running,
                        &snap.suppressed_permission_request_ids,
                    );
                let has_topic_active_workers = status.active_workers.iter().any(|worker| {
                    worker_belongs_to_direct_topic(worker, active_session_id.as_ref())
                });
                let is_busy = matches!(
                    motion_state,
                    AvatarMotionState::Working | AvatarMotionState::Thinking
                );
                let managed_controlled_count = status
                    .managed_sessions
                    .iter()
                    .filter(|m| m.custody_state == BotManagedSessionState::Controlled)
                    .count();
                let managed_count = status
                    .managed_sessions
                    .iter()
                    .filter(|m| {
                        matches!(
                            m.custody_state,
                            BotManagedSessionState::Controlled
                                | BotManagedSessionState::PausedByHuman
                        )
                    })
                    .count();
                let home_session_count =
                    topics.iter().filter(|t| t.archived_at_ms.is_none()).count();
                let live_active_here = snap
                    .active_live_copilot
                    .as_ref()
                    .is_some_and(|live| live.bot_id == status.bot.id);
                let live_active_other_bot = snap
                    .active_live_copilot
                    .as_ref()
                    .and_then(|live| (live.bot_id != status.bot.id).then(|| live.bot_name.clone()));
                Some(DirectHeaderMemo {
                    bot_id: status.bot.id.clone(),
                    name: status.bot.name.clone(),
                    avatar: status.bot.avatar.clone(),
                    expression: status.expression,
                    motion_state,
                    base_mood,
                    gaze,
                    is_busy,
                    has_active_workers: has_topic_active_workers,
                    has_soul_drift,
                    managed_count,
                    managed_controlled_count,
                    home_session_count,
                    active_session_id,
                    active_topic_title,
                    active_topic_raw_title,
                    active_topic_is_home,
                    active_topic_is_archived,
                    left_sidebar_visible: snap.left_sidebar_visible,
                    live_active_here,
                    live_active_other_bot,
                    locale: snap.locale,
                    theme,
                })
            })
        })
    };

    let is_initial_empty_memo = {
        let bot_id = bot_id.clone();
        computed(move || {
            let pending = pending_outgoing.get();
            snapshot.with(|snap| {
                let Some(status) = snap.statuses.iter().find(|s| s.bot.id == bot_id) else {
                    return false;
                };
                let (visible_entries, has_active_streaming) =
                    collect_direct_chat_entries(&snap.direct_timeline);
                let (persisted_user_count, persisted_reply_count) =
                    direct_timeline_counts(&snap.direct_timeline);
                let active_session_id = snap.active_session_id_for(&bot_id);
                let is_working =
                    snap.is_direct_session_generating(&bot_id, active_session_id.as_ref(), status);
                let effective_pending = pending.effective_direct(
                    persisted_user_count,
                    persisted_reply_count,
                    has_active_streaming,
                    is_working,
                    snap.action_error.as_deref(),
                    snap.action_error_revision,
                );
                let show_typing =
                    (is_working || effective_pending.awaiting_reply) && !has_active_streaming;
                let has_pending_context_reset = snap
                    .pending_context_reset_at_ms_for(&bot_id, active_session_id.as_ref())
                    .is_some();
                visible_entries.is_empty()
                    && effective_pending.optimistic_messages.is_empty()
                    && status.needs_you.is_empty()
                    && !show_typing
                    && !has_pending_context_reset
            })
        })
    };

    let floating_capsule = view()
        .absolute()
        .top(px(8.0))
        .left(px(0.0))
        .right(px(0.0))
        .z_index(2)
        .flex_row()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .opacity(move || {
            if inspector_open.get() || is_initial_empty_memo.get() {
                0.0_f32
            } else {
                1.0_f32
            }
        })
        .scale(move || {
            if inspector_open.get() || is_initial_empty_memo.get() {
                0.88_f32
            } else {
                1.0_f32
            }
        })
        .translate_y(move || {
            if inspector_open.get() || is_initial_empty_memo.get() {
                px(-10.0)
            } else {
                px(0.0)
            }
        })
        .transition_all()
        .duration(180.0)
        .ease_out()
        .child(dynamic(move || {
            if is_initial_empty_memo.get() {
                return view().into_element();
            }
            let Some(hdr) = header_memo.get() else {
                return view().into_element();
            };
            let theme = hdr.theme;
            let pal = bot_palette(hdr.avatar.tile_color, theme.dark);
            let is_busy = hdr.is_busy;
            let has_active_workers = hdr.has_active_workers;
            let has_soul_drift = hdr.has_soul_drift;
            button()
                .on_press(move || {
                    if !inspector_open.get() && !is_initial_empty_memo.get() {
                        avatar_clock.trigger_happy();
                        inspector_open.set(true);
                    }
                })
                .pointer_events(move || {
                    if inspector_open.get() || is_initial_empty_memo.get() {
                        PointerEvents::None
                    } else {
                        PointerEvents::Auto
                    }
                })
                .flex_col()
                .items_center()
                .cursor_pointer()
                .transition_all()
                .duration(150.0)
                .ease_out()
                .hover(|s| s.scale(1.035))
                .active(|s| s.scale(0.96))
                .child(bot_avatar_live_passive_motion(
                    hdr.bot_id.as_str(),
                    &hdr.avatar,
                    hdr.expression,
                    hdr.motion_state,
                    hdr.base_mood,
                    hdr.gaze,
                    68.0,
                    theme.dark,
                    false,
                    avatar_clock,
                ))
                .child(
                    view()
                        .mt(px(-7.0))
                        .z_index(1)
                        .h(px(26.0))
                        .max_w(px(240.0))
                        .px(px(13.0))
                        .rounded_full()
                        .bg(with_alpha(theme.surface_elevated, 0.96))
                        .shadow_md()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .child(
                            text(hdr.name)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(when(
                            move || is_busy || has_active_workers,
                            move || {
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(pal.accent)
                                    .animate_pulse()
                            },
                        ))
                        .child(when(
                            move || !is_busy && !has_active_workers && has_soul_drift,
                            move || view().size(px(5.5)).rounded_full().bg(theme.warning),
                        )),
                )
                .into_element()
        }));

    let top_left_topic_bar = {
        let bridge_topic = bridge.clone();
        view()
            .absolute()
            .top(px(14.0))
            .left(px(16.0))
            .z_index(4)
            .pointer_events(PointerEvents::None)
            .child(dynamic(move || {
                let Some(hdr) = header_memo.get() else {
                    return view().into_element();
                };
                let theme = hdr.theme;
                let pal = bot_palette(hdr.avatar.tile_color, theme.dark);
                let is_renaming = renaming_topic.get();

                if is_renaming && let Some(active_sid) = hdr.active_session_id.clone() {
                    let b_submit = bridge_topic.clone();
                    let bid_submit = hdr.bot_id.clone();
                    let sid_submit = active_sid.clone();
                    let b_save = bridge_topic.clone();
                    let bid_save = hdr.bot_id.clone();
                    let sid_save = active_sid;
                    return view()
                        .pointer_events(PointerEvents::Auto)
                        .h(px(28.0))
                        .max_w(px(260.0))
                        .px(px(8.0))
                        .rounded_full()
                        .bg(with_alpha(theme.surface_elevated, 0.96))
                        .border_1()
                        .border_color(theme.primary)
                        .shadow_sm()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            input()
                                .flex_1()
                                .min_w(px(110.0))
                                .value(move || renaming_topic_draft.get())
                                .placeholder(hdr.locale.tr("Topic name", "话题名称", "話題名稱"))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.primary)
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| renaming_topic_draft.set(v.to_string()))
                                .on_key_press(move |key: &str| {
                                    if key == "Escape" {
                                        renaming_topic.set(false);
                                    }
                                })
                                .on_submit(move |v: &str| {
                                    let title = v.trim().to_string();
                                    if !title.is_empty() {
                                        b_submit.send(BotSpaceCommand::RenameDirectTopic {
                                            bot_id: bid_submit.clone(),
                                            session_id: sid_submit.clone(),
                                            title,
                                        });
                                    }
                                    renaming_topic.set(false);
                                }),
                        )
                        .child(icon_btn(
                            icons::check(),
                            20.0,
                            11.0,
                            theme.primary,
                            theme.surface_hover,
                            None,
                            move || {
                                let title = renaming_topic_draft.get_untracked().trim().to_string();
                                if !title.is_empty() {
                                    b_save.send(BotSpaceCommand::RenameDirectTopic {
                                        bot_id: bid_save.clone(),
                                        session_id: sid_save.clone(),
                                        title,
                                    });
                                }
                                renaming_topic.set(false);
                            },
                        ))
                        .child(icon_btn(
                            icons::x_mark(),
                            20.0,
                            11.0,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || renaming_topic.set(false),
                        ))
                        .into_element();
                }

                let mut pill = view()
                    .pointer_events(PointerEvents::Auto)
                    .h(px(28.0))
                    .max_w(px(260.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(with_alpha(theme.surface_elevated, 0.94))
                    .border_1()
                    .border_color(theme.border_subtle)
                    .shadow_sm()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(view().flex_shrink_0().size(px(6.0)).rounded_full().bg(
                        if hdr.active_topic_is_archived {
                            theme.warning
                        } else if hdr.active_topic_is_home {
                            theme.primary
                        } else {
                            pal.accent
                        },
                    ))
                    .child(
                        text(hdr.active_topic_title.clone())
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    );

                if hdr.active_topic_is_home {
                    pill = pill.child(badge_pill(
                        hdr.locale.tr("Main", "主话题", "主話題"),
                        theme.surface_subtle,
                        theme.fg_muted,
                    ));
                }

                if hdr.active_topic_is_archived {
                    pill = pill.child(badge_pill(
                        hdr.locale.tr("Archived", "已归档", "已封存"),
                        with_alpha(theme.warning, 0.14),
                        theme.warning,
                    ));
                }

                if hdr.active_session_id.is_some() {
                    let initial_draft = hdr.active_topic_raw_title.clone();
                    pill = pill.child(icon_btn(
                        icons::edit_pencil(),
                        18.0,
                        10.5,
                        theme.fg_muted,
                        theme.surface_hover,
                        None,
                        move || {
                            renaming_topic_draft.set(initial_draft.clone());
                            renaming_topic.set(true);
                        },
                    ));
                }

                pill.into_element()
            }))
    };

    let top_right_controls = {
        let bridge_top_right = bridge.clone();
        let bid_top_right = bot_id.clone();
        view()
            .absolute()
            .top(px(14.0))
            .right(px(16.0))
            .z_index(4)
            .pointer_events(PointerEvents::None)
            .child(dynamic(move || {
                let Some(hdr) = header_memo.get() else {
                    return view().into_element();
                };
                let theme = hdr.theme;
                let pal = bot_palette(hdr.avatar.tile_color, theme.dark);
                let mut row = view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .pointer_events(PointerEvents::None);

                if hdr.managed_count > 0 {
                    let is_active_drawer = inspector_open.get() && inspector_tab.get() == 2;
                    let dot_color = if hdr.managed_controlled_count > 0 {
                        pal.accent
                    } else {
                        theme.warning
                    };
                    let label = if hdr.managed_count == 1 {
                        hdr.locale.tr_fmt(
                            "{count} managed session",
                            "{count} 个托管会话",
                            "{count} 個託管會話",
                            &[("count", hdr.managed_count.to_string())],
                        )
                    } else {
                        hdr.locale.tr_fmt(
                            "{count} managed sessions",
                            "{count} 个托管会话",
                            "{count} 個託管會話",
                            &[("count", hdr.managed_count.to_string())],
                        )
                    };
                    let pill_bg = if is_active_drawer {
                        pal.soft_tint
                    } else {
                        with_alpha(theme.surface_elevated, 0.94)
                    };
                    let pill_border = if is_active_drawer {
                        with_alpha(pal.accent, 0.32)
                    } else {
                        theme.border_subtle
                    };
                    let pill_fg = if is_active_drawer {
                        pal.accent
                    } else {
                        theme.fg_secondary
                    };
                    let mut dot = view().size(px(6.0)).rounded_full().bg(dot_color);
                    if hdr.managed_controlled_count > 0 {
                        dot = dot.animate_pulse();
                    }
                    row = row.child(
                        button()
                            .pointer_events(PointerEvents::Auto)
                            .on_press(move || {
                                history_menu_open.set(false);
                                if inspector_open.get() && inspector_tab.get() == 2 {
                                    inspector_open.set(false);
                                } else {
                                    inspector_tab.set(2);
                                    inspector_open.set(true);
                                }
                            })
                            .h(px(28.0))
                            .px(px(11.0))
                            .rounded_full()
                            .bg(pill_bg)
                            .border_1()
                            .border_color(pill_border)
                            .shadow_sm()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .transition_all()
                            .duration(130.0)
                            .hover(move |s| {
                                s.bg(if is_active_drawer {
                                    pal.soft_tint
                                } else {
                                    theme.surface_hover
                                })
                            })
                            .active(|s| s.scale(0.97))
                            .child(dot)
                            .child(svg(icons::layers()).size(px(12.5)).text_color(pill_fg))
                            .child(
                                text(label)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(pill_fg),
                            ),
                    );
                }

                let bridge_live = bridge_top_right.clone();
                let bid_live = bid_top_right.clone();
                let live_here = hdr.live_active_here;
                let live_other = hdr.live_active_other_bot.is_some();
                let live_pill_bg = if live_here {
                    with_alpha(theme.success, 0.14)
                } else {
                    with_alpha(theme.surface_elevated, 0.94)
                };
                let live_pill_border = if live_here {
                    with_alpha(theme.success, 0.34)
                } else {
                    theme.border_subtle
                };
                let live_pill_fg = if live_here {
                    theme.success
                } else {
                    theme.fg_secondary
                };
                let live_label = if live_here {
                    hdr.locale.tr("Live", "协同中", "協同中")
                } else if live_other {
                    hdr.locale.tr("Switch co-pilot", "切换协同", "切換協同")
                } else {
                    hdr.locale
                        .tr("Start co-pilot", "开启实时协同", "開啟即時協同")
                };
                let mut live_btn = button()
                    .pointer_events(PointerEvents::Auto)
                    .on_press(move || {
                        history_menu_open.set(false);
                        quick_menu_open.set(false);
                        runtime_menu_open.set(false);
                        bridge_live.send(BotSpaceCommand::OpenLiveCoPilot {
                            bot_id: bid_live.clone(),
                        });
                    })
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(live_pill_bg)
                    .border_1()
                    .border_color(live_pill_border)
                    .shadow_sm()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .transition_all()
                    .duration(130.0)
                    .hover(move |s| {
                        s.bg(if live_here {
                            with_alpha(theme.success, 0.20)
                        } else {
                            theme.surface_hover
                        })
                    })
                    .active(|s| s.scale(0.97));
                if live_here {
                    let mut live_dot = view().size(px(6.0)).rounded_full().bg(theme.success);
                    if !crate::effective_reduce_motion() {
                        live_dot = live_dot.animate_pulse();
                    }
                    live_btn = live_btn.child(live_dot);
                }
                row = row.child(
                    live_btn
                        .child(svg(icons::mic()).size(px(12.0)).text_color(live_pill_fg))
                        .child(
                            text(live_label)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(live_pill_fg),
                        ),
                );

                let bridge_new_topic = bridge_top_right.clone();
                let bid_new_topic = bid_top_right.clone();
                row = row.child(
                    button()
                        .pointer_events(PointerEvents::Auto)
                        .on_press(move || {
                            history_menu_open.set(false);
                            quick_menu_open.set(false);
                            runtime_menu_open.set(false);
                            bridge_new_topic.send(BotSpaceCommand::CreateDirectTopic {
                                bot_id: bid_new_topic.clone(),
                                title: None,
                            });
                        })
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded_full()
                        .bg(with_alpha(theme.surface_elevated, 0.94))
                        .border_1()
                        .border_color(theme.border_subtle)
                        .shadow_sm()
                        .flex_row()
                        .items_center()
                        .gap(px(4.5))
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .hover(move |s| s.bg(theme.surface_hover))
                        .active(|s| s.scale(0.97))
                        .child(
                            svg(icons::plus())
                                .size(px(12.0))
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(hdr.locale.tr("New topic", "新话题", "新話題"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        ),
                );

                if !hdr.left_sidebar_visible {
                    let is_history_open = history_menu_open.get();
                    let history_bg = if is_history_open {
                        pal.soft_tint
                    } else {
                        with_alpha(theme.surface_elevated, 0.94)
                    };
                    let history_border = if is_history_open {
                        with_alpha(pal.accent, 0.34)
                    } else {
                        theme.border_subtle
                    };
                    let history_fg = if is_history_open {
                        pal.accent
                    } else {
                        theme.fg_secondary
                    };
                    let bridge_hist = bridge_top_right.clone();
                    let bid_hist = bid_top_right.clone();
                    let mut history_btn = button()
                        .pointer_events(PointerEvents::Auto)
                        .on_press(move || {
                            let next = !history_menu_open.get();
                            if next {
                                quick_menu_open.set(false);
                                runtime_menu_open.set(false);
                                bridge_hist
                                    .send(BotSpaceCommand::RefreshHomeSessions(bid_hist.clone()));
                            }
                            history_menu_open.set(next);
                        })
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded_full()
                        .bg(history_bg)
                        .border_1()
                        .border_color(history_border)
                        .shadow_sm()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .transition_all()
                        .duration(130.0)
                        .hover(move |s| {
                            s.bg(if is_history_open {
                                pal.soft_tint
                            } else {
                                theme.surface_hover
                            })
                        })
                        .active(|s| s.scale(0.97))
                        .child(
                            svg(icons::message_circle())
                                .size(px(12.5))
                                .text_color(history_fg),
                        )
                        .child(
                            text(hdr.locale.tr("Topics", "话题", "話題"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(history_fg),
                        );
                    if hdr.home_session_count > 1 {
                        history_btn = history_btn.child(badge_pill(
                            hdr.home_session_count.to_string(),
                            if is_history_open {
                                with_alpha(pal.accent, 0.18)
                            } else {
                                theme.surface_subtle
                            },
                            history_fg,
                        ));
                    }
                    history_btn = history_btn.child(
                        svg(icons::chevron_down())
                            .size(px(11.0))
                            .text_color(history_fg),
                    );
                    row = row.child(history_btn);
                }

                row.into_element()
            }))
    };

    let history_popover_overlay = {
        let bot_id = bot_id.clone();
        let bridge = bridge.clone();
        dynamic(move || {
            if !history_menu_open.get() || snapshot.with(|snap| snap.left_sidebar_visible) {
                return view().into_element();
            }
            let snap = snapshot.get();
            let theme = SpaceTheme::from_snapshot(&snap);
            let Some(status) = snap.statuses.iter().find(|s| s.bot.id == bot_id) else {
                return view().into_element();
            };
            let locale = snap.locale;
            let bot = &status.bot;
            let pal = bot_palette(bot.avatar.tile_color, theme.dark);
            let now_ms = unix_timestamp_ms();
            let active_session_id = snap.active_session_id_for(&bot.id);
            let home_sessions = snap.topics_for_bot(&bot.id);

            let b_new = bridge.clone();
            let bid_new = bot.id.clone();
            let header = view()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::message_circle())
                                .size(px(13.0))
                                .text_color(pal.accent),
                        )
                        .child(
                            text(locale.tr("Topics", "话题列表", "話題列表"))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(badge_pill(
                            home_sessions
                                .iter()
                                .filter(|t| t.archived_at_ms.is_none())
                                .count()
                                .to_string(),
                            theme.surface_subtle,
                            theme.fg_muted,
                        )),
                )
                .child(pill_button(
                    locale.tr("New topic", "新建话题", "新建話題"),
                    Some(icons::message_plus()),
                    pal.soft_tint,
                    theme.surface_hover,
                    pal.accent,
                    None,
                    move || {
                        history_menu_open.set(false);
                        b_new.send(BotSpaceCommand::CreateDirectTopic {
                            bot_id: bid_new.clone(),
                            title: None,
                        });
                    },
                ));

            let mut list = view().w_full().p(px(6.0)).gap(px(3.0));
            if home_sessions.is_empty() {
                list = list.child(
                    view().w_full().px(px(10.0)).py(px(14.0)).child(
                        text(locale.tr("No topics yet.", "暂无话题。", "暫無話題。"))
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                    ),
                );
            } else {
                for summary in home_sessions {
                    let is_current = active_session_id
                        .as_ref()
                        .is_some_and(|active| active == &summary.session_id);
                    let is_archived = summary.archived_at_ms.is_some();
                    let primary_label = direct_topic_display_title(summary, &bot.name, locale);
                    let (_, secondary_preview) =
                        home_session_display_label(summary, &bot.name, locale);
                    let ts_label = format_session_timestamp(summary.updated_at_ms, now_ms, locale);
                    let msg_label = format_message_count(summary.message_count, locale);
                    let meta_line = format!("{ts_label} · {msg_label}");

                    let mut title_line = view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(primary_label)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .font_weight(if is_current {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_archived {
                                    theme.fg_muted
                                } else {
                                    theme.fg
                                })
                                .truncate(),
                        );
                    if summary.is_home {
                        title_line = title_line.child(badge_pill(
                            locale.tr("Main", "主话题", "主話題"),
                            theme.surface_subtle,
                            theme.fg_muted,
                        ));
                    } else if is_archived {
                        title_line = title_line.child(badge_pill(
                            locale.tr("Archived", "已归档", "已封存"),
                            theme.surface_subtle,
                            theme.fg_muted,
                        ));
                    }
                    if is_current {
                        title_line = title_line.child(badge_pill(
                            locale.tr("Current", "当前", "目前"),
                            with_alpha(pal.accent, 0.16),
                            pal.accent,
                        ));
                    }

                    let mut text_col = view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(title_line);
                    if let Some(preview) = secondary_preview {
                        text_col = text_col.child(
                            text(preview)
                                .w_full()
                                .text_size(px(11.0))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        );
                    }
                    text_col = text_col.child(
                        text(meta_line)
                            .w_full()
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    );

                    let b_switch = bridge.clone();
                    let bid_switch = bot.id.clone();
                    let sid_switch = summary.session_id.clone();
                    let row_bg = if is_current {
                        pal.soft_tint
                    } else {
                        Hsla::transparent_black()
                    };
                    let row_hover = if is_current {
                        pal.soft_tint
                    } else {
                        theme.surface_hover
                    };
                    list = list.child(
                        button()
                            .on_press(move || {
                                history_menu_open.set(false);
                                if !is_current {
                                    b_switch.send(BotSpaceCommand::SelectBotTopic {
                                        bot_id: bid_switch.clone(),
                                        session_id: sid_switch.clone(),
                                    });
                                }
                            })
                            .w_full()
                            .min_w(px(0.0))
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(10.0))
                            .bg(row_bg)
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .cursor_pointer()
                            .transition_all()
                            .duration(120.0)
                            .hover(move |s| s.bg(row_hover))
                            .active(|s| s.scale(0.985))
                            .child(if is_current {
                                svg(icons::check())
                                    .size(px(12.5))
                                    .flex_shrink_0()
                                    .text_color(pal.accent)
                                    .into_element()
                            } else {
                                svg(icons::message_circle())
                                    .size(px(12.0))
                                    .flex_shrink_0()
                                    .text_color(theme.fg_muted)
                                    .into_element()
                            })
                            .child(text_col),
                    );
                }
            }

            let card = view()
                .absolute()
                .top(px(48.0))
                .right(px(16.0))
                .w(px(336.0))
                .max_h(px(420.0))
                .rounded(px(16.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border_subtle)
                .shadow_lg()
                .overflow_hidden()
                .child(header)
                .child(scroll().w_full().max_h(px(360.0)).child(list));

            view()
                .absolute()
                .inset(px(0.0))
                .z_index(12)
                .child(
                    button()
                        .absolute()
                        .inset(px(0.0))
                        .bg(Hsla::transparent_black())
                        .on_press(move || history_menu_open.set(false)),
                )
                .child(card)
                .into_element()
        })
    };

    // 2. Scrollable conversation stream (kept inside a permanently mounted `scroll()`).
    //    Isolated behind fine-grained PartialEq memos so updates to unrelated Bots,
    //    background routines, background workers, sibling topics, or current-turn
    //    tool calls never rebuild the active conversation DOM.
    let direct_stream_memo_sig = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            let pending = pending_outgoing.get();
            snapshot.with(|snap| direct_stream_memo(snap, &bot_id, &pending, theme))
        })
    };

    // 2a. Top clearance & optional banners (Fresh-chat Undo / Paused / SOUL drift /
    //     Active workers) isolated above `stream_view` so worker start/rename/finish
    //     updates never unmount historical message bubbles or clear text selection.
    let direct_banners_memo_sig = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            let is_initial_empty = direct_stream_memo_sig
                .with(|memo| memo.as_ref().is_some_and(|m| m.empty_hero.is_some()));
            snapshot.with(|snap| direct_banners_memo(snap, &bot_id, is_initial_empty, theme))
        })
    };
    let direct_banners_view = {
        let bridge = bridge.clone();
        dynamic(move || {
            let Some(memo) = direct_banners_memo_sig.get() else {
                return view().into_element();
            };

            let theme = memo.theme;
            let locale = memo.locale;
            let pal = bot_palette(memo.tile_color, theme.dark);

            let mut banners = view().w_full().min_w(px(0.0)).gap(px(6.0));
            let mut has_banners = false;

            if let Some((prev_sid, prev_msg_count)) = memo.fresh_chat_undo.as_ref() {
                has_banners = true;
                let prev_msg_count = *prev_msg_count;
                let banner_copy = if prev_msg_count > 0 {
                    locale.tr_fmt(
                        "Started a fresh chat · Previous chat ({count} messages) is still saved.",
                        "已开启新会话 · 上一个会话（{count} 条消息）仍已保留。",
                        "已開啟新會話 · 上一個會話（{count} 則訊息）仍已保留。",
                        &[("count", prev_msg_count.to_string())],
                    )
                } else {
                    locale
                        .tr(
                            "Started a fresh chat · Your previous chat is still saved.",
                            "已开启新会话 · 上一个会话仍已保留。",
                            "已開啟新會話 · 上一個會話仍已保留。",
                        )
                        .to_string()
                };
                let b_undo = bridge.clone();
                let b_dismiss = bridge.clone();
                let bid_undo = memo.bot_id.clone();
                let bid_dismiss = memo.bot_id.clone();
                let sid_undo = prev_sid.clone();
                banners = banners.child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(px(14.0))
                        .bg(pal.soft_tint)
                        .border_1()
                        .border_color(with_alpha(pal.accent, 0.24))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    svg(icons::undo_ccw())
                                        .size(px(13.5))
                                        .flex_shrink_0()
                                        .text_color(pal.accent),
                                )
                                .child(
                                    text(banner_copy)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(12.0))
                                        .text_color(theme.fg),
                                ),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(pill_button(
                                    locale.tr(
                                        "Undo · Back to previous",
                                        "撤销 · 回到原会话",
                                        "復原 · 回到原會話",
                                    ),
                                    Some(icons::undo_ccw()),
                                    pal.accent,
                                    with_alpha(pal.accent, 0.88),
                                    contrast_fg(pal.accent),
                                    None,
                                    move || {
                                        b_undo.send(BotSpaceCommand::SwitchHomeSession {
                                            bot_id: bid_undo.clone(),
                                            session_id: sid_undo.clone(),
                                        })
                                    },
                                ))
                                .child(icon_btn(
                                    icons::x_mark(),
                                    24.0,
                                    12.0,
                                    theme.fg_muted,
                                    theme.surface_hover,
                                    None,
                                    move || {
                                        b_dismiss.send(BotSpaceCommand::DismissFreshChatUndo(
                                            bid_dismiss.clone(),
                                        ))
                                    },
                                )),
                        ),
                );
            }

            if memo.paused {
                has_banners = true;
                let b_resume = bridge.clone();
                let bid = memo.bot_id.clone();
                banners = banners.child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(px(14.0))
                        .bg(with_alpha(theme.warning, 0.10))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(locale.tr(
                                "This Bot is paused and won't run routines or background tasks.",
                                "此 Bot 已暂停，不会运行例行任务或后台工作。",
                                "此 Bot 已暫停，不會執行例行任務或背景工作。",
                            ))
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .text_color(theme.warning),
                        )
                        .child(view().flex_shrink_0().child(pill_button(
                            locale.tr("Resume", "恢复", "恢復"),
                            Some(icons::play()),
                            pal.soft_tint,
                            theme.surface_hover,
                            pal.accent,
                            None,
                            move || {
                                b_resume.send(BotSpaceCommand::SetBotPaused {
                                    bot_id: bid.clone(),
                                    paused: false,
                                })
                            },
                        ))),
                );
            }

            if memo.has_soul_drift {
                has_banners = true;
                let b_disk = bridge.clone();
                let b_db = bridge.clone();
                let bid1 = memo.bot_id.clone();
                let bid2 = memo.bot_id.clone();
                banners = banners.child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(px(14.0))
                        .bg(theme.surface_subtle)
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            text(locale.tr(
                                "SOUL.md was modified on disk.",
                                "磁盘上的 SOUL.md 已被外部修改。",
                                "磁碟上的 SOUL.md 已被外部修改。",
                            ))
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(pill_button(
                                    locale.tr("Apply disk", "应用磁盘版本", "套用磁碟版本"),
                                    None,
                                    pal.soft_tint,
                                    theme.surface_hover,
                                    pal.accent,
                                    None,
                                    move || {
                                        b_disk.send(BotSpaceCommand::ResolveSoulDrift {
                                            bot_id: bid1.clone(),
                                            resolution: BotSoulDriftResolution::ApplyDiskToDb,
                                        })
                                    },
                                ))
                                .child(pill_button(
                                    locale.tr("Keep saved", "保留已存版本", "保留已存版本"),
                                    None,
                                    theme.surface_card,
                                    theme.surface_hover,
                                    theme.fg_secondary,
                                    Some(theme.border_subtle),
                                    move || {
                                        b_db.send(BotSpaceCommand::ResolveSoulDrift {
                                            bot_id: bid2.clone(),
                                            resolution:
                                                BotSoulDriftResolution::KeepDbAndOverwriteDisk,
                                        })
                                    },
                                )),
                        ),
                );
            }

            if !memo.active_worker_links.is_empty() {
                has_banners = true;
                let mut strip = view()
                    .w_full()
                    .px(px(4.0))
                    .py(px(2.0))
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0));
                for (child_sid, title) in &memo.active_worker_links {
                    let b_w = bridge.clone();
                    let sid = child_sid.clone();
                    strip = strip.child(
                        button()
                            .on_press(move || {
                                b_w.send(BotSpaceCommand::OpenWorkerSession(sid.clone()))
                            })
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded_full()
                            .bg(pal.soft_tint)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.85))
                            .child(
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(pal.accent)
                                    .animate_pulse(),
                            )
                            .child(svg(icons::terminal()).size(px(12.0)).text_color(pal.accent))
                            .child(
                                text(title.clone())
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            ),
                    );
                }
                banners = banners.child(strip);
            }

            let top_pad = if memo.is_initial_empty {
                if has_banners { px(56.0) } else { px(48.0) }
            } else {
                px(108.0)
            };
            let mut wrap = view()
                .w_full()
                .min_w(px(0.0))
                .max_w(memo.content_max_w)
                .px(px(24.0))
                .pt(top_pad);
            if has_banners {
                wrap = wrap.pb(px(10.0)).child(banners);
            }
            wrap.into_element()
        })
    };

    let stream_view = {
        let bridge = bridge.clone();
        let dispatch_starter = dispatch_direct_send.clone();
        dynamic(move || {
            let Some(memo) = direct_stream_memo_sig.get() else {
                return view().into_element();
            };

            let theme = memo.theme;
            let locale = memo.locale;
            let pal = bot_palette(memo.tile_color, theme.dark);
            let active_session_id = &memo.active_session_id;

            let content_max_w = content_max_w_length(&memo.appearance);
            let bot_max_w = bot_bubble_max_w_length(&memo.appearance);
            let user_max_w = user_bubble_max_w_length(&memo.appearance);

            let mut stream = view()
                .w_full()
                .min_w(px(0.0))
                .max_w(content_max_w)
                .px(px(24.0));

            let rendered_count = memo.entries.len();
            let known_entities = &memo.known_entities;
            let bot_visuals = &memo.bot_visuals;
            let mut last_ts: Option<i64> = None;

            for pos in 0..memo.entries.len() {
                let entry = &memo.entries[pos];
                let kind = entry.kind();
                let ts_ms = entry.ts_ms();

                let show_time = match last_ts {
                    None => kind != DirectEntryKind::System,
                    Some(prev) => ts_ms.saturating_sub(prev) > 15 * 60 * 1_000,
                };

                let same_as_prev = !show_time
                    && pos > 0
                    && memo.entries[pos - 1].kind() == kind
                    && !matches!(kind, DirectEntryKind::System | DirectEntryKind::Form);
                let next_has_time_break = pos + 1 < memo.entries.len()
                    && memo.entries[pos + 1].ts_ms().saturating_sub(ts_ms) > 15 * 60 * 1_000;
                let same_as_next = if pos + 1 < memo.entries.len() {
                    !next_has_time_break
                        && memo.entries[pos + 1].kind() == kind
                        && !matches!(kind, DirectEntryKind::System | DirectEntryKind::Form)
                } else {
                    kind == DirectEntryKind::User && !memo.optimistic_messages.is_empty()
                };

                if show_time {
                    stream = stream.child(render_time_divider(ts_ms, theme));
                }
                if kind != DirectEntryKind::System {
                    last_ts = Some(ts_ms);
                }

                let top_gap = if show_time || pos == 0 {
                    px(4.0)
                } else if same_as_prev {
                    px(3.0)
                } else {
                    px(13.0)
                };

                match entry {
                    DirectStreamEntry::UiSurface { surface, .. } => {
                        stream = stream.child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .pt(top_gap)
                                .flex_row()
                                .justify_start()
                                .child(render_bot_ui_surface_card(
                                    surface,
                                    active_session_id.clone(),
                                    memo.bot_id.clone(),
                                    pal,
                                    theme,
                                    &memo.appearance,
                                    locale,
                                    bot_max_w,
                                    bridge.clone(),
                                    ui_surface_forms,
                                    reply_quote,
                                )),
                        );
                    }
                    DirectStreamEntry::StreamingBot {
                        text: live_text, ..
                    } => {
                        let md_view = render_bot_markdown_with_tokens(
                            live_text,
                            true,
                            known_entities,
                            bot_visuals,
                            theme,
                            &memo.appearance,
                            bridge.clone(),
                        );

                        let mut bubble = view()
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .max_w(bot_max_w)
                            .overflow_hidden()
                            .px(px(15.0))
                            .py(px(10.0))
                            .rounded(px(19.0))
                            .bg(theme.bot_bubble_bg)
                            .child(md_view);
                        if same_as_prev {
                            bubble = bubble.rounded_tl(px(7.0));
                        }
                        if same_as_next {
                            bubble = bubble.rounded_bl(px(7.0));
                        } else {
                            bubble = bubble.rounded_bl(px(5.0));
                        }
                        bubble = attach_bubble_context_menu(
                            bubble,
                            format!("direct:stream:{pos}"),
                            memo.bot_name.clone(),
                            String::new(),
                            live_text.clone(),
                            bubble_selections,
                            bubble_context_menu,
                            bridge.clone(),
                        );

                        stream = stream.child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .pt(top_gap)
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(bubble),
                        );
                    }
                    DirectStreamEntry::BotBubble {
                        text: bubble_text, ..
                    } => {
                        let msg_key = format!("direct:bot:{pos}");
                        let copy_txt = bubble_text.clone();
                        let quote_excerpt = make_quote_excerpt(bubble_text);
                        let sender_name = memo.bot_name.clone();
                        let b_copy = bridge.clone();
                        let md_view = render_bot_markdown_with_tokens(
                            bubble_text,
                            false,
                            known_entities,
                            bot_visuals,
                            theme,
                            &memo.appearance,
                            bridge.clone(),
                        );

                        let mut bubble = view()
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .max_w(bot_max_w)
                            .overflow_hidden()
                            .px(px(15.0))
                            .py(px(10.0))
                            .rounded(px(19.0))
                            .bg(theme.bot_bubble_bg)
                            .child(md_view);
                        if same_as_prev {
                            bubble = bubble.rounded_tl(px(7.0));
                        }
                        if same_as_next {
                            bubble = bubble.rounded_bl(px(7.0));
                        } else {
                            bubble = bubble.rounded_bl(px(5.0));
                        }
                        bubble = attach_bubble_context_menu(
                            bubble,
                            msg_key.clone(),
                            sender_name.clone(),
                            quote_excerpt.clone(),
                            copy_txt.clone(),
                            bubble_selections,
                            bubble_context_menu,
                            bridge.clone(),
                        );

                        let key_enter = msg_key.clone();
                        let key_leave = msg_key.clone();
                        let key_op = msg_key.clone();
                        let key_pe = msg_key;
                        let actions = view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .opacity(move || {
                                if hovered_msg_key.with(|k| k.as_deref() == Some(key_op.as_str())) {
                                    0.85_f32
                                } else {
                                    0.0_f32
                                }
                            })
                            .pointer_events(move || {
                                if hovered_msg_key.with(|k| k.as_deref() == Some(key_pe.as_str())) {
                                    PointerEvents::Auto
                                } else {
                                    PointerEvents::None
                                }
                            })
                            .transition_all()
                            .duration(130.0)
                            .hover(|s| s.opacity(1.0))
                            .child(icon_btn(
                                icons::reply(),
                                24.0,
                                12.0,
                                theme.fg_muted,
                                theme.surface_hover,
                                None,
                                move || {
                                    reply_quote
                                        .set(Some((sender_name.clone(), quote_excerpt.clone())))
                                },
                            ))
                            .child(icon_btn(
                                icons::copy(),
                                24.0,
                                12.0,
                                theme.fg_muted,
                                theme.surface_hover,
                                None,
                                move || b_copy.send(BotSpaceCommand::CopyText(copy_txt.clone())),
                            ));

                        stream = stream.child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .pt(top_gap)
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .on_mouse_enter(move |_ev: &MouseEvent| {
                                    hovered_msg_key.set(Some(key_enter.clone()));
                                })
                                .on_mouse_leave(move |_ev: &MouseEvent| {
                                    if hovered_msg_key.with_untracked(|k| {
                                        k.as_deref() == Some(key_leave.as_str())
                                    }) {
                                        hovered_msg_key.set(None);
                                    }
                                })
                                .child(bubble)
                                .child(actions),
                        );
                    }
                    DirectStreamEntry::UserMessage {
                        item_id,
                        text: msg_text,
                        attachments,
                        reaction,
                        ..
                    } => {
                        let msg_key = format!("direct:user:{item_id}");
                        let excerpt = if !msg_text.trim().is_empty() {
                            make_quote_excerpt(msg_text)
                        } else {
                            attachments
                                .first()
                                .map(|a| format!("[{}]", a.label))
                                .unwrap_or_default()
                        };
                        let you_label = locale.tr("You", "你", "你").to_string();
                        let mut bubble = view()
                            .min_w(px(0.0))
                            .max_w(relative(1.0))
                            .overflow_hidden()
                            .px(px(14.0))
                            .py(px(9.5))
                            .rounded(px(19.0))
                            .bg(theme.user_bubble_bg)
                            .gap(px(6.0));
                        if same_as_prev {
                            bubble = bubble.rounded_tr(px(7.0));
                        }
                        if same_as_next {
                            bubble = bubble.rounded_br(px(7.0));
                        } else {
                            bubble = bubble.rounded_br(px(5.0));
                        }

                        if !msg_text.trim().is_empty() || !attachments.is_empty() {
                            bubble = bubble.child(render_user_message_with_tokens_and_attachments(
                                msg_text,
                                attachments,
                                known_entities,
                                bot_visuals,
                                locale,
                                theme,
                                &memo.appearance,
                                bridge.clone(),
                            ));
                        }

                        bubble = attach_bubble_context_menu(
                            bubble,
                            msg_key.clone(),
                            you_label.clone(),
                            excerpt.clone(),
                            msg_text.clone(),
                            bubble_selections,
                            bubble_context_menu,
                            bridge.clone(),
                        );

                        let mut bubble_wrap = view()
                            .relative()
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .max_w(user_max_w)
                            .child(bubble);

                        let has_reaction = reaction.is_some();
                        if let Some(emoji) = reaction.as_ref() {
                            bubble_wrap = bubble_wrap.child(
                                view()
                                    .absolute()
                                    .bottom(px(-10.0))
                                    .right(px(8.0))
                                    .h(px(22.0))
                                    .min_w(px(22.0))
                                    .px(px(6.0))
                                    .rounded_full()
                                    .bg(theme.surface_elevated)
                                    .shadow_2xs()
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .child(text(emoji.clone()).text_size(px(12.5))),
                            );
                        }

                        let key_enter = msg_key.clone();
                        let key_leave = msg_key.clone();
                        let mut row = view()
                            .w_full()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .on_mouse_enter(move |_ev: &MouseEvent| {
                                hovered_msg_key.set(Some(key_enter.clone()));
                            })
                            .on_mouse_leave(move |_ev: &MouseEvent| {
                                if hovered_msg_key
                                    .with_untracked(|k| k.as_deref() == Some(key_leave.as_str()))
                                {
                                    hovered_msg_key.set(None);
                                }
                            });

                        if !excerpt.is_empty() {
                            let key_op = msg_key.clone();
                            let key_pe = msg_key;
                            row = row.child(
                                view()
                                    .flex_shrink_0()
                                    .opacity(move || {
                                        if hovered_msg_key
                                            .with(|k| k.as_deref() == Some(key_op.as_str()))
                                        {
                                            0.85_f32
                                        } else {
                                            0.0_f32
                                        }
                                    })
                                    .pointer_events(move || {
                                        if hovered_msg_key
                                            .with(|k| k.as_deref() == Some(key_pe.as_str()))
                                        {
                                            PointerEvents::Auto
                                        } else {
                                            PointerEvents::None
                                        }
                                    })
                                    .transition_all()
                                    .duration(130.0)
                                    .hover(|s| s.opacity(1.0))
                                    .child(icon_btn(
                                        icons::reply(),
                                        24.0,
                                        12.0,
                                        theme.fg_muted,
                                        theme.surface_hover,
                                        None,
                                        move || {
                                            reply_quote
                                                .set(Some((you_label.clone(), excerpt.clone())))
                                        },
                                    )),
                            );
                        }

                        let mut block = view()
                            .w_full()
                            .min_w(px(0.0))
                            .pt(top_gap)
                            .pb(if has_reaction { px(12.0) } else { px(0.0) })
                            .flex_col()
                            .items_end();
                        if let Some(strip) = render_user_message_thumbnail_strip(
                            msg_text,
                            attachments,
                            theme,
                            bridge.clone(),
                        ) {
                            block = block.child(view().max_w(user_max_w).child(strip));
                        }
                        stream = stream.child(block.child(row.child(bubble_wrap)));
                    }
                    DirectStreamEntry::AgentMessage {
                        item_id,
                        text: msg_text,
                        ..
                    } => {
                        let msg_key = format!("direct:agent:{item_id}");
                        let copy_txt = msg_text.clone();
                        let quote_excerpt = make_quote_excerpt(msg_text);
                        let sender_name = memo.bot_name.clone();
                        let b_copy = bridge.clone();
                        let md_view = render_bot_markdown_with_tokens(
                            msg_text,
                            false,
                            known_entities,
                            bot_visuals,
                            theme,
                            &memo.appearance,
                            bridge.clone(),
                        );

                        let mut bubble = view()
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .max_w(bot_max_w)
                            .overflow_hidden()
                            .px(px(15.0))
                            .py(px(10.0))
                            .rounded(px(19.0))
                            .bg(theme.bot_bubble_bg)
                            .child(md_view);
                        if same_as_prev {
                            bubble = bubble.rounded_tl(px(7.0));
                        }
                        if same_as_next {
                            bubble = bubble.rounded_bl(px(7.0));
                        } else {
                            bubble = bubble.rounded_bl(px(5.0));
                        }
                        bubble = attach_bubble_context_menu(
                            bubble,
                            msg_key.clone(),
                            sender_name.clone(),
                            quote_excerpt.clone(),
                            copy_txt.clone(),
                            bubble_selections,
                            bubble_context_menu,
                            bridge.clone(),
                        );

                        let key_enter = msg_key.clone();
                        let key_leave = msg_key.clone();
                        let key_op = msg_key.clone();
                        let key_pe = msg_key;
                        let actions = view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .opacity(move || {
                                if hovered_msg_key.with(|k| k.as_deref() == Some(key_op.as_str())) {
                                    0.85_f32
                                } else {
                                    0.0_f32
                                }
                            })
                            .pointer_events(move || {
                                if hovered_msg_key.with(|k| k.as_deref() == Some(key_pe.as_str())) {
                                    PointerEvents::Auto
                                } else {
                                    PointerEvents::None
                                }
                            })
                            .transition_all()
                            .duration(130.0)
                            .hover(|s| s.opacity(1.0))
                            .child(icon_btn(
                                icons::reply(),
                                24.0,
                                12.0,
                                theme.fg_muted,
                                theme.surface_hover,
                                None,
                                move || {
                                    reply_quote
                                        .set(Some((sender_name.clone(), quote_excerpt.clone())))
                                },
                            ))
                            .child(icon_btn(
                                icons::copy(),
                                24.0,
                                12.0,
                                theme.fg_muted,
                                theme.surface_hover,
                                None,
                                move || b_copy.send(BotSpaceCommand::CopyText(copy_txt.clone())),
                            ));

                        stream = stream.child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .pt(top_gap)
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .on_mouse_enter(move |_ev: &MouseEvent| {
                                    hovered_msg_key.set(Some(key_enter.clone()));
                                })
                                .on_mouse_leave(move |_ev: &MouseEvent| {
                                    if hovered_msg_key.with_untracked(|k| {
                                        k.as_deref() == Some(key_leave.as_str())
                                    }) {
                                        hovered_msg_key.set(None);
                                    }
                                })
                                .child(bubble)
                                .child(actions),
                        );
                    }
                    DirectStreamEntry::AvatarUpdated {
                        item_id,
                        event,
                        target_visual,
                        ..
                    } => {
                        stream = stream.child(view().w_full().pt(px(10.0)).child(
                            render_inline_avatar_updated_card(
                                item_id,
                                event,
                                &memo.bot_id,
                                target_visual.as_ref(),
                                locale,
                                theme,
                                bridge.clone(),
                                inspector_open,
                                inspector_tab,
                                avatar_clock,
                            ),
                        ));
                    }
                    DirectStreamEntry::LiveCoPilotSummary {
                        item_id, summary, ..
                    } => {
                        stream = stream.child(view().w_full().min_w(px(0.0)).pt(px(10.0)).child(
                            render_live_copilot_summary_card(
                                item_id,
                                summary,
                                &memo.bot_id,
                                pal,
                                bot_max_w,
                                locale,
                                theme,
                                bridge.clone(),
                                live_summary_collapsed,
                            ),
                        ));
                    }
                    DirectStreamEntry::BotEvent {
                        event,
                        target_visual,
                        ..
                    } => {
                        if event.kind == BotTimelineEventKind::ContextReset {
                            stream = stream
                                .child(render_context_reset_divider(false, None, locale, theme));
                        } else {
                            stream = stream.child(view().w_full().pt(px(8.0)).child(
                                render_inline_bot_event_pill(
                                    event,
                                    target_visual.as_ref(),
                                    locale,
                                    theme,
                                    bridge.clone(),
                                    inspector_open,
                                    inspector_tab,
                                ),
                            ));
                        }
                    }
                    DirectStreamEntry::Elicitation {
                        request,
                        resolution,
                        ..
                    } => {
                        stream = stream.child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .pt(top_gap)
                                .flex_row()
                                .justify_start()
                                .child(render_bot_elicitation_card(
                                    request,
                                    resolution.as_ref(),
                                    memo.bot_id.clone(),
                                    &memo.bot_name,
                                    pal,
                                    theme,
                                    locale,
                                    bot_max_w,
                                    bridge.clone(),
                                    elicitation_drafts,
                                    elicitation_errors,
                                )),
                        );
                    }
                    DirectStreamEntry::Error { message, .. } => {
                        stream = stream.child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .pt(px(10.0))
                                .flex_row()
                                .justify_center()
                                .child(
                                    view()
                                        .flex_shrink(1.0)
                                        .min_w(px(0.0))
                                        .max_w(relative(1.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .px(px(12.0))
                                        .py(px(6.0))
                                        .rounded(px(14.0))
                                        .bg(with_alpha(theme.danger, 0.10))
                                        .child(
                                            svg(icons::alert_triangle())
                                                .size(px(13.0))
                                                .flex_shrink_0()
                                                .text_color(theme.danger),
                                        )
                                        .child(
                                            text(message.clone())
                                                .flex_shrink(1.0)
                                                .min_w(px(0.0))
                                                .text_size(px(12.0))
                                                .text_color(theme.danger),
                                        ),
                                ),
                        );
                    }
                }
            }

            // Optimistic outgoing user messages rendered immediately on Send until
            // the runtime persists and echoes them into `direct_timeline`.
            let optimistic_len = memo.optimistic_messages.len();
            if memo.show_pending_reset_divider {
                let on_undo = if memo.can_undo_pending_reset {
                    active_session_id.clone().map(|sid| {
                        let b_undo = bridge.clone();
                        let bid_undo = memo.bot_id.clone();
                        Rc::new(move || {
                            b_undo.send(BotSpaceCommand::CancelDirectContextReset {
                                bot_id: bid_undo.clone(),
                                session_id: sid.clone(),
                            });
                        }) as Rc<dyn Fn()>
                    })
                } else {
                    None
                };
                stream = stream.child(render_context_reset_divider(true, on_undo, locale, theme));
            }
            let last_persisted_is_user = !memo.show_pending_reset_divider
                && memo.entries.last().map(DirectStreamEntry::kind) == Some(DirectEntryKind::User);
            for (opt_idx, opt_msg) in memo.optimistic_messages.iter().enumerate() {
                let same_as_prev = if opt_idx == 0 {
                    last_persisted_is_user
                } else {
                    true
                };
                let same_as_next = opt_idx + 1 < optimistic_len;
                let top_gap = if rendered_count == 0 && opt_idx == 0 {
                    px(4.0)
                } else if same_as_prev {
                    px(3.0)
                } else {
                    px(13.0)
                };
                stream = stream.child(render_optimistic_user_row(
                    opt_msg,
                    known_entities,
                    bot_visuals,
                    locale,
                    &memo.appearance,
                    bridge.clone(),
                    top_gap,
                    same_as_prev,
                    same_as_next,
                    user_max_w,
                    theme,
                ));
            }

            // Inline Needs-You cards and Offer cards are rendered outside `stream_view`
            // in `direct_needs_you_view` and `direct_offers_view` (backed by isolated
            // memos) so cross-topic/worker approvals and streaming updates never
            // rebuild historical message bubbles or drop button clicks mid-stream.

            // Ephemeral zero-pollution `/btw` side question response card
            if let Some(btw) = memo.btw.as_ref() {
                let b_close = bridge.clone();
                let bid_close = memo.bot_id.clone();
                let sid_close = Some(btw.session_id.clone());
                let b_fork = bridge.clone();
                let bid_fork = memo.bot_id.clone();
                let sid_fork = btw.session_id.clone();
                let q_fork = btw.question.clone();
                let a_fork = btw.answer.clone();
                stream = stream.child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .pt(px(12.0))
                        .flex_row()
                        .justify_start()
                        .child(
                            view()
                                .flex_shrink(1.0)
                                .w_full()
                                .min_w(px(0.0))
                                .max_w(px(560.0))
                                .p(px(14.0))
                                .rounded(px(16.0))
                                .bg(theme.surface_card)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .gap(px(8.0))
                                .child(
                                    view()
                                        .w_full()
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
                                                .gap(px(6.0))
                                                .child(badge_pill(
                                                    "/btw",
                                                    with_alpha(theme.primary, 0.14),
                                                    theme.primary,
                                                ))
                                                .child(
                                                    text(btw.question.clone())
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.fg)
                                                        .truncate(),
                                                ),
                                        )
                                        .child(icon_btn(
                                            icons::x_mark(),
                                            22.0,
                                            12.0,
                                            theme.fg_muted,
                                            theme.surface_hover,
                                            None,
                                            move || {
                                                b_close.send(BotSpaceCommand::ClearBtw {
                                                    bot_id: Some(bid_close.clone()),
                                                    session_id: sid_close.clone(),
                                                })
                                            },
                                        )),
                                )
                                .child(
                                    text(btw.answer.clone())
                                        .text_size(px(12.5))
                                        .text_color(theme.fg_secondary),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            text(locale.tr(
                                                "Side answer (not added to chat history)",
                                                "旁路回答（未写入主会话历史）",
                                                "旁路回答（未寫入主會話歷史）",
                                            ))
                                            .text_size(px(10.5))
                                            .text_color(theme.fg_muted),
                                        )
                                        .child(pill_button(
                                            locale.tr("Fork to thread", "转成新话题", "轉成新話題"),
                                            Some(icons::directions()),
                                            pal.soft_tint,
                                            theme.surface_hover,
                                            pal.accent,
                                            None,
                                            move || {
                                                b_fork.send(BotSpaceCommand::ForkBtwToTopic {
                                                    bot_id: bid_fork.clone(),
                                                    source_session_id: sid_fork.clone(),
                                                    question: q_fork.clone(),
                                                    answer: a_fork.clone(),
                                                });
                                            },
                                        )),
                                ),
                        ),
                );
            }

            // Immediate 3-dot generating indicator (appears immediately on send
            // and stays visible until the first streamed token, a blocking approval/form
            // prompt, or final reply arrives)
            if memo.show_typing {
                stream = stream.child(render_typing_indicator(theme, avatar_clock));
            }

            // Proactive greeting quick-reply chips: right after a newly created Bot
            // sends its opening hello and before the user has typed their first turn,
            // offer lightweight one-tap replies directly under the greeting bubble.
            if memo.show_proactive_greeting_chips {
                let quick_replies = [
                    (
                        icons::laptop(),
                        locale.tr(
                            "Check my workspaces & active tasks",
                            "看看我当前的工作区和项目",
                            "看看我目前的工作區和專案",
                        ),
                    ),
                    (
                        icons::clock(),
                        locale.tr(
                            "Set up a daily morning briefing",
                            "帮我建一个每天早上的简报任务",
                            "幫我建一個每天早上的簡報任務",
                        ),
                    ),
                    (
                        icons::sparkles(),
                        locale.tr(
                            "Remember my working preferences",
                            "先记一下我的工作偏好",
                            "先記一下我的工作偏好",
                        ),
                    ),
                    (
                        icons::users(),
                        locale.tr(
                            "What can you delegate for me?",
                            "聊聊你能帮我分担哪些事",
                            "聊聊你能幫我分擔哪些事",
                        ),
                    ),
                ];

                let mut chips_row = view()
                    .w_full()
                    .max_w(bot_max_w)
                    .pt(px(10.0))
                    .flex_row()
                    .flex_wrap()
                    .gap(px(7.0));
                for (ic, prompt_str) in quick_replies {
                    let dispatch = dispatch_starter.clone();
                    let txt = prompt_str.to_string();
                    chips_row = chips_row.child(
                        button()
                            .on_press(move || dispatch(&txt, false))
                            .px(px(11.5))
                            .py(px(6.5))
                            .rounded_full()
                            .bg(theme.surface_subtle)
                            .border(px(1.0))
                            .border_color(theme.border_subtle)
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .transition_all()
                            .duration(130.0)
                            .ease_out()
                            .hover(move |s| {
                                s.bg(pal.soft_tint)
                                    .border_color(with_alpha(pal.accent, 0.35))
                            })
                            .active(|s| s.scale(0.97))
                            .child(svg(ic).size(px(12.0)).text_color(pal.accent))
                            .child(
                                text(prompt_str)
                                    .text_size(px(12.0))
                                    .text_color(theme.fg_secondary),
                            ),
                    );
                }
                stream = stream.child(chips_row);
            }

            // Empty state hero with live pettable floating character + conversational starters
            if let Some(hero) = memo.empty_hero.as_ref() {
                let starters = [
                    (
                        icons::clock(),
                        locale.tr(
                            "Set up a daily morning briefing routine for me",
                            "帮我创建一个每天早上的例行简报任务",
                            "幫我建立一個每天早上的例行簡報任務",
                        ),
                    ),
                    (
                        icons::sparkles(),
                        locale.tr(
                            "Create a specialist research Bot to collaborate with you",
                            "帮我创建一个专门做调研的协作 Bot",
                            "幫我建立一個專門做調研的協作 Bot",
                        ),
                    ),
                    (
                        icons::book_open(),
                        locale.tr(
                            "Review your current memory and suggest what we should remember",
                            "梳理一下你目前的长期记忆，看看有哪些值得沉淀",
                            "梳理一下你目前的長期記憶，看看有哪些值得沉澱",
                        ),
                    ),
                    (
                        icons::laptop(),
                        locale.tr(
                            "What projects and workspace files can you access right now?",
                            "你目前可以访问哪些项目和工作区文件？",
                            "你目前可以存取哪些專案和工作區檔案？",
                        ),
                    ),
                ];

                let mut starter_col = view().w_full().max_w(px(472.0)).gap(px(7.0));
                for (ic, prompt_str) in starters {
                    let dispatch = dispatch_starter.clone();
                    let txt = prompt_str.to_string();
                    starter_col = starter_col.child(
                        button()
                            .on_press(move || dispatch(&txt, false))
                            .w_full()
                            .px(px(13.0))
                            .py(px(10.0))
                            .rounded(px(14.0))
                            .bg(theme.surface_subtle)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .cursor_pointer()
                            .transition_all()
                            .duration(140.0)
                            .ease_out()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .active(|s| s.scale(0.985))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(9.0))
                                    .child(svg(ic).size(px(14.0)).text_color(pal.accent))
                                    .child(
                                        text(prompt_str)
                                            .text_size(px(12.5))
                                            .text_color(theme.fg_secondary)
                                            .truncate(),
                                    ),
                            )
                            .child(
                                svg(icons::chevron_right())
                                    .size(px(13.0))
                                    .text_color(theme.fg_muted),
                            ),
                    );
                }

                stream = stream.child(
                    view()
                        .w_full()
                        .pt(px(44.0))
                        .pb(px(14.0))
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            button()
                                .on_press(move || {
                                    let next = !inspector_open.get();
                                    if next {
                                        avatar_clock.trigger_happy();
                                    }
                                    inspector_open.set(next);
                                })
                                .p(px(4.0))
                                .rounded_full()
                                .cursor_pointer()
                                .transition_all()
                                .duration(150.0)
                                .ease_out()
                                .hover(|s| s.scale(1.06))
                                .active(|s| s.scale(0.96))
                                .child(bot_avatar_live_passive(
                                    memo.bot_id.as_str(),
                                    &hero.avatar,
                                    hero.expression,
                                    96.0,
                                    theme.dark,
                                    false,
                                    avatar_clock,
                                )),
                        )
                        .child(
                            text(memo.bot_name.clone())
                                .text_size(px(20.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(
                                if hero.description.trim().is_empty() {
                                    locale.tr(
                                        "Say hi, delegate a task, or ask me to create routines and fellow Bots.",
                                        "打个招呼、交办任务，或让我为你创建例行任务与协作 Bot。",
                                        "打個招呼、交辦任務，或讓我為你建立例行任務與協作 Bot。",
                                    )
                                } else {
                                    hero.description.as_str()
                                }
                                .to_string(),
                            )
                            .text_size(px(13.0))
                            .text_color(theme.fg_muted),
                        )
                        .child(view().w_full().pt(px(8.0)).items_center().child(starter_col)),
                );
            }

            stream.into_element()
        })
    };

    // 2a. Isolated Needs-You tray (security approvals pinned expanded at top;
    //     work-item input prompts grouped in a collapsible sticky dock above the
    //     composer). Decoupled from `DirectStreamMemo` and mounted as a floating
    //     overlay above `composer` so worker/cross-topic approval churn never
    //     unmounts historical bubbles or shifts the scroll viewport height.
    let direct_needs_you_memo_sig = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            snapshot.with(|snap| direct_needs_you_memo(snap, &bot_id, theme))
        })
    };

    effect(move || {
        let has_cards = direct_needs_you_memo_sig
            .get()
            .is_some_and(|memo| !memo.needs_you.is_empty());
        if !has_cards && needs_you_tray_height.get_untracked() > 0.0 {
            needs_you_tray_height.set(0.0);
        }
    });

    let direct_needs_you_view = {
        let bridge = bridge.clone();
        dynamic(move || {
            let Some(memo) = direct_needs_you_memo_sig.get() else {
                return view().into_element();
            };
            if memo.needs_you.is_empty() {
                return view().into_element();
            }
            let theme = memo.theme;
            let locale = memo.locale;
            let pal = bot_palette(memo.tile_color, theme.dark);
            let expanded_tech = expanded_approval_tech.get();
            let more_open_id = expanded_needs_you_more.get();

            let mut approvals: Vec<&DirectNeedsYouCardMemo> = Vec::new();
            let mut work_items: Vec<&DirectNeedsYouCardMemo> = Vec::new();
            for card_memo in &memo.needs_you {
                if card_memo.entry.approval_request_id.is_some() {
                    approvals.push(card_memo);
                } else {
                    work_items.push(card_memo);
                }
            }

            let mut tray = view()
                .w_full()
                .min_w(px(0.0))
                .max_w(memo.content_max_w)
                .gap(px(8.0))
                .pointer_events(PointerEvents::Auto);

            // A. Security / tool permission approval cards — always visible on top, never collapsed.
            for card_memo in approvals {
                let entry = &card_memo.entry;
                let Some(req_id) = entry.approval_request_id.clone() else {
                    continue;
                };
                let approval_session_id = entry
                    .worker_session_id
                    .clone()
                    .unwrap_or_else(|| entry.session_id.clone());
                let (display_title, detail_text, tech_ref) =
                    humanize_permission_card(&memo.bot_name, &entry.title, &entry.detail, locale);
                let tech_key = req_id.clone();
                let show_tech = expanded_tech.contains(&tech_key);
                let is_remote = entry.source_instance_id.is_some();

                let b_deny = bridge.clone();
                let bid_deny = memo.bot_id.clone();
                let sid_deny = approval_session_id.clone();
                let rid_deny = req_id.clone();

                let b_always = bridge.clone();
                let bid_always = memo.bot_id.clone();
                let sid_always = approval_session_id.clone();
                let rid_always = req_id.clone();

                let b_allow = bridge.clone();
                let bid_allow = memo.bot_id.clone();
                let sid_allow = approval_session_id;
                let rid_allow = req_id;

                let mut card = view()
                    .w_full()
                    .min_w(px(0.0))
                    .p(px(12.0))
                    .rounded(px(16.0))
                    .bg(with_alpha(theme.surface_elevated, 0.98))
                    .border(px(1.0))
                    .border_color(with_alpha(theme.danger, 0.34))
                    .shadow_md()
                    .gap(px(8.0))
                    .child(
                        view()
                            .w_full()
                            .min_w(px(0.0))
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
                                            .size(px(22.0))
                                            .rounded(px(7.0))
                                            .bg(with_alpha(theme.danger, 0.13))
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .child(
                                                svg(icons::shield_alert())
                                                    .size(px(12.5))
                                                    .text_color(theme.danger),
                                            ),
                                    )
                                    .child(
                                        text(display_title)
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    ),
                            )
                            .child({
                                let mut right = view()
                                    .flex_shrink_0()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0));
                                if card_memo.is_other_topic {
                                    let b_jump = bridge.clone();
                                    let bid_jump = memo.bot_id.clone();
                                    let sid_jump = entry.session_id.clone();
                                    right = right.child(pill_button(
                                        locale.tr("Open topic", "跳转原话题", "跳轉原話題"),
                                        None,
                                        theme.surface_subtle,
                                        theme.surface_hover,
                                        theme.fg_secondary,
                                        None,
                                        move || {
                                            b_jump.send(BotSpaceCommand::SelectBotTopic {
                                                bot_id: bid_jump.clone(),
                                                session_id: sid_jump.clone(),
                                            });
                                        },
                                    ));
                                }
                                if let Some(ref instance_label) = entry
                                    .source_instance_label
                                    .as_ref()
                                    .or(entry.source_instance_id.as_ref())
                                {
                                    right = right.child(badge_pill(
                                        &format!("@{instance_label}"),
                                        theme.surface_subtle,
                                        theme.fg_secondary,
                                    ));
                                }
                                right.child(badge_pill(
                                    locale.tr("Approval needed", "需要授权", "需要授權"),
                                    with_alpha(theme.danger, 0.13),
                                    theme.danger,
                                ))
                            }),
                    );

                if !detail_text.trim().is_empty() {
                    card = card.child(
                        text(detail_text)
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary),
                    );
                }

                if let Some(tech) = tech_ref {
                    let toggle_key = tech_key.clone();
                    let label = if show_tech {
                        locale.tr("Hide tool details", "收起技术详情", "收起技術詳情")
                    } else {
                        locale.tr("Tool details", "查看工具详情", "檢視工具詳情")
                    };
                    card = card.child(
                        view()
                            .w_full()
                            .gap(px(4.0))
                            .child(
                                button()
                                    .on_press(move || {
                                        expanded_approval_tech.update(|set| {
                                            if !set.remove(&toggle_key) {
                                                set.insert(toggle_key.clone());
                                            }
                                        });
                                    })
                                    .self_start()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .child(
                                        text(label).text_size(px(11.0)).text_color(theme.fg_muted),
                                    )
                                    .child(
                                        svg(if show_tech {
                                            icons::chevron_up()
                                        } else {
                                            icons::chevron_down()
                                        })
                                        .size(px(10.5))
                                        .text_color(theme.fg_muted),
                                    ),
                            )
                            .child(if show_tech {
                                view()
                                    .w_full()
                                    .px(px(9.0))
                                    .py(px(5.5))
                                    .rounded(px(8.0))
                                    .bg(theme.surface_subtle)
                                    .child(
                                        text(tech).text_size(px(11.0)).text_color(theme.fg_muted),
                                    )
                                    .into_element()
                            } else {
                                view().into_element()
                            }),
                    );
                }

                card = card.child(
                    view()
                        .w_full()
                        .pt(px(2.0))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(pill_button(
                            locale.tr("Deny", "拒绝", "拒絕"),
                            Some(icons::x_mark()),
                            theme.surface_subtle,
                            theme.surface_hover,
                            theme.fg_secondary,
                            None,
                            move || {
                                if is_remote {
                                    b_deny.send(BotSpaceCommand::ResolveRemoteApproval {
                                        bot_id: bid_deny.clone(),
                                        local_approval_id: rid_deny.clone(),
                                        response: vibex_core::PermissionResponseKind::Deny,
                                    });
                                } else {
                                    b_deny.send(BotSpaceCommand::ResolvePermission {
                                        bot_id: bid_deny.clone(),
                                        session_id: sid_deny.clone(),
                                        request_id: rid_deny.clone(),
                                        response: vibex_core::PermissionResponseKind::Deny,
                                    });
                                }
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Always in this chat", "本对话始终允许", "本對話始終允許"),
                            None,
                            theme.surface_subtle,
                            theme.surface_hover,
                            theme.fg_secondary,
                            None,
                            move || {
                                if is_remote {
                                    b_always.send(BotSpaceCommand::ResolveRemoteApproval {
                                        bot_id: bid_always.clone(),
                                        local_approval_id: rid_always.clone(),
                                        response: vibex_core::PermissionResponseKind::AlwaysAllowForSession,
                                    });
                                } else {
                                    b_always.send(BotSpaceCommand::ResolvePermission {
                                        bot_id: bid_always.clone(),
                                        session_id: sid_always.clone(),
                                        request_id: rid_always.clone(),
                                        response: vibex_core::PermissionResponseKind::AlwaysAllowForSession,
                                    });
                                }
                            },
                        ))
                        .child(gradient_button(
                            locale.tr("Allow", "允许执行", "允許執行"),
                            Some(icons::check()),
                            pal.grad_from,
                            pal.grad_to,
                            pal.bubble_fg,
                            false,
                            move || {
                                if is_remote {
                                    b_allow.send(BotSpaceCommand::ResolveRemoteApproval {
                                        bot_id: bid_allow.clone(),
                                        local_approval_id: rid_allow.clone(),
                                        response: vibex_core::PermissionResponseKind::Approve,
                                    });
                                } else {
                                    b_allow.send(BotSpaceCommand::ResolvePermission {
                                        bot_id: bid_allow.clone(),
                                        session_id: sid_allow.clone(),
                                        request_id: rid_allow.clone(),
                                        response: vibex_core::PermissionResponseKind::Approve,
                                    });
                                }
                            },
                        )),
                );

                tray = tray.child(card);
            }

            // B. Work-item input prompts — collapsible sticky dock above composer.
            if !work_items.is_empty() {
                let multi = work_items.len() >= 2;
                let expanded = needs_you_work_expanded.get().unwrap_or(!multi);
                let now_ms = unix_timestamp_ms();
                let default_snooze_ms = build_smart_snooze_presets(now_ms, 0)
                    .first()
                    .map(|preset| preset.until_ms)
                    .unwrap_or(now_ms + 2 * 60 * 60 * 1000);

                let mut dock = view()
                    .w_full()
                    .min_w(px(0.0))
                    .rounded(px(16.0))
                    .bg(with_alpha(theme.surface_elevated, 0.98))
                    .border(px(1.0))
                    .border_color(with_alpha(pal.accent, 0.28))
                    .shadow_md()
                    .overflow_hidden();

                if multi || !expanded {
                    let count_str = work_items.len().to_string();
                    let header_title = if work_items.len() == 1 {
                        work_items[0].entry.title.clone()
                    } else {
                        locale.tr_fmt(
                            "{count} items need your input",
                            "{count} 项工作待你回复",
                            "{count} 項工作待你回覆",
                            &[("count", count_str)],
                        )
                    };
                    let nums_preview: String = work_items
                        .iter()
                        .filter_map(|c| c.entry.item_number.map(|n| format!("#{n}")))
                        .take(4)
                        .collect::<Vec<_>>()
                        .join(" · ");
                    let toggle_label = if expanded {
                        locale.tr("Collapse", "收起", "收起")
                    } else {
                        locale.tr("Expand", "展开", "展開")
                    };
                    let next_expanded = !expanded;

                    let mut left = view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .size(px(20.0))
                                .rounded(px(6.0))
                                .bg(pal.soft_tint)
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .child(
                                    svg(icons::message_circle())
                                        .size(px(11.5))
                                        .text_color(pal.accent),
                                ),
                        )
                        .child(
                            text(header_title)
                                .flex_shrink(1.0)
                                .min_w(px(0.0))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        );
                    if multi && !nums_preview.is_empty() {
                        left = left.child(badge_pill(
                            nums_preview,
                            theme.surface_subtle,
                            theme.fg_muted,
                        ));
                    }

                    dock = dock.child(
                        button()
                            .on_press(move || needs_you_work_expanded.set(Some(next_expanded)))
                            .w_full()
                            .min_w(px(0.0))
                            .px(px(12.0))
                            .py(px(8.5))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .child(left)
                            .child(
                                view()
                                    .flex_shrink_0()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        text(toggle_label)
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg_secondary),
                                    )
                                    .child(
                                        svg(if expanded {
                                            icons::chevron_down()
                                        } else {
                                            icons::chevron_up()
                                        })
                                        .size(px(11.0))
                                        .text_color(theme.fg_muted),
                                    ),
                            ),
                    );
                }

                if expanded {
                    if multi {
                        dock = dock.child(view().w_full().h(px(1.0)).bg(theme.border_subtle));
                    }
                    let mut list = view().w_full().min_w(px(0.0));
                    for (idx, card_memo) in work_items.iter().enumerate() {
                        let entry = &card_memo.entry;
                        if idx > 0 {
                            list = list.child(view().w_full().h(px(1.0)).bg(theme.border_subtle));
                        }
                        let item_id = entry.item_id.clone();
                        let is_more_open = more_open_id.as_deref() == Some(entry.id.as_str());

                        let mut title_row_left = view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(7.0));
                        if !multi {
                            title_row_left = title_row_left.child(
                                view()
                                    .size(px(20.0))
                                    .rounded(px(6.0))
                                    .bg(pal.soft_tint)
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        svg(icons::message_circle())
                                            .size(px(11.5))
                                            .text_color(pal.accent),
                                    ),
                            );
                        }
                        title_row_left = title_row_left.child(
                            button()
                                .on_press(move || {
                                    inspector_tab.set(0);
                                    inspector_open.set(true);
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .cursor_pointer()
                                .child(
                                    text(entry.title.clone())
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        );

                        let mut title_row_right = view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0));
                        if card_memo.is_other_topic {
                            let b_jump = bridge.clone();
                            let bid_jump = memo.bot_id.clone();
                            let sid_jump = entry.session_id.clone();
                            title_row_right = title_row_right.child(pill_button(
                                locale.tr("Open topic", "跳转原话题", "跳轉原話題"),
                                None,
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.fg_secondary,
                                None,
                                move || {
                                    b_jump.send(BotSpaceCommand::SelectBotTopic {
                                        bot_id: bid_jump.clone(),
                                        session_id: sid_jump.clone(),
                                    });
                                },
                            ));
                        }
                        if let Some(ref instance_label) = entry
                            .source_instance_label
                            .as_ref()
                            .or(entry.source_instance_id.as_ref())
                        {
                            title_row_right = title_row_right.child(badge_pill(
                                &format!("@{instance_label}"),
                                theme.surface_subtle,
                                theme.fg_secondary,
                            ));
                        }
                        title_row_right = title_row_right.child(badge_pill(
                            locale.tr("Needs input", "待你回复", "待你回覆"),
                            pal.soft_tint,
                            pal.accent,
                        ));
                        if !multi {
                            title_row_right = title_row_right.child(icon_btn(
                                icons::chevron_down(),
                                22.0,
                                11.0,
                                theme.fg_muted,
                                theme.surface_hover,
                                None,
                                move || needs_you_work_expanded.set(Some(false)),
                            ));
                        }

                        let mut item_box = view()
                            .w_full()
                            .min_w(px(0.0))
                            .px(px(12.0))
                            .py(px(10.0))
                            .gap(px(7.0))
                            .child(
                                view()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(title_row_left)
                                    .child(title_row_right),
                            );

                        if !entry.detail.trim().is_empty() {
                            item_box = item_box.child(
                                text(entry.detail.clone())
                                    .text_size(px(12.0))
                                    .text_color(theme.fg_secondary),
                            );
                        }

                        // Primary reply actions (left) + honest lifecycle controls (right).
                        let mut primary_group =
                            view().flex_row().flex_wrap().items_center().gap(px(6.0));
                        let quote_title = entry.title.clone();
                        let quote_excerpt = make_quote_excerpt(&entry.detail);
                        let quote_bot_id = memo.bot_id.clone();
                        let quote_item_id = item_id.clone();
                        let quote_session_id = entry.session_id.clone();
                        let quote_is_other_topic = card_memo.is_other_topic;
                        let quote_bridge = bridge.clone();
                        let quote_input_ref = composer_input_ref;

                        if !entry.options.is_empty()
                            && let Some(ref iid) = item_id
                        {
                            for (opt_idx, opt) in entry.options.iter().take(4).enumerate() {
                                let b_opt = bridge.clone();
                                let bid_opt = memo.bot_id.clone();
                                let iid_opt = iid.clone();
                                let sid_opt = entry.session_id.clone();
                                let title_opt = entry.title.clone();
                                let reply_opt = opt.clone();
                                let (bg, hover_bg, fg) = if opt_idx == 0 {
                                    (pal.soft_tint, theme.surface_hover, pal.accent)
                                } else {
                                    (theme.surface_subtle, theme.surface_hover, theme.fg)
                                };
                                primary_group = primary_group.child(pill_button(
                                    opt.clone(),
                                    None,
                                    bg,
                                    hover_bg,
                                    fg,
                                    None,
                                    move || {
                                        expanded_needs_you_more.set(None);
                                        b_opt.send(BotSpaceCommand::ReplyNeedsYouItem {
                                            bot_id: bid_opt.clone(),
                                            item_id: iid_opt.clone(),
                                            session_id: sid_opt.clone(),
                                            item_title: title_opt.clone(),
                                            reply_text: reply_opt.clone(),
                                        });
                                    },
                                ));
                            }
                            primary_group = primary_group.child(pill_button(
                                locale.tr("Custom reply", "自定义回复", "自訂回覆"),
                                Some(icons::reply()),
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.fg_secondary,
                                None,
                                move || {
                                    if quote_is_other_topic {
                                        quote_bridge.send(BotSpaceCommand::SelectBotTopic {
                                            bot_id: quote_bot_id.clone(),
                                            session_id: quote_session_id.clone(),
                                        });
                                    }
                                    reply_quote
                                        .set(Some((quote_title.clone(), quote_excerpt.clone())));
                                    reply_quote_item.set(quote_item_id.clone().map(|iid| {
                                        (quote_bot_id.clone(), iid, quote_session_id.clone())
                                    }));
                                    quote_input_ref.focus();
                                },
                            ));
                        } else {
                            primary_group = primary_group.child(pill_button(
                                locale.tr("Reply", "回复此项", "回覆此項"),
                                Some(icons::reply()),
                                pal.soft_tint,
                                theme.surface_hover,
                                pal.accent,
                                None,
                                move || {
                                    if quote_is_other_topic {
                                        quote_bridge.send(BotSpaceCommand::SelectBotTopic {
                                            bot_id: quote_bot_id.clone(),
                                            session_id: quote_session_id.clone(),
                                        });
                                    }
                                    reply_quote
                                        .set(Some((quote_title.clone(), quote_excerpt.clone())));
                                    reply_quote_item.set(quote_item_id.clone().map(|iid| {
                                        (quote_bot_id.clone(), iid, quote_session_id.clone())
                                    }));
                                    quote_input_ref.focus();
                                },
                            ));
                        }

                        let mut secondary_group =
                            view().flex_row().flex_wrap().items_center().gap(px(5.0));
                        if let Some(ref iid) = item_id {
                            let b_snz = bridge.clone();
                            let bid_snz = memo.bot_id.clone();
                            let iid_snz = iid.clone();
                            secondary_group = secondary_group.child(pill_button(
                                locale.tr("Snooze", "稍后提醒", "稍後提醒"),
                                Some(icons::clock()),
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.fg_secondary,
                                None,
                                move || {
                                    expanded_needs_you_more.set(None);
                                    b_snz.send(BotSpaceCommand::SnoozeItem {
                                        bot_id: bid_snz.clone(),
                                        item_id: iid_snz.clone(),
                                        until_ms: default_snooze_ms,
                                    });
                                },
                            ));

                            let b_done = bridge.clone();
                            let bid_done = memo.bot_id.clone();
                            let iid_done = iid.clone();
                            secondary_group = secondary_group.child(pill_button(
                                locale.tr("Done", "完成任务", "完成任務"),
                                Some(icons::check()),
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.fg,
                                None,
                                move || {
                                    expanded_needs_you_more.set(None);
                                    b_done.send(BotSpaceCommand::UpdateItemStatus {
                                        bot_id: bid_done.clone(),
                                        item_id: iid_done.clone(),
                                        status: BotItemStatus::Done,
                                    });
                                },
                            ));

                            let entry_id_toggle = entry.id.clone();
                            secondary_group = secondary_group.child(icon_btn(
                                icons::more_horizontal(),
                                28.0,
                                13.0,
                                if is_more_open {
                                    pal.accent
                                } else {
                                    theme.fg_muted
                                },
                                theme.surface_hover,
                                if is_more_open {
                                    Some(pal.soft_tint)
                                } else {
                                    Some(theme.surface_subtle)
                                },
                                move || {
                                    expanded_needs_you_more.update(|cur| {
                                        if cur.as_deref() == Some(entry_id_toggle.as_str()) {
                                            *cur = None;
                                        } else {
                                            *cur = Some(entry_id_toggle.clone());
                                        }
                                    });
                                },
                            ));
                        } else {
                            let b_clear = bridge.clone();
                            let bid_clear = memo.bot_id.clone();
                            let key_clear = entry.id.clone();
                            secondary_group = secondary_group.child(pill_button(
                                locale.tr("Clear", "清除", "清除"),
                                Some(icons::check()),
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.fg_secondary,
                                None,
                                move || {
                                    b_clear.send(BotSpaceCommand::MarkInboxState {
                                        bot_id: bid_clear.clone(),
                                        item_key: key_clear.clone(),
                                        state: BotInboxMarkState::Cleared,
                                    });
                                },
                            ));
                        }

                        item_box = item_box.child(
                            view()
                                .w_full()
                                .pt(px(2.0))
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(primary_group)
                                .child(secondary_group),
                        );

                        if is_more_open && let Some(ref iid) = item_id {
                            let b_cancel = bridge.clone();
                            let bid_cancel = memo.bot_id.clone();
                            let iid_cancel = iid.clone();
                            let b_hide = bridge.clone();
                            let bid_hide = memo.bot_id.clone();
                            let iid_hide = iid.clone();
                            item_box = item_box.child(
                                view()
                                    .w_full()
                                    .pt(px(4.0))
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(6.0))
                                    .child(pill_button(
                                        locale.tr("View in inspector", "在侧栏查看", "在側欄檢視"),
                                        Some(icons::panel_right()),
                                        theme.surface_subtle,
                                        theme.surface_hover,
                                        theme.fg_secondary,
                                        None,
                                        move || {
                                            expanded_needs_you_more.set(None);
                                            inspector_tab.set(0);
                                            inspector_open.set(true);
                                        },
                                    ))
                                    .child(pill_button(
                                        locale.tr("Hide reminder", "仅隐藏提醒", "僅隱藏提醒"),
                                        None,
                                        theme.surface_subtle,
                                        theme.surface_hover,
                                        theme.fg_secondary,
                                        None,
                                        move || {
                                            expanded_needs_you_more.set(None);
                                            b_hide.send(BotSpaceCommand::DismissNeedsYou {
                                                bot_id: bid_hide.clone(),
                                                item_id: iid_hide.clone(),
                                            });
                                        },
                                    ))
                                    .child(pill_button(
                                        locale.tr("Cancel item", "取消任务", "取消任務"),
                                        Some(icons::x_mark()),
                                        with_alpha(theme.danger, 0.11),
                                        with_alpha(theme.danger, 0.19),
                                        theme.danger,
                                        None,
                                        move || {
                                            expanded_needs_you_more.set(None);
                                            b_cancel.send(BotSpaceCommand::UpdateItemStatus {
                                                bot_id: bid_cancel.clone(),
                                                item_id: iid_cancel.clone(),
                                                status: BotItemStatus::Canceled,
                                            });
                                        },
                                    )),
                            );
                        }

                        list = list.child(item_box);
                    }
                    if multi {
                        dock = dock.child(
                            scroll()
                                .w_full()
                                .min_w(px(0.0))
                                .max_h(px(230.0))
                                .child(list),
                        );
                    } else {
                        dock = dock.child(list);
                    }
                }

                tray = tray.child(dock);
            }

            tray.into_element()
        })
    };

    let direct_needs_you_tray_overlay = view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .bottom(move || px(composer_height.get() + 6.0))
        .z_index(9)
        .px(px(24.0))
        .items_center()
        .pointer_events(PointerEvents::None)
        .on_layout(move |bounds: &Bounds<Points>| {
            let h = if bounds.size.height.0 > 1.0 {
                bounds.size.height.0 + 6.0
            } else {
                0.0
            };
            if (needs_you_tray_height.get_untracked() - h).abs() > 0.5 {
                needs_you_tray_height.set(h);
            }
        })
        .child(direct_needs_you_view);

    // 2b. Streaming-isolated inline offer cards mounted directly below `direct_needs_you_view`
    //     inside the scroll container. Keyed on a memo that omits streaming text deltas
    //     so accept & close/dismiss buttons never unmount between MouseDown and MouseUp.
    let direct_offers_memo = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            let sent_ms = last_user_send_ms.get();
            snapshot.with(|snap| {
                let status = snap.statuses.iter().find(|s| s.bot.id == bot_id)?;
                let active_session_id = snap.active_session_id_for(&bot_id);
                let latest_user_ts_ms = latest_direct_user_message_ts_ms(&snap.direct_timeline);
                let offers = visible_direct_inline_offers(
                    &snap.direct_offers,
                    active_session_id.as_ref(),
                    latest_user_ts_ms,
                    sent_ms,
                );
                Some(DirectOffersMemo {
                    bot_id: status.bot.id.clone(),
                    tile_color: status.bot.avatar.tile_color,
                    offers,
                    content_max_w: content_max_w_length(&snap.appearance),
                    theme,
                })
            })
        })
    };

    let direct_offers_view = {
        let bridge = bridge.clone();
        dynamic(move || {
            let Some(memo) = direct_offers_memo.get() else {
                return view().into_element();
            };
            if memo.offers.is_empty() {
                return view().into_element();
            }
            let theme = memo.theme;
            let pal = bot_palette(memo.tile_color, theme.dark);
            let mut col = view()
                .w_full()
                .min_w(px(0.0))
                .max_w(memo.content_max_w)
                .px(px(24.0))
                .pt(px(12.0))
                .gap(px(10.0));

            for offer in memo.offers {
                let offer_id = offer.offer_id.clone();
                let offer_id_dismiss = offer.offer_id.clone();
                let grant_project_id = offer
                    .payload
                    .get("projectId")
                    .and_then(|v| v.as_str())
                    .and_then(|s| ProjectId::parse(s).ok());
                let b_accept = bridge.clone();
                let b_dismiss = bridge.clone();
                let bid_accept = memo.bot_id.clone();
                let bid_dismiss = memo.bot_id.clone();

                col = col.child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .flex_row()
                        .justify_start()
                        .child(
                            view()
                                .flex_shrink(1.0)
                                .w_full()
                                .min_w(px(0.0))
                                .max_w(px(560.0))
                                .p(px(14.0))
                                .rounded(px(16.0))
                                .bg(theme.surface_card)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex_row()
                                .items_start()
                                .justify_between()
                                .gap(px(12.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .gap(px(4.0))
                                        .child(
                                            text(offer.title)
                                                .min_w(px(0.0))
                                                .whitespace_normal()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.fg),
                                        )
                                        .child(
                                            text(offer.description)
                                                .min_w(px(0.0))
                                                .whitespace_normal()
                                                .text_size(px(12.0))
                                                .text_color(theme.fg_muted),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .flex_shrink_0()
                                        .child(gradient_button(
                                            offer.action_label,
                                            None,
                                            pal.grad_from,
                                            pal.grad_to,
                                            pal.bubble_fg,
                                            false,
                                            move || {
                                                b_accept.send(BotSpaceCommand::AcceptOffer {
                                                    bot_id: bid_accept.clone(),
                                                    offer_id: offer_id.clone(),
                                                    grant_project_id: grant_project_id.clone(),
                                                })
                                            },
                                        ))
                                        .child(icon_btn(
                                            icons::x_mark(),
                                            26.0,
                                            12.0,
                                            theme.fg_muted,
                                            theme.surface_hover,
                                            None,
                                            move || {
                                                b_dismiss.send(BotSpaceCommand::DismissOffer {
                                                    bot_id: bid_dismiss.clone(),
                                                    offer_id: offer_id_dismiss.clone(),
                                                })
                                            },
                                        )),
                                ),
                        ),
                );
            }

            col.into_element()
        })
    };

    // 3. Inline composer docks above the persistent input pill:
    //    actionable runtime errors and pinned collapsible Plan checklist.
    //    Isolated behind a fine-grained PartialEq memo so streaming tokens, tool
    //    activity ticks, queue updates, or unrelated Bot snapshots never rebuild it.
    //    The bottom-left live mini-Bot + expandable tool activity pill lives in its
    //    own floating overlay (`activity_pill_overlay`) below so showing, hiding, or
    //    expanding it never resizes the conversation `scroll()` viewport.
    let direct_composer_top_memo_sig = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            let dismissed = dismissed_plan_key.get();
            snapshot
                .with(|snap| direct_composer_top_memo(snap, &bot_id, dismissed.as_deref(), theme))
        })
    };
    let composer_top = dynamic(move || {
        let Some(memo) = direct_composer_top_memo_sig.get() else {
            return view().into_element();
        };
        let theme = memo.theme;
        let locale = memo.locale;
        let content_max_w = memo.content_max_w;
        let pal = bot_palette(memo.tile_color, theme.dark);

        let mut stack = view().w_full().items_center();

        if let Some(msg) = memo.actionable_error_text {
            stack = stack.child(
                view()
                    .w_full()
                    .max_w(content_max_w)
                    .mb(px(6.0))
                    .px(px(12.0))
                    .py(px(7.0))
                    .rounded(px(12.0))
                    .bg(with_alpha(theme.danger, 0.11))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg(icons::alert_triangle())
                            .size(px(13.0))
                            .text_color(theme.danger),
                    )
                    .child(
                        text(msg)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .text_color(theme.danger)
                            .truncate(),
                    ),
            );
        }

        if let Some(plan) = memo.active_plan.as_ref() {
            stack = stack.child(render_bot_plan_dock(
                plan,
                pal,
                theme,
                locale,
                content_max_w,
                plan_collapsed_override,
                dismissed_plan_key,
            ));
        }

        stack.into_element()
    });

    // Independent fine-grained memo slot for the pre-send queue tray so streaming
    // timeline/tool updates never unmount or rebuild its Send Now / Edit / Delete buttons.
    let composer_queue_tray_memo = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            snapshot.with(|snap| direct_composer_queue_tray_memo(snap, &bot_id, theme))
        })
    };
    let composer_queue_tray = {
        let bridge = bridge.clone();
        dynamic(move || {
            let Some(tray) = composer_queue_tray_memo.get() else {
                return view().into_element();
            };
            let sk_edit = tray.scope_key.clone();
            let b_edit = bridge.clone();
            view()
                .w_full()
                .items_center()
                .child(render_composer_queue_tray(
                    &tray.scope_key,
                    &tray.items,
                    tray.paused,
                    tray.steering_queue_id,
                    tray.content_max_w,
                    tray.locale,
                    tray.theme,
                    bridge.clone(),
                    move |item: BotComposerQueueItem| {
                        let (font_weight, interface_font_family) =
                            snapshot.with_untracked(|snap| {
                                (
                                    snap.appearance.clamped_interface_font_weight(),
                                    snap.appearance.interface_font_family.clone(),
                                )
                            });
                        let active_font_scale = font_scale();
                        let input_font_spec = bot_composer_measure_font_spec(
                            font_weight,
                            active_font_scale,
                            interface_font_family.as_deref(),
                        );
                        let label_font_spec = bot_composer_measure_font_spec(
                            font_weight.max(500),
                            active_font_scale,
                            interface_font_family.as_deref(),
                        );
                        let vp_w = composer_input_viewport.get_untracked().0;
                        let max_pill_width = if vp_w > 1.0 {
                            (vp_w - 8.0).clamp(
                                INLINE_ATTACHMENT_MIN_PILL_WIDTH,
                                INLINE_ATTACHMENT_MAX_PILL_WIDTH,
                            )
                        } else {
                            INLINE_ATTACHMENT_MAX_PILL_WIDTH
                        };
                        let (restored_text, rev) = inline_attachments.with(|state| {
                            let text = state.rehydrate_from_queued_message_with(
                                &sk_edit,
                                &item.text,
                                &item.attachments,
                                max_pill_width,
                                |s| measure_text(&input_font_spec, s).0,
                                |s| measure_text(&label_font_spec, s).0,
                            );
                            (text, state.revision())
                        });
                        if inline_bindings_version.get_untracked() != rev {
                            inline_bindings_version.set(rev);
                        }
                        let caret_end =
                            u32::try_from(restored_text.encode_utf16().count()).unwrap_or(u32::MAX);
                        composer_caret_utf16.with(|c| c.set(caret_end));
                        composer_last_selection.with(|c| c.set((caret_end, caret_end)));
                        composer_overlay_selection.set((caret_end, caret_end));
                        composer_text.set(restored_text);
                        composer_input_ref.set_selection(caret_end, caret_end);
                        composer_input_ref.focus();
                        if !item.attachments.is_empty() {
                            b_edit.send(BotSpaceCommand::RestoreComposerAttachments {
                                scope_key: sk_edit.clone(),
                                attachments: item.attachments,
                            });
                        }
                        b_edit.send(BotSpaceCommand::RemoveQueuedMessage {
                            scope_key: sk_edit.clone(),
                            queue_id: item.id,
                        });
                    },
                ))
                .into_element()
        })
    };

    let composer_reply_quote_memo = {
        let bot_id = bot_id.clone();
        computed(move || {
            let quote = reply_quote.get()?;
            let theme = theme_memo.get();
            snapshot.with(|snap| {
                let status = snap.statuses.iter().find(|s| s.bot.id == bot_id)?;
                let pal = bot_palette(status.bot.avatar.tile_color, theme.dark);
                Some(ComposerReplyQuoteMemo {
                    quote,
                    accent: pal.accent,
                    tint: pal.soft_tint,
                    content_max_w: content_max_w_length(&snap.appearance),
                    locale: snap.locale,
                    theme,
                })
            })
        })
    };
    let composer_reply_quote = dynamic(move || {
        let Some(memo) = composer_reply_quote_memo.get() else {
            return view().into_element();
        };
        view()
            .w_full()
            .items_center()
            .child(render_quote_preview_bar(
                memo.quote,
                memo.accent,
                memo.tint,
                memo.content_max_w,
                memo.locale,
                memo.theme,
                move || {
                    reply_quote.set(None);
                    reply_quote_item.set(None);
                },
            ))
            .into_element()
    });

    // 4. Persistent unified rounded composer card (`input()` stays mounted across streaming),
    //    aligned with the desktop Project session composer (surface fill, focus ring highlight,
    //    attachments, pre-send queue, Stop button, predicted input Tab-accept, and `@`/`/` popovers).
    let composer_style_memo = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            snapshot.with(|snap| {
                let bot_name = snap
                    .statuses
                    .iter()
                    .find(|s| s.bot.id == bot_id)
                    .map(|s| s.bot.name.clone())
                    .unwrap_or_else(|| "Bot".to_string());
                DirectComposerStyleMemo {
                    bot_name,
                    locale: snap.locale,
                    theme,
                }
            })
        })
    };

    let is_generating_memo = {
        let bot_id = bot_id.clone();
        computed(move || {
            let awaiting = pending_outgoing.with(|p| p.awaiting_reply);
            if awaiting {
                return true;
            }
            snapshot.with(|snap| {
                let status = snap.statuses.iter().find(|s| s.bot.id == bot_id);
                let active_session_id = snap.active_session_id_for(&bot_id);
                let (_, has_streaming) = collect_direct_chat_entries(&snap.direct_timeline);
                status.is_some_and(|st| {
                    snap.is_direct_session_generating(&bot_id, active_session_id.as_ref(), st)
                }) || has_streaming
            })
        })
    };
    let staged_attachments_memo = computed(move || {
        let scope_key = direct_scope_key_memo.get();
        snapshot.with(|snap| snap.staged_attachments_for(&scope_key).to_vec())
    });
    effect(move || {
        let scope_key = direct_scope_key_memo.get();
        let atts = staged_attachments_memo.get();
        bot_composer_sync_inline_attachments(
            &scope_key,
            &atts,
            snapshot,
            composer_text,
            inline_attachments,
            inline_bindings_version,
            composer_caret_utf16,
            composer_last_selection,
            composer_overlay_selection,
            composer_geometry,
            composer_input_viewport,
            composer_input_ref,
        );
    });
    let has_draft_memo = computed(move || {
        !composer_text.with(|t| t.trim().is_empty())
            || !staged_attachments_memo.with(|a| a.is_empty())
    });
    let predicted_input_memo = computed(move || {
        if is_generating_memo.get() {
            return None;
        }
        snapshot.with(|snap| snap.direct_predicted_input.clone())
    });
    let predicted_active_memo = computed(move || {
        composer_focused.get()
            && composer_text.with(|t| t.is_empty())
            && composer_composing_text.with(|c| c.is_empty())
            && predicted_input_memo.with(|p| p.is_some())
    });
    let active_popover_memo = {
        let bot_id = bot_id.clone();
        computed(move || {
            let text = composer_text.get();
            if popover_dismissed_text.with(|d| d.as_deref() == Some(text.as_str())) {
                return None;
            }
            let mode = detect_composer_popover(&text)?;
            let generating = is_generating_memo.get();
            let has_items = snapshot.with(|snap| match &mode {
                ComposerPopoverMode::Mention { query, .. } => {
                    !filter_mention_candidates(snap, None, query).is_empty()
                }
                ComposerPopoverMode::Slash { query } => {
                    let paused = snap
                        .statuses
                        .iter()
                        .find(|s| s.bot.id == bot_id)
                        .is_some_and(|s| s.bot.paused);
                    let slash_busy = is_direct_slash_busy(snap, &bot_id, generating);
                    !filter_slash_commands(true, paused, slash_busy, query, snap.locale).is_empty()
                }
            });
            has_items.then_some(mode)
        })
    };
    // Close the floating activity drawer whenever a composer overlay
    // (runtime picker, quick-action menu, or `@`/`/` popover) opens so it
    // never lingers underneath `composer_overlay`.
    effect(move || {
        let rt_open = runtime_menu_open.get();
        let quick_open = quick_menu_open.get();
        let popover_open = active_popover_memo.with(|p| p.is_some());
        if (rt_open || quick_open || popover_open) && tool_drawer_open.get_untracked() {
            tool_drawer_open.set(false);
        }
    });

    // Independent fine-grained memo slot + non-squeezing floating overlay for the
    // bottom-left mini-Bot activity pill and expandable drawer. Anchored directly
    // above the measured composer bounds so toggling visibility or expanding the
    // drawer never shrinks the `scroll()` viewport or pushes chat messages upward.
    let direct_activity_pill_memo_sig = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            snapshot.with(|snap| direct_activity_pill_memo(snap, &bot_id, theme))
        })
    };
    {
        let last_turn_key = stored(Option::<i64>::None);
        effect(move || {
            let next_key = direct_activity_pill_memo_sig
                .with(|m| m.as_ref().map(|pill| pill.activity.turn_key));
            let changed = last_turn_key.with(|slot| {
                if *slot != next_key {
                    *slot = next_key;
                    true
                } else {
                    false
                }
            });
            if changed && tool_drawer_open.get_untracked() {
                tool_drawer_open.set(false);
            }
        });
    }
    // Register Escape dismissal for the activity drawer ONLY when no higher-priority
    // modal menu, composer popover, or inline edit owns Escape.
    let activity_drawer_escape_binding = when(
        move || {
            tool_drawer_open.get()
                && !runtime_menu_open.get()
                && !quick_menu_open.get()
                && active_popover_memo.with(|p| p.is_none())
                && !history_menu_open.get()
                && bubble_context_menu.with(|m| m.is_none())
                && !renaming_topic.get()
        },
        move || {
            on_key_with(
                "escape",
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    over_focused: nsh_core::keymap::OverFocused::Always,
                    ..Default::default()
                },
                move |_| {
                    if !runtime_menu_open.get_untracked()
                        && !quick_menu_open.get_untracked()
                        && active_popover_memo.get_untracked().is_none()
                        && !history_menu_open.get_untracked()
                        && bubble_context_menu.with_untracked(|m| m.is_none())
                        && !renaming_topic.get_untracked()
                    {
                        tool_drawer_open.set(false);
                    }
                },
            );
            view()
        },
    );
    let activity_pill_overlay = view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .bottom(move || {
            px(composer_height.get() + needs_you_tray_height.get() + ACTIVITY_PILL_COMPOSER_GAP_PX)
        })
        .z_index(8)
        .px(px(24.0))
        .items_center()
        .pointer_events(PointerEvents::None)
        .child(activity_drawer_escape_binding)
        .child(dynamic(move || {
            let Some(memo) = direct_activity_pill_memo_sig.get() else {
                return view().into_element();
            };
            let pal = bot_palette(memo.avatar.tile_color, memo.theme.dark);
            render_bot_tool_activity_bar(
                &memo.bot_id,
                &memo.avatar,
                memo.expression,
                &memo.activity,
                memo.is_working_indicator,
                pal,
                memo.theme,
                memo.locale,
                memo.content_max_w,
                tool_drawer_open,
                move || {
                    runtime_menu_open.set(false);
                    quick_menu_open.set(false);
                    if active_popover_memo.get_untracked().is_some() {
                        popover_dismissed_text.set(Some(composer_text.get_untracked()));
                    }
                },
                avatar_clock,
            )
        }));
    let is_slim_memo = computed(move || {
        let has_quote = reply_quote.with(|q| q.is_some());
        let has_attachments = !staged_attachments_memo.with(|a| a.is_empty());
        let (font_weight, interface_font_family, has_runtime_status) = snapshot.with(|snap| {
            (
                snap.appearance.clamped_interface_font_weight(),
                snap.appearance.interface_font_family.clone(),
                snap.active_bot_runtime_state
                    .as_ref()
                    .is_some_and(|st| st.status != SessionRuntimeSelectionStatus::Ready),
            )
        });
        let active_font_scale = font_scale();
        let predicted = predicted_input_memo.get();
        let is_generating = is_generating_memo.get();
        let geometry = composer_geometry.get();

        let (draft_is_empty, draft_rows, predicted_rows) = composer_text.with(|draft| {
            composer_composing_text.with(|composing| {
                let draft_is_empty = draft.is_empty() && composing.is_empty();
                let has_draft_for_action =
                    !draft.trim().is_empty() || !composing.trim().is_empty() || has_attachments;
                let trailing_width = BOT_COMPOSER_SLIM_RUNTIME_CHIP_MAX_WIDTH
                    + 4.0
                    + if is_generating && has_draft_for_action {
                        BOT_COMPOSER_SLIM_DUAL_ACTION_WIDTH
                    } else {
                        BOT_COMPOSER_SLIM_PRIMARY_ACTION_WIDTH
                    }
                    + if has_runtime_status {
                        BOT_COMPOSER_SLIM_STATUS_BADGE_WIDTH
                    } else {
                        0.0
                    }
                    + if draft_is_empty && predicted.is_some() {
                        BOT_COMPOSER_SLIM_TAB_PILL_WIDTH
                    } else {
                        0.0
                    };
                let slim_width = bot_composer_slim_input_width(
                    geometry.surface_width,
                    BOT_COMPOSER_SLIM_DIRECT_LEADING_WIDTH,
                    trailing_width,
                    geometry.slim_input_width,
                );
                let font_spec = bot_composer_measure_font_spec(
                    font_weight,
                    active_font_scale,
                    interface_font_family.as_deref(),
                );
                let font_spec_hash = bot_composer_font_spec_hash(&font_spec);
                let wrap_width = geometry.effective_wrap_width(slim_width, font_spec_hash);
                let measure = |s: &str| measure_text(&font_spec, s).0;
                let draft_rows = if composing.is_empty() {
                    bot_composer_wrapped_rows_with(draft, wrap_width, measure)
                } else {
                    let combined = format!("{draft}{composing}");
                    bot_composer_wrapped_rows_with(&combined, wrap_width, measure)
                };
                let predicted_rows = if draft_is_empty && let Some(pred) = predicted.as_ref() {
                    bot_composer_wrapped_rows_with(&pred.text, wrap_width, measure)
                } else {
                    1
                };
                (draft_is_empty, draft_rows, predicted_rows)
            })
        });

        bot_composer_density(
            draft_rows.max(predicted_rows),
            draft_is_empty && predicted_rows <= 1,
            has_quote || has_attachments,
            BotComposerDensityPref::Auto,
        ) == BotComposerDensity::Slim
    });
    let content_max_w_memo =
        computed(move || snapshot.with(|s| content_max_w_length(&s.appearance)));
    let command_enter_memo =
        computed(move || snapshot.with(|s| s.appearance.command_enter_to_send));

    let confirm_active_popover: Rc<dyn Fn() -> bool> = {
        let bot_id = bot_id.clone();
        let exec_slash = execute_direct_slash.clone();
        Rc::new(move || {
            let Some(mode) = active_popover_memo.get_untracked() else {
                return false;
            };
            let idx = popover_selected_idx.get_untracked();
            match mode {
                ComposerPopoverMode::Mention {
                    trigger_start,
                    query,
                } => {
                    let picked = snapshot.with_untracked(|snap| {
                        let list = filter_mention_candidates(snap, None, &query);
                        list.get(idx).or_else(|| list.first()).cloned()
                    });
                    if let Some(cand) = picked {
                        let cur = composer_text.get_untracked();
                        let next = apply_mention_insertion(&cur, trigger_start, &cand);
                        composer_text.set(next);
                        popover_selected_idx.set(0);
                        popover_dismissed_text.set(None);
                        return true;
                    }
                    false
                }
                ComposerPopoverMode::Slash { query } => {
                    let generating = is_generating_memo.get_untracked();
                    let picked = snapshot.with_untracked(|snap| {
                        let paused = snap
                            .statuses
                            .iter()
                            .find(|s| s.bot.id == bot_id)
                            .is_some_and(|s| s.bot.paused);
                        let slash_busy = is_direct_slash_busy(snap, &bot_id, generating);
                        let list =
                            filter_slash_commands(true, paused, slash_busy, &query, snap.locale);
                        list.get(idx)
                            .or_else(|| list.first())
                            .map(|i| i.kind.clone())
                    });
                    if let Some(kind) = picked {
                        exec_slash(kind);
                        return true;
                    }
                    false
                }
            }
        })
    };

    let dispatch_mod_enter = dispatch_direct_send.clone();
    let confirm_mod_enter = confirm_active_popover.clone();
    on_key_with(
        "mod+enter",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            ..Default::default()
        },
        move |_| {
            if composer_focused.get_untracked() {
                if confirm_mod_enter() {
                    return;
                }
                let raw = composer_text.get_untracked();
                dispatch_mod_enter(&raw, true);
            }
        },
    );
    // Input history navigation (`Up` / `Down`) when focused with no popover open.
    on_key_with(
        "up",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            pass_through: true,
            ..Default::default()
        },
        move |_| {
            if composer_focused.get_untracked() && active_popover_memo.get_untracked().is_none() {
                let draft = composer_text.get_untracked();
                if let Some(prev) = composer_history.with(|h| h.navigate_up(&draft)) {
                    composer_text.set(prev);
                }
            }
        },
    );
    on_key_with(
        "down",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            pass_through: true,
            ..Default::default()
        },
        move |_| {
            if composer_focused.get_untracked()
                && active_popover_memo.get_untracked().is_none()
                && let Some(next) = composer_history.with(|h| h.navigate_down())
            {
                composer_text.set(next);
            }
        },
    );

    let dispatch_sub = dispatch_direct_send.clone();
    let confirm_sub = confirm_active_popover.clone();
    let dispatch_btn_top = dispatch_direct_send.clone();
    let dispatch_btn_bottom = dispatch_direct_send.clone();
    let stop_btn_top = stop_direct_bot.clone();
    let stop_btn_bottom = stop_direct_bot.clone();
    let stop_key_escape = stop_direct_bot;

    let direct_runtime_chip_memo_sig = {
        let bot_id = bot_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            snapshot.with(|snap| direct_runtime_chip_memo(snap, &bot_id, theme))
        })
    };

    let build_runtime_chip = move |style: &DirectComposerStyleMemo, compact_max_w: f32| {
        let theme = style.theme;
        let rt_open = runtime_menu_open.get();
        let rest_bg = with_alpha(theme.surface_elevated, 0.0);
        let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
        let active_bg = with_alpha(theme.fg, if theme.dark { 0.11 } else { 0.06 });
        let mono_color = with_alpha(theme.fg, 0.88);
        let semantic_blue = hsla(217.0, 0.88, if theme.dark { 0.64 } else { 0.50 }, 1.0);

        let chip_memo = direct_runtime_chip_memo_sig.get();
        let runtime_summary = chip_memo.summary;
        let runtime_icon = chip_memo.icon;
        let runtime_status = chip_memo.status_badge;

        let mut rt_chip = button()
            .on_press(move || {
                let next = !runtime_menu_open.get();
                if next {
                    quick_menu_open.set(false);
                    tool_drawer_open.set(false);
                }
                runtime_menu_open.set(next);
            })
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .max_w(px(compact_max_w))
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(8.0))
            .bg(if rt_open { active_bg } else { rest_bg })
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .transition_all()
            .duration(130.0)
            .ease_out()
            .hover(move |s| s.bg(if rt_open { active_bg } else { hover_bg }))
            .active(|s| s.scale(0.98))
            .child(render_brand_icon(
                runtime_icon.as_ref(),
                icons::sparkles(),
                15.5,
                semantic_blue,
                mono_color,
            ))
            .child(
                text(runtime_summary.provider_model_label)
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            );

        if let Some(effort) = runtime_summary.effort_label {
            rt_chip = rt_chip.child(
                text(effort)
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.fg_muted),
            );
        }

        rt_chip = rt_chip.child(
            svg(icons::chevron_down())
                .size(px(12.5))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        );

        (rt_chip, runtime_status)
    };

    // Permanently mounted inline attachment overlay painted directly over
    // non-breaking markers inside `input()`, aligned with project sessions
    // (no separate top thumbnail strip).
    let inline_attachments_overlay_slot = bot_composer_inline_attachments_overlay_slot(
        move || direct_scope_key_memo.get(),
        staged_attachments_memo,
        inline_attachments,
        inline_bindings_version,
        composer_text,
        composer_composing_text,
        composer_caret_utf16,
        composer_overlay_selection,
        composer_input_scroll_y,
        composer_input_viewport,
        is_slim_memo,
        theme_memo,
        snapshot,
        bridge.clone(),
    );

    // Consume completed speech dictation transcripts for the current Bot direct scope.
    let last_speech_insert_seq = signal(0u64);
    {
        let dispatch_speech = dispatch_direct_send.clone();
        effect(move || {
            let payload = snapshot.with(|snap| snap.speech_dictation_insert.clone());
            let Some((seq, scope_key, transcript, auto_send)) = payload else {
                return;
            };
            if seq == 0 || seq == last_speech_insert_seq.get_untracked() {
                return;
            }
            if scope_key != direct_scope_key_memo.get_untracked() {
                return;
            }
            last_speech_insert_seq.set(seq);
            let trimmed = transcript.trim();
            if trimmed.is_empty() {
                return;
            }
            let current = composer_text.get_untracked();
            let next = if current.trim().is_empty() {
                trimmed.to_string()
            } else {
                let needs_space = !current.ends_with(char::is_whitespace)
                    && current
                        .chars()
                        .last()
                        .is_some_and(|c| c.is_ascii_alphanumeric())
                    && trimmed
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphanumeric());
                if needs_space {
                    format!("{current} {trimmed}")
                } else {
                    format!("{current}{trimmed}")
                }
            };
            composer_text.set(next.clone());
            if auto_send {
                dispatch_speech(&next, true);
            }
        });
    }

    // Permanently mounted at tree position [0, 0] so `input()` stays fixed at [0, 1, 0]
    // across Slim <-> Full auto-grow transitions without dropping focus.
    let top_leading_slot = {
        let bridge = bridge.clone();
        dynamic(move || {
            if !is_slim_memo.get() {
                return view().into_element();
            }
            let theme = theme_memo.get();
            let menu_open = quick_menu_open.get();
            let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
            let b_attach = bridge.clone();
            let sk_attach = direct_scope_key_memo.get();
            let (speech_rec_scope, speech_transcribing, speech_elapsed_ms, speech_dl_pct, locale) =
                snapshot.with(|snap| {
                    (
                        snap.speech_dictation_scope.clone(),
                        snap.speech_dictation_transcribing,
                        snap.speech_dictation_elapsed_ms,
                        snap.speech_download_percent,
                        snap.locale,
                    )
                });
            let is_rec_here =
                !speech_transcribing && speech_rec_scope.as_deref() == Some(sk_attach.as_str());
            let is_transcribing_here =
                speech_transcribing && speech_rec_scope.as_deref() == Some(sk_attach.as_str());
            let b_mic = bridge.clone();
            let sk_mic = sk_attach.clone();
            let mic_control: AnyElement = if is_rec_here {
                let secs = speech_elapsed_ms / 1000;
                let timer = format!("{}:{:02}", secs / 60, secs % 60);
                button()
                    .on_press(move || {
                        b_mic.send(BotSpaceCommand::StopBotDictation { auto_send: false });
                    })
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded_full()
                    .bg(with_alpha(
                        theme.danger,
                        if theme.dark { 0.22 } else { 0.14 },
                    ))
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .child(
                        svg(icons::stop_square())
                            .size(px(11.0))
                            .text_color(theme.danger),
                    )
                    .child(
                        text(timer)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.danger),
                    )
                    .into_element()
            } else if is_transcribing_here {
                badge_pill(
                    locale.tr("Transcribing", "转写中", "轉寫中"),
                    theme.surface_subtle,
                    theme.fg_secondary,
                )
                .into_element()
            } else if let Some(pct) = speech_dl_pct {
                button()
                    .on_press(move || {
                        b_mic.send(BotSpaceCommand::OpenSpeechSettings);
                    })
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded_full()
                    .bg(theme.surface_subtle)
                    .cursor_pointer()
                    .child(
                        text(format!("{pct}%"))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.primary),
                    )
                    .into_element()
            } else {
                icon_btn(
                    icons::mic(),
                    28.0,
                    14.5,
                    theme.fg_secondary,
                    hover_bg,
                    None,
                    move || {
                        b_mic.send(BotSpaceCommand::ToggleBotDictation {
                            scope_key: sk_mic.clone(),
                        });
                    },
                )
                .into_element()
            };

            view()
                .flex_shrink_0()
                .h(px(32.0))
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(icon_btn(
                    if menu_open {
                        icons::x_mark()
                    } else {
                        icons::plus()
                    },
                    30.0,
                    15.0,
                    if menu_open {
                        theme.fg
                    } else {
                        theme.fg_secondary
                    },
                    hover_bg,
                    if menu_open {
                        Some(theme.surface_active)
                    } else {
                        None
                    },
                    move || {
                        let next = !quick_menu_open.get();
                        if next {
                            runtime_menu_open.set(false);
                            tool_drawer_open.set(false);
                        }
                        quick_menu_open.set(next);
                    },
                ))
                .child(icon_btn(
                    icons::paperclip(),
                    28.0,
                    14.5,
                    theme.fg_secondary,
                    hover_bg,
                    None,
                    move || {
                        b_attach.send(BotSpaceCommand::PickComposerAttachments {
                            scope_key: sk_attach.clone(),
                        });
                    },
                ))
                .child(mic_control)
                .into_element()
        })
    };

    let build_runtime_chip_top = build_runtime_chip;
    let top_trailing_slot = {
        let bridge = bridge.clone();
        dynamic(move || {
            if !is_slim_memo.get() {
                return view().into_element();
            }
            let style = composer_style_memo.get();
            let theme = style.theme;
            let (rt_chip, runtime_status) =
                build_runtime_chip_top(&style, BOT_COMPOSER_SLIM_RUNTIME_CHIP_MAX_WIDTH);
            let dispatch = dispatch_btn_top.clone();
            let stop_fn = stop_btn_top.clone();
            let is_generating = is_generating_memo.get();
            let has_draft = has_draft_memo.get();
            let predicted = predicted_input_memo.get();
            let empty_draft = composer_text.with(|t| t.is_empty())
                && composer_composing_text.with(|c| c.is_empty());

            let mut row = view()
                .flex_shrink_0()
                .h(px(32.0))
                .flex_row()
                .items_center()
                .gap(px(4.0));

            if empty_draft && let Some(pred) = predicted {
                let pred_text = pred.text.clone();
                row = row.child(
                    button()
                        .on_press(move || {
                            composer_text.set(pred_text.clone());
                        })
                        .flex_shrink_0()
                        .px(px(6.0))
                        .py(px(2.5))
                        .rounded(px(6.0))
                        .bg(theme.surface_subtle)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text("Tab")
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        ),
                );
            }

            if let Some((status_txt, status_bg, status_fg)) = runtime_status {
                row = row.child(
                    view()
                        .flex_shrink_0()
                        .child(badge_pill(status_txt, status_bg, status_fg)),
                );
            }

            let b_send_top = bridge.clone();
            let sk_send_top = direct_scope_key_memo.get();
            let recording_here_top = snapshot.with(|snap| {
                !snap.speech_dictation_transcribing
                    && snap.speech_dictation_scope.as_deref() == Some(sk_send_top.as_str())
            });

            row.child(rt_chip)
                .child(render_composer_action_buttons(
                    theme,
                    is_generating,
                    has_draft || recording_here_top,
                    move || {
                        if recording_here_top {
                            b_send_top.send(BotSpaceCommand::StopBotDictation { auto_send: true });
                        } else {
                            let raw = composer_text.get_untracked();
                            dispatch(&raw, true);
                        }
                    },
                    move || {
                        stop_fn();
                    },
                ))
                .into_element()
        })
    };

    let bottom_toolbar_slot = {
        let bridge = bridge.clone();
        dynamic(move || {
            if is_slim_memo.get() {
                return view().into_element();
            }
            let style = composer_style_memo.get();
            let theme = style.theme;
            let menu_open = quick_menu_open.get();
            let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
            let (rt_chip, runtime_status) = build_runtime_chip(&style, 360.0);
            let dispatch = dispatch_btn_bottom.clone();
            let stop_fn = stop_btn_bottom.clone();
            let is_generating = is_generating_memo.get();
            let has_draft = has_draft_memo.get();
            let predicted = predicted_input_memo.get();
            let empty_draft = composer_text.with(|t| t.is_empty())
                && composer_composing_text.with(|c| c.is_empty());
            let b_attach = bridge.clone();
            let sk_attach = direct_scope_key_memo.get();

            let mut right_cluster = view()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(6.0));
            if empty_draft && let Some(pred) = predicted {
                let pred_text = pred.text.clone();
                right_cluster = right_cluster.child(
                    button()
                        .on_press(move || {
                            composer_text.set(pred_text.clone());
                        })
                        .flex_shrink_0()
                        .px(px(6.0))
                        .py(px(2.5))
                        .rounded(px(6.0))
                        .bg(theme.surface_subtle)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text("Tab")
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        ),
                );
            }
            if let Some((status_txt, status_bg, status_fg)) = runtime_status {
                right_cluster = right_cluster.child(
                    view()
                        .flex_shrink_0()
                        .child(badge_pill(status_txt, status_bg, status_fg)),
                );
            }
            let (speech_rec_scope, speech_transcribing, speech_elapsed_ms, speech_dl_pct, locale) =
                snapshot.with(|snap| {
                    (
                        snap.speech_dictation_scope.clone(),
                        snap.speech_dictation_transcribing,
                        snap.speech_dictation_elapsed_ms,
                        snap.speech_download_percent,
                        snap.locale,
                    )
                });
            let is_rec_here =
                !speech_transcribing && speech_rec_scope.as_deref() == Some(sk_attach.as_str());
            let is_transcribing_here =
                speech_transcribing && speech_rec_scope.as_deref() == Some(sk_attach.as_str());
            let b_send_bottom = bridge.clone();
            right_cluster = right_cluster
                .child(rt_chip)
                .child(render_composer_action_buttons(
                    theme,
                    is_generating,
                    has_draft || is_rec_here,
                    move || {
                        if is_rec_here {
                            b_send_bottom
                                .send(BotSpaceCommand::StopBotDictation { auto_send: true });
                        } else {
                            let raw = composer_text.get_untracked();
                            dispatch(&raw, true);
                        }
                    },
                    move || {
                        stop_fn();
                    },
                ));

            let b_mic = bridge.clone();
            let sk_mic = sk_attach.clone();
            let mic_control: AnyElement = if is_rec_here {
                let secs = speech_elapsed_ms / 1000;
                let timer = format!("{}:{:02}", secs / 60, secs % 60);
                button()
                    .on_press(move || {
                        b_mic.send(BotSpaceCommand::StopBotDictation { auto_send: false });
                    })
                    .h(px(30.0))
                    .px(px(9.0))
                    .rounded_full()
                    .bg(with_alpha(
                        theme.danger,
                        if theme.dark { 0.22 } else { 0.14 },
                    ))
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .child(
                        svg(icons::stop_square())
                            .size(px(11.0))
                            .text_color(theme.danger),
                    )
                    .child(
                        text(timer)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.danger),
                    )
                    .into_element()
            } else if is_transcribing_here {
                badge_pill(
                    locale.tr("Transcribing", "转写中", "轉寫中"),
                    theme.surface_subtle,
                    theme.fg_secondary,
                )
                .into_element()
            } else if let Some(pct) = speech_dl_pct {
                button()
                    .on_press(move || {
                        b_mic.send(BotSpaceCommand::OpenSpeechSettings);
                    })
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded_full()
                    .bg(theme.surface_subtle)
                    .cursor_pointer()
                    .child(
                        text(format!("{pct}%"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.primary),
                    )
                    .into_element()
            } else {
                icon_btn(
                    icons::mic(),
                    30.0,
                    15.0,
                    theme.fg_secondary,
                    hover_bg,
                    None,
                    move || {
                        b_mic.send(BotSpaceCommand::ToggleBotDictation {
                            scope_key: sk_mic.clone(),
                        });
                    },
                )
                .into_element()
            };

            view()
                .w_full()
                .min_w(px(0.0))
                .pt(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .child(icon_btn(
                            if menu_open {
                                icons::x_mark()
                            } else {
                                icons::plus()
                            },
                            30.0,
                            15.0,
                            if menu_open {
                                theme.fg
                            } else {
                                theme.fg_secondary
                            },
                            hover_bg,
                            if menu_open {
                                Some(theme.surface_active)
                            } else {
                                None
                            },
                            move || {
                                let next = !quick_menu_open.get();
                                if next {
                                    runtime_menu_open.set(false);
                                    tool_drawer_open.set(false);
                                }
                                quick_menu_open.set(next);
                            },
                        ))
                        .child(icon_btn(
                            icons::paperclip(),
                            30.0,
                            15.0,
                            theme.fg_secondary,
                            hover_bg,
                            None,
                            move || {
                                b_attach.send(BotSpaceCommand::PickComposerAttachments {
                                    scope_key: sk_attach.clone(),
                                });
                            },
                        ))
                        .child(mic_control),
                )
                .child(right_cluster)
                .into_element()
        })
    };

    let b_key_dismiss = bridge.clone();
    let b_inline_edit = bridge.clone();
    let composer_pill = view()
        .w_full()
        .min_w(px(0.0))
        .max_w(move || content_max_w_memo.get())
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            let changed = composer_geometry.with_untracked(|g| {
                let mut probe = *g;
                probe.record_surface_width(w)
            });
            if changed {
                composer_geometry.update(|g| {
                    g.record_surface_width(w);
                });
            }
        })
        .px(move || {
            if is_slim_memo.get() {
                px(BOT_COMPOSER_SLIM_HORIZONTAL_PADDING)
            } else {
                px(14.0)
            }
        })
        .pt(move || {
            if is_slim_memo.get() {
                px(7.0)
            } else {
                px(11.0)
            }
        })
        .pb(move || if is_slim_memo.get() { px(7.0) } else { px(9.0) })
        .rounded(move || {
            if is_slim_memo.get() {
                px(24.0)
            } else {
                px(20.0)
            }
        })
        .bg(move || theme_memo.get().input_bg)
        .border_1()
        .border_color(move || {
            let theme = theme_memo.get();
            if composer_focused.get() {
                theme.composer_focus_border
            } else {
                theme.composer_border
            }
        })
        .transition_all()
        .duration(140.0)
        .ease_out()
        .shadow_md()
        .flex_col()
        // [0]: Input row (`input()` permanently at [0, 1, 0]).
        .child(
            view()
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .style_with(move |s| {
                    if is_slim_memo.get() {
                        s.items_center()
                    } else {
                        s.items_start()
                    }
                })
                .gap(move || {
                    if is_slim_memo.get() {
                        px(BOT_COMPOSER_SLIM_ROW_GAP)
                    } else {
                        px(0.0)
                    }
                })
                // [0, 0]: Leading `+` & attachment button in Slim mode.
                .child(top_leading_slot)
                // [0, 1]: Permanently mounted `input()` + inline attachment overlay wrapper.
                .child(
                    view()
                        .relative()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        // [0, 1, 0]: Permanently mounted `input()` across Slim <-> Full transitions.
                        .child(
                            input()
                                .element_ref(&composer_input_ref)
                                .flex_1()
                                .min_w(px(0.0))
                                .min_h(move || {
                                    if is_slim_memo.get() {
                                        px(BOT_COMPOSER_SLIM_INPUT_MIN_HEIGHT)
                                    } else {
                                        px(BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT)
                                    }
                                })
                                .max_h(move || {
                                    if is_slim_memo.get() {
                                        px(BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT)
                                    } else {
                                        px(BOT_COMPOSER_FULL_INPUT_MAX_HEIGHT)
                                    }
                                })
                                .py(move || {
                                    if is_slim_memo.get() {
                                        px(BOT_COMPOSER_SLIM_INPUT_VERTICAL_PADDING)
                                    } else {
                                        px(BOT_COMPOSER_FULL_INPUT_VERTICAL_PADDING)
                                    }
                                })
                                .px(px(BOT_COMPOSER_INPUT_HORIZONTAL_PADDING))
                                .line_height(move || {
                                    if is_slim_memo.get() {
                                        LineHeight::Normal
                                    } else {
                                        LineHeight::Multiple(BOT_COMPOSER_FULL_LINE_HEIGHT_MULTIPLE)
                                    }
                                })
                                .multiline(true)
                                .on_layout(move |bounds: &Bounds<Points>| {
                                    let pad_y = if is_slim_memo.get_untracked() {
                                        BOT_COMPOSER_SLIM_INPUT_VERTICAL_PADDING
                                    } else {
                                        BOT_COMPOSER_FULL_INPUT_VERTICAL_PADDING
                                    };
                                    let content_w = (bounds.size.width.0
                                        - 2.0 * BOT_COMPOSER_INPUT_HORIZONTAL_PADDING)
                                        .max(0.0);
                                    let content_h = (bounds.size.height.0 - 2.0 * pad_y).max(0.0);
                                    let cur_vp = composer_input_viewport.get_untracked();
                                    if (cur_vp.0 - content_w).abs() > 0.5
                                        || (cur_vp.1 - content_h).abs() > 0.5
                                    {
                                        composer_input_viewport.set((content_w, content_h));
                                    }
                                    // Only measurements painted while the input is in Slim mode
                                    // (`min_h 32..max_h 34`) feed `slim_input_width`; Full mode
                                    // (`min_h 80`) is ignored so the probe never oscillates.
                                    let laid_out_as_slim = bounds.size.height.0 > 0.0
                                        && bounds.size.height.0
                                            <= BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT + 1.0;
                                    composer_input_laid_out_slim
                                        .with(|flag| flag.set(laid_out_as_slim));
                                    if !laid_out_as_slim {
                                        return;
                                    }
                                    let w = bounds.size.width.0;
                                    let changed = composer_geometry.with_untracked(|g| {
                                        let mut probe = *g;
                                        probe.record_slim_input_width(w)
                                    });
                                    if changed {
                                        composer_geometry.update(|g| {
                                            g.record_slim_input_width(w);
                                        });
                                    }
                                })
                                .on_content_size_change(move |size: &Size<Points>| {
                                    let laid_out_as_slim =
                                        composer_input_laid_out_slim.with(|flag| flag.get());
                                    let is_slim = is_slim_memo.get_untracked();
                                    let (font_weight, interface_font_family) = snapshot
                                        .with_untracked(|snap| {
                                            (
                                                snap.appearance.clamped_interface_font_weight(),
                                                snap.appearance.interface_font_family.clone(),
                                            )
                                        });
                                    let active_font_scale = font_scale();
                                    composer_text.with_untracked(|draft| {
                                        composer_composing_text.with_untracked(|composing| {
                                            composer_slim_line_height.with(|line_h| {
                                                bot_composer_handle_content_size_change(
                                                    *size,
                                                    laid_out_as_slim,
                                                    is_slim,
                                                    draft,
                                                    composing,
                                                    font_weight,
                                                    active_font_scale,
                                                    interface_font_family.as_deref(),
                                                    line_h,
                                                    composer_geometry,
                                                );
                                            });
                                        });
                                    });
                                })
                                .submit_behavior(move || {
                                    if command_enter_memo.get() {
                                        SubmitBehavior::Newline
                                    } else {
                                        SubmitBehavior::Submit
                                    }
                                })
                                .value(move || composer_text.get())
                                .placeholder(move || {
                                    if let Some(pred) = predicted_input_memo.get() {
                                        return pred.text;
                                    }
                                    let st = composer_style_memo.get();
                                    st.locale.tr_fmt(
                                        "Message {name}… (/ commands, @ mention)",
                                        "给 {name} 发消息…（/ 命令、@ 引用）",
                                        "傳訊息給 {name}…（/ 指令、@ 引用）",
                                        &[("name", st.bot_name)],
                                    )
                                })
                                .placeholder_color(move || theme_memo.get().fg_muted)
                                .caret_color(move || theme_memo.get().fg)
                                .text_size(px(BOT_COMPOSER_INPUT_FONT_SIZE))
                                .text_color(move || theme_memo.get().fg)
                                .on_focus(move || composer_focused.set(true))
                                .on_blur(move || {
                                    composer_focused.set(false);
                                    if composer_composing_text.with_untracked(|cur| !cur.is_empty())
                                    {
                                        composer_composing_text.set(String::new());
                                    }
                                })
                                .on_selection_change(move |sel: &Selection| {
                                    bot_composer_handle_selection_change(
                                        sel,
                                        composer_text,
                                        inline_attachments,
                                        composer_caret_utf16,
                                        composer_last_selection,
                                        composer_overlay_selection,
                                        composer_input_ref,
                                    );
                                })
                                .on_composition_change(move |ev: &Composition| {
                                    let next = if ev.composing { ev.text.as_str() } else { "" };
                                    if composer_composing_text
                                        .with_untracked(|cur| cur.as_str() != next)
                                    {
                                        composer_composing_text.set(next.to_string());
                                    }
                                })
                                .on_change(move |v: &str| {
                                    composer_history.with(|h| h.reset_cursor());
                                    popover_selected_idx.set(0);
                                    popover_dismissed_text.set(None);
                                    let prev = composer_text.get_untracked();
                                    let scope_key = direct_scope_key_memo.get_untracked();
                                    bot_composer_apply_inline_text_edit(
                                        &scope_key,
                                        &prev,
                                        v,
                                        snapshot,
                                        composer_text,
                                        inline_attachments,
                                        inline_bindings_version,
                                        composer_caret_utf16,
                                        composer_last_selection,
                                        composer_overlay_selection,
                                        composer_input_ref,
                                        &b_inline_edit,
                                    );
                                })
                                .on_key_press(move |key: &str| {
                                    if key == "Escape" {
                                        if runtime_menu_open.get_untracked()
                                            || quick_menu_open.get_untracked()
                                        {
                                            runtime_menu_open.set(false);
                                            quick_menu_open.set(false);
                                            return;
                                        }
                                        if active_popover_memo.get_untracked().is_some() {
                                            popover_dismissed_text
                                                .set(Some(composer_text.get_untracked()));
                                            return;
                                        }
                                        if expanded_needs_you_more.with_untracked(Option::is_some) {
                                            expanded_needs_you_more.set(None);
                                            return;
                                        }
                                        if tool_drawer_open.get_untracked()
                                            && !history_menu_open.get_untracked()
                                            && bubble_context_menu.with_untracked(|m| m.is_none())
                                            && !renaming_topic.get_untracked()
                                        {
                                            tool_drawer_open.set(false);
                                            return;
                                        }
                                        if composer_text.with_untracked(|t| t.is_empty())
                                            && composer_composing_text
                                                .with_untracked(|c| c.is_empty())
                                            && let Some(pred) = predicted_input_memo.get_untracked()
                                        {
                                            b_key_dismiss.send(
                                                BotSpaceCommand::DismissPredictedInput(
                                                    pred.item_id,
                                                ),
                                            );
                                            return;
                                        }
                                        if is_generating_memo.get_untracked() {
                                            stop_key_escape();
                                        }
                                    }
                                })
                                .on_submit(move |v: &str| {
                                    if confirm_sub() {
                                        return;
                                    }
                                    dispatch_sub(v, true);
                                }),
                        )
                        // [0, 1, 1]: Inline attachment pills overlay (transparent to input clicks).
                        .child(inline_attachments_overlay_slot),
                )
                .child(top_trailing_slot),
        )
        .child(bottom_toolbar_slot);

    let active_topic_archived_memo = computed(move || {
        header_memo
            .get()
            .is_some_and(|h| h.active_topic_is_archived)
    });
    let archived_topic_banner = {
        let bridge_restore = bridge.clone();
        when(
            move || active_topic_archived_memo.get(),
            move || {
                let b_restore = bridge_restore.clone();
                dynamic(move || {
                    let Some(hdr) = header_memo.get() else {
                        return view().into_element();
                    };
                    let theme = hdr.theme;
                    let content_max_w = content_max_w_memo.get();
                    let mut bar = view()
                        .w_full()
                        .max_w(content_max_w)
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(16.0))
                        .bg(theme.surface_card)
                        .border_1()
                        .border_color(with_alpha(theme.warning, 0.32))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    svg(icons::archive())
                                        .size(px(14.0))
                                        .text_color(theme.warning),
                                )
                                .child(
                                    text(hdr.locale.tr(
                                        "This topic is archived (read-only). Restore it to continue chatting.",
                                        "该话题已归档（只读）。恢复后即可继续对话。",
                                        "該話題已封存（唯讀）。恢復後即可繼續對話。",
                                    ))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(12.0))
                                    .text_color(theme.fg_secondary),
                                ),
                        );
                    if let Some(sid) = hdr.active_session_id.clone() {
                        let b = b_restore.clone();
                        let bid = hdr.bot_id.clone();
                        bar = bar.child(pill_button(
                            hdr.locale.tr("Restore topic", "恢复话题", "恢復話題"),
                            Some(icons::undo_ccw()),
                            with_alpha(theme.primary, 0.14),
                            theme.surface_hover,
                            theme.primary,
                            None,
                            move || {
                                b.send(BotSpaceCommand::ArchiveDirectTopic {
                                    bot_id: bid.clone(),
                                    session_id: sid.clone(),
                                    archived: false,
                                });
                            },
                        ));
                    }
                    bar.into_element()
                })
            },
        )
    };

    let composer = view()
        .w_full()
        .items_center()
        .px(px(24.0))
        .pb(px(18.0))
        .pt(px(6.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            let h = bounds.size.height.0;
            if h > 1.0 && (composer_height.get_untracked() - h).abs() > 0.5 {
                composer_height.set(h);
            }
        })
        .child(composer_top)
        .child(composer_queue_tray)
        .child(composer_reply_quote)
        .child(archived_topic_banner)
        .child(
            view()
                .w_full()
                .items_center()
                .style_with(move |s| {
                    if active_topic_archived_memo.get() {
                        s.h(px(0.0))
                            .overflow_hidden()
                            .opacity(0.0)
                            .pointer_events(PointerEvents::None)
                    } else {
                        s
                    }
                })
                .child(composer_pill),
        );

    // Tab-accept binding active ONLY while predicted input placeholder is shown and input is focused.
    let predicted_tab_binding = when(
        move || predicted_active_memo.get() && active_popover_memo.get().is_none(),
        move || {
            on_key_with(
                "tab",
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    over_focused: nsh_core::keymap::OverFocused::Always,
                    ..Default::default()
                },
                move |_| {
                    if let Some(pred) = predicted_input_memo.get_untracked() {
                        composer_text.set(pred.text);
                    }
                },
            );
            view()
        },
    );

    // 5. Floating overlay layer for the Agent/Provider/Model picker, quick-action menu,
    //    and interactive `@` mention / `/` slash command popovers.
    //    Mounted as an absolute layer over the stage root so opening any popover never
    //    resizes the conversation scroll viewport or pushes messages upward.
    let composer_overlay = {
        let bot_id = bot_id.clone();
        let bridge = bridge.clone();
        let exec_slash = execute_direct_slash.clone();
        let confirm_tab = confirm_active_popover;
        when(
            move || {
                runtime_menu_open.get()
                    || quick_menu_open.get()
                    || active_popover_memo.get().is_some()
            },
            move || {
                let bot_id = bot_id.clone();
                let bridge = bridge.clone();
                let exec_slash = exec_slash.clone();
                let confirm_tab_inner = confirm_tab.clone();

                on_key_with(
                    "escape",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        over_focused: nsh_core::keymap::OverFocused::Always,
                        ..Default::default()
                    },
                    move |_| {
                        if runtime_menu_open.get_untracked() || quick_menu_open.get_untracked() {
                            runtime_menu_open.set(false);
                            quick_menu_open.set(false);
                        } else if active_popover_memo.get_untracked().is_some() {
                            popover_dismissed_text.set(Some(composer_text.get_untracked()));
                        }
                    },
                );

                let bid_nav_up = bot_id.clone();
                let bid_nav_dn = bot_id.clone();
                let popover_keys = when(
                    move || {
                        !runtime_menu_open.get()
                            && !quick_menu_open.get()
                            && active_popover_memo.get().is_some()
                    },
                    move || {
                        let bid_up = bid_nav_up.clone();
                        let bid_dn = bid_nav_dn.clone();
                        let confirm_fn = confirm_tab_inner.clone();
                        on_key_with(
                            "up",
                            KeyOptions {
                                when: nsh_core::keymap::When::Always,
                                over_focused: nsh_core::keymap::OverFocused::Always,
                                repeat: true,
                                ..Default::default()
                            },
                            move |_| {
                                let Some(mode) = active_popover_memo.get_untracked() else {
                                    return;
                                };
                                let generating = is_generating_memo.get_untracked();
                                let len = snapshot.with_untracked(|snap| match &mode {
                                    ComposerPopoverMode::Mention { query, .. } => {
                                        filter_mention_candidates(snap, None, query).len()
                                    }
                                    ComposerPopoverMode::Slash { query } => {
                                        let paused = snap
                                            .statuses
                                            .iter()
                                            .find(|s| s.bot.id == bid_up)
                                            .is_some_and(|s| s.bot.paused);
                                        let slash_busy =
                                            is_direct_slash_busy(snap, &bid_up, generating);
                                        filter_slash_commands(
                                            true,
                                            paused,
                                            slash_busy,
                                            query,
                                            snap.locale,
                                        )
                                        .len()
                                    }
                                });
                                if len > 0 {
                                    let cur = popover_selected_idx.get_untracked();
                                    popover_selected_idx.set(if cur == 0 {
                                        len - 1
                                    } else {
                                        cur - 1
                                    });
                                }
                            },
                        );
                        on_key_with(
                            "down",
                            KeyOptions {
                                when: nsh_core::keymap::When::Always,
                                over_focused: nsh_core::keymap::OverFocused::Always,
                                repeat: true,
                                ..Default::default()
                            },
                            move |_| {
                                let Some(mode) = active_popover_memo.get_untracked() else {
                                    return;
                                };
                                let generating = is_generating_memo.get_untracked();
                                let len = snapshot.with_untracked(|snap| match &mode {
                                    ComposerPopoverMode::Mention { query, .. } => {
                                        filter_mention_candidates(snap, None, query).len()
                                    }
                                    ComposerPopoverMode::Slash { query } => {
                                        let paused = snap
                                            .statuses
                                            .iter()
                                            .find(|s| s.bot.id == bid_dn)
                                            .is_some_and(|s| s.bot.paused);
                                        let slash_busy =
                                            is_direct_slash_busy(snap, &bid_dn, generating);
                                        filter_slash_commands(
                                            true,
                                            paused,
                                            slash_busy,
                                            query,
                                            snap.locale,
                                        )
                                        .len()
                                    }
                                });
                                if len > 0 {
                                    let cur = popover_selected_idx.get_untracked();
                                    popover_selected_idx.set((cur + 1) % len);
                                }
                            },
                        );
                        on_key_with(
                            "tab",
                            KeyOptions {
                                when: nsh_core::keymap::When::Always,
                                over_focused: nsh_core::keymap::OverFocused::Always,
                                ..Default::default()
                            },
                            move |_| {
                                confirm_fn();
                            },
                        );
                        view()
                    },
                );

                let is_modal_menu = runtime_menu_open.get() || quick_menu_open.get();
                let mut container = view()
                    .absolute()
                    .inset(px(0.0))
                    .z_index(20)
                    .flex_col()
                    .justify_end()
                    .items_center()
                    .pt(px(12.0))
                    .px(px(24.0))
                    .pb(move || px(composer_height.get() + 4.0))
                    .child(popover_keys);

                if is_modal_menu {
                    container = container.on_press(move || {
                        runtime_menu_open.set(false);
                        quick_menu_open.set(false);
                    });
                } else {
                    container = container.pointer_events(PointerEvents::None);
                }

                container.child(dynamic(move || {
                    let snap = snapshot.get();
                    let theme = SpaceTheme::from_snapshot(&snap);
                    let Some(status) = snap.statuses.iter().find(|s| s.bot.id == bot_id) else {
                        return view().into_element();
                    };
                    let locale = snap.locale;
                    let content_max_w = content_max_w_length(&snap.appearance);
                    let bot = &status.bot;
                    let rt_open = runtime_menu_open.get();
                    let menu_open = quick_menu_open.get();

                    if rt_open {
                        let effective_runtime = resolve_effective_selection(
                            snap.runtime_catalog.as_ref(),
                            snap.active_bot_runtime
                                .as_ref()
                                .or(bot.default_runtime.as_ref()),
                        );
                        let b_set_rt = bridge.clone();
                        let bid_set_rt = bot.id.clone();
                        let b_fav_rt = bridge.clone();
                        let b_cfg_rt = bridge.clone();
                        let b_ref_rt = bridge.clone();
                        let scope_key = format!("chat:{}", bot.id.as_str());

                        return view()
                            .w_full()
                            .max_w(content_max_w)
                            .flex_row()
                            .justify_end()
                            .child(render_runtime_popover_card(
                                snap.runtime_catalog.as_ref(),
                                effective_runtime.as_ref(),
                                &snap.saved_runtime_selections_by_agent,
                                &snap.runtime_agent_icons,
                                &snap.runtime_model_icons,
                                &snap.runtime_source_icons,
                                &snap.favorite_runtime_models,
                                &scope_key,
                                locale,
                                theme,
                                runtime_picker,
                                move |selection| {
                                    b_set_rt.send(BotSpaceCommand::SetBotRuntime {
                                        bot_id: bid_set_rt.clone(),
                                        selection,
                                    });
                                },
                                move |agent_id, auth_source, model_key| {
                                    b_fav_rt.send(BotSpaceCommand::ToggleRuntimeModelFavorite {
                                        agent_id,
                                        auth_source,
                                        model_key,
                                    });
                                },
                                move |agent_id| {
                                    b_cfg_rt
                                        .send(BotSpaceCommand::OpenAgentAuthManagement(agent_id));
                                },
                                move || {
                                    b_ref_rt.send(BotSpaceCommand::RefreshRuntimeCatalog);
                                },
                                move || {
                                    runtime_menu_open.set(false);
                                },
                            ))
                            .into_element();
                    }

                    if menu_open {
                        let routine_seed = locale
                            .tr(
                                "Create a routine: every morning at 9:00, ",
                                "帮我创建一个例行任务：每天早上 9:00 ",
                                "幫我建立一個例行任務：每天早上 9:00 ",
                            )
                            .to_string();
                        let delegate_seed = locale
                            .tr(
                                "Create a specialist Bot responsible for ",
                                "帮我创建一个专属协作 Bot，专门负责 ",
                                "幫我建立一個專屬協作 Bot，專門負責 ",
                            )
                            .to_string();
                        let b_attach = bridge.clone();
                        let sk_attach = direct_scope_key_memo.get();
                        let b_fresh = bridge.clone();
                        let bid_fresh = bot.id.clone();

                        return view()
                            .w_full()
                            .max_w(content_max_w)
                            .flex_row()
                            .justify_start()
                            .child(
                                view()
                                    .w(px(300.0))
                                    .p(px(6.0))
                                    .rounded(px(16.0))
                                    .bg(theme.surface_elevated)
                                    .shadow_xl()
                                    .gap(px(2.0))
                                    .on_press(|| {})
                                    .child(render_quick_action_row(
                                        icons::paperclip(),
                                        locale.tr(
                                            "Attach file or image",
                                            "添加附件或图片",
                                            "新增附件或圖片",
                                        ),
                                        locale.tr(
                                            "Pick local files, or paste / drag into chat",
                                            "选择本地文件，也支持粘贴图片或直接拖入",
                                            "選擇本機檔案，也支援貼上圖片或直接拖入",
                                        ),
                                        theme.fg_secondary,
                                        theme,
                                        move || {
                                            quick_menu_open.set(false);
                                            b_attach.send(
                                                BotSpaceCommand::PickComposerAttachments {
                                                    scope_key: sk_attach.clone(),
                                                },
                                            );
                                        },
                                    ))
                                    .child(render_quick_action_row(
                                        icons::clock(),
                                        locale.tr(
                                            "New routine prompt",
                                            "创建例行任务",
                                            "建立例行任務",
                                        ),
                                        locale.tr(
                                            "Schedule a recurring check-in in chat",
                                            "用自然语言设定定时巡检或早报",
                                            "用自然語言設定定時巡檢或早報",
                                        ),
                                        theme.fg_secondary,
                                        theme,
                                        move || {
                                            composer_text.set(routine_seed.clone());
                                            quick_menu_open.set(false);
                                        },
                                    ))
                                    .child(render_quick_action_row(
                                        icons::sparkles(),
                                        locale.tr(
                                            "Spawn specialist Bot",
                                            "创建协作 Bot",
                                            "建立協作 Bot",
                                        ),
                                        locale.tr(
                                            "Ask this Bot to spin up a teammate",
                                            "让当前 Bot 帮你孵化一位专职队友",
                                            "讓目前 Bot 幫你孵化一位專職隊友",
                                        ),
                                        theme.fg_secondary,
                                        theme,
                                        move || {
                                            composer_text.set(delegate_seed.clone());
                                            quick_menu_open.set(false);
                                        },
                                    ))
                                    .child(render_quick_action_row(
                                        icons::book_open(),
                                        locale.tr("Memory & DREAM", "记忆与蒸馏", "記憶與蒸餾"),
                                        locale.tr(
                                            "Inspect MEMORY.md, SOUL.md & topic notes",
                                            "查看长期记忆、人格文档与主题笔记",
                                            "查看長期記憶、人格文件與主題筆記",
                                        ),
                                        theme.fg_secondary,
                                        theme,
                                        move || {
                                            inspector_tab.set(1);
                                            inspector_open.set(true);
                                            quick_menu_open.set(false);
                                        },
                                    ))
                                    .child(render_quick_action_row(
                                        icons::laptop(),
                                        locale.tr(
                                            "Computer & workspace",
                                            "电脑与工作区",
                                            "電腦與工作區",
                                        ),
                                        locale.tr(
                                            "Browse home files & project permissions",
                                            "浏览工作区文件与代码仓库授权",
                                            "瀏覽工作區檔案與程式碼倉庫授權",
                                        ),
                                        theme.fg_secondary,
                                        theme,
                                        move || {
                                            inspector_tab.set(2);
                                            inspector_open.set(true);
                                            quick_menu_open.set(false);
                                        },
                                    ))
                                    .child(
                                        view()
                                            .w_full()
                                            .h(px(1.0))
                                            .my(px(3.0))
                                            .bg(theme.border_subtle),
                                    )
                                    .child(render_quick_action_row(
                                        icons::message_plus(),
                                        locale.tr("New topic", "新建话题", "新建話題"),
                                        locale.tr(
                                            "Open a parallel thread while keeping main chat intact",
                                            "开启并行子话题，不影响主话题上下文",
                                            "開啟並行子話題，不影響主話題上下文",
                                        ),
                                        theme.fg_secondary,
                                        theme,
                                        move || {
                                            quick_menu_open.set(false);
                                            reply_quote.set(None);
                                            reply_quote_item.set(None);
                                            pending_outgoing.update(PendingOutgoingState::clear);
                                            b_fresh.send(BotSpaceCommand::CreateDirectTopic {
                                                bot_id: bid_fresh.clone(),
                                                title: None,
                                            });
                                        },
                                    )),
                            )
                            .into_element();
                    }

                    if let Some(mode) = active_popover_memo.get() {
                        let sel_idx = popover_selected_idx.get();
                        match mode {
                            ComposerPopoverMode::Mention {
                                trigger_start,
                                query,
                            } => {
                                let cands = filter_mention_candidates(&snap, None, &query);
                                if !cands.is_empty() {
                                    let clamped = sel_idx.min(cands.len().saturating_sub(1));
                                    return view()
                                        .w_full()
                                        .pointer_events(PointerEvents::Auto)
                                        .items_center()
                                        .child(render_mention_popover_card(
                                            &cands,
                                            clamped,
                                            content_max_w,
                                            locale,
                                            theme,
                                            move |cand: BotMentionCandidate| {
                                                let cur = composer_text.get_untracked();
                                                let next = apply_mention_insertion(
                                                    &cur,
                                                    trigger_start,
                                                    &cand,
                                                );
                                                composer_text.set(next);
                                                popover_selected_idx.set(0);
                                                popover_dismissed_text.set(None);
                                            },
                                        ))
                                        .into_element();
                                }
                            }
                            ComposerPopoverMode::Slash { query } => {
                                let generating = is_generating_memo.get();
                                let slash_busy = is_direct_slash_busy(&snap, &bot.id, generating);
                                let items = filter_slash_commands(
                                    true, bot.paused, slash_busy, &query, locale,
                                );
                                if !items.is_empty() {
                                    let clamped = sel_idx.min(items.len().saturating_sub(1));
                                    let exec_fn = exec_slash.clone();
                                    return view()
                                        .w_full()
                                        .pointer_events(PointerEvents::Auto)
                                        .items_center()
                                        .child(render_slash_popover_card(
                                            &items,
                                            clamped,
                                            content_max_w,
                                            locale,
                                            theme,
                                            move |kind: BotSlashCommandKind| {
                                                exec_fn(kind);
                                            },
                                        ))
                                        .into_element();
                                }
                            }
                        }
                    }

                    view().into_element()
                }))
            },
        )
    };

    view()
        .relative()
        .overflow_hidden()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(move || theme_memo.get().canvas_bg)
        .child(
            scroll()
                .element_ref(&scroll_ref)
                .on_scroll(|_: &ScrollEvent| {})
                .w_full()
                .min_w(px(0.0))
                .flex_1()
                .min_h(px(0.0))
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .items_center()
                        .pb(move || {
                            px(DIRECT_STREAM_BOTTOM_PADDING_PX + needs_you_tray_height.get())
                        })
                        .child(direct_banners_view)
                        .child(stream_view)
                        .child(direct_offers_view),
                ),
        )
        .child(dynamic(move || render_top_fade_glass(theme_memo.get())))
        .child(floating_capsule)
        .child(top_left_topic_bar)
        .child(top_right_controls)
        .child(composer)
        .child(predicted_tab_binding)
        .child(direct_needs_you_tray_overlay)
        .child(activity_pill_overlay)
        .child(composer_overlay)
        .child(history_popover_overlay)
}

fn same_room_sender(a: &BotRoomMessage, b: &BotRoomMessage) -> bool {
    match (a.sender_kind, b.sender_kind) {
        (BotRoomSenderKind::User, BotRoomSenderKind::User) => true,
        (BotRoomSenderKind::Bot, BotRoomSenderKind::Bot) => {
            a.sender_bot_id == b.sender_bot_id && a.sender_instance_id == b.sender_instance_id
        }
        _ => false,
    }
}

#[derive(Clone, PartialEq)]
struct RoomHeaderMemo {
    title: String,
    members: Vec<(BotAvatar, BotExpressionState)>,
    any_active: bool,
    theme: SpaceTheme,
}

/// Renders the Multi-Bot Group Room IM conversation stage with a persistent
/// `scroll()` container and composer `input()` across snapshot updates.
#[allow(clippy::too_many_arguments)]
pub fn render_room_chat_stage(
    room_id: String,
    snapshot: Signal<BotSpaceSnapshot>,
    theme_memo: Memo<SpaceTheme>,
    bridge: Arc<BotSpaceBridge>,
    composer_text: Signal<String>,
    reply_quote: Signal<Option<(String, String)>>,
    bubble_context_menu: Signal<Option<BubbleContextMenuState>>,
    inspector_open: Signal<bool>,
    _inspector_tab: Signal<usize>,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let scroll_ref = element_ref();
    let auto_scroll = bind_chat_autoscroll(scroll_ref);
    let pending_outgoing = signal(PendingOutgoingState::default());
    let hovered_msg_key = signal(Option::<String>::None);
    let bubble_selections = stored(HashMap::<String, String>::new());
    let composer_focused = signal(false);
    let composer_height = signal(72.0f32);
    let composer_geometry = signal(BotComposerGeometry::default());
    let composer_input_laid_out_slim = stored(std::cell::Cell::new(false));
    let composer_slim_line_height = stored(std::cell::Cell::new(Option::<(f32, f32)>::None));
    let composer_composing_text = signal(String::new());
    let composer_history = stored(ComposerHistoryState::default());
    let inline_attachments = stored(BotComposerInlineAttachmentState::default());
    let inline_bindings_version = signal(0u64);
    let composer_caret_utf16 = stored(std::cell::Cell::new(0u32));
    let composer_last_selection = stored(std::cell::Cell::new((0u32, 0u32)));
    let composer_overlay_selection = signal((0u32, 0u32));
    let composer_input_scroll_y = signal(0.0f32);
    let composer_input_viewport = signal((0.0f32, 0.0f32));
    let composer_input_ref = element_ref();
    watch_scroll(
        move || composer_input_ref.node(),
        move |ev: &ScrollEvent| {
            let next_y = ev.offset.y.0;
            let next_vp = (ev.size.width.0, ev.size.height.0);
            if (composer_input_scroll_y.get_untracked() - next_y).abs() > 0.25 {
                composer_input_scroll_y.set(next_y);
            }
            let cur_vp = composer_input_viewport.get_untracked();
            if (cur_vp.0 - next_vp.0).abs() > 0.25 || (cur_vp.1 - next_vp.1).abs() > 0.25 {
                composer_input_viewport.set(next_vp);
            }
        },
    );
    let popover_selected_idx = signal(0usize);
    let popover_dismissed_text = signal(Option::<String>::None);
    let room_scope_key = BotSpaceSnapshot::room_scope_key(&room_id);

    // Reconcile optimistic user messages and awaiting-reply indicator as snapshots arrive.
    {
        let room_id = room_id.clone();
        let scope_key = room_scope_key.clone();
        let bridge = bridge.clone();
        effect(move || {
            let snap = snapshot.get();
            let Some(room) = snap.rooms.iter().find(|r| r.id == room_id) else {
                return;
            };
            let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
                snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
            let working_count = room
                .member_bot_ids
                .iter()
                .filter_map(|id| status_by_id.get(id))
                .filter(|s| {
                    matches!(s.expression, BotExpressionState::Working)
                        || !s.active_workers.is_empty()
                })
                .count();
            let has_active_streaming = snap
                .room_streaming_replies
                .iter()
                .any(|r| r.room_id == room.id);
            let is_sending_room = snap.is_sending_room(&room_id);
            let (persisted_user_count, persisted_reply_count, latest_user_routed_empty) =
                room_message_counts(&snap.room_messages);
            let changed = pending_outgoing.with_untracked(|cur| {
                let mut probe = cur.clone();
                probe
                    .reconcile_room(
                        persisted_user_count,
                        persisted_reply_count,
                        latest_user_routed_empty,
                        has_active_streaming,
                        working_count,
                        is_sending_room,
                        snap.action_error.as_deref(),
                        snap.action_error_revision,
                    )
                    .changed
            });
            if changed {
                let mut rejected_messages = Vec::new();
                pending_outgoing.update(|state| {
                    rejected_messages = state
                        .reconcile_room(
                            persisted_user_count,
                            persisted_reply_count,
                            latest_user_routed_empty,
                            has_active_streaming,
                            working_count,
                            is_sending_room,
                            snap.action_error.as_deref(),
                            snap.action_error_revision,
                        )
                        .rejected_messages;
                });
                if !rejected_messages.is_empty() {
                    restore_rejected_bot_messages_to_composer(
                        &scope_key,
                        rejected_messages,
                        snap.staged_attachments_for(&scope_key).is_empty(),
                        composer_text,
                        inline_attachments,
                        composer_caret_utf16,
                        composer_input_ref,
                        &bridge,
                    );
                }
            }
        });
    }

    let stop_room: Rc<dyn Fn()> = {
        let room_id = room_id.clone();
        let bridge = bridge.clone();
        Rc::new(move || {
            pending_outgoing.update(|state| {
                state.awaiting_reply = false;
            });
            bridge.send(BotSpaceCommand::StopRoom(room_id.clone()));
        })
    };

    let dispatch_room_send: Rc<dyn Fn(&str)> = {
        let room_id = room_id.clone();
        let scope_key = room_scope_key.clone();
        let bridge = bridge.clone();
        let auto_scroll = auto_scroll.clone();
        let stop_fn = stop_room.clone();
        Rc::new(move |raw_text: &str| {
            let raw_trimmed = raw_text.trim();
            let staged_attachments =
                snapshot.with_untracked(|snap| snap.staged_attachments_for(&scope_key).to_vec());
            if raw_trimmed.is_empty() && staged_attachments.is_empty() {
                return;
            }
            if staged_attachments.is_empty() && raw_trimmed == "/stop" {
                inline_attachments.with(BotComposerInlineAttachmentState::clear);
                composer_caret_utf16.with(|c| c.set(0));
                composer_text.set(String::new());
                popover_dismissed_text.set(None);
                popover_selected_idx.set(0);
                stop_fn();
                return;
            }
            if staged_attachments.is_empty() && raw_trimmed.eq_ignore_ascii_case("/reset") {
                let locale = snapshot.with_untracked(|snap| snap.locale);
                let message = room_reset_unsupported_error_message(locale).to_string();
                inline_attachments.with(BotComposerInlineAttachmentState::clear);
                composer_caret_utf16.with(|c| c.set(0));
                composer_text.set(String::new());
                popover_dismissed_text.set(None);
                popover_selected_idx.set(0);
                pending_outgoing.update(|state| {
                    state.suppress_action_error(message.clone());
                });
                bridge.send(BotSpaceCommand::ShowActionError { message });
                return;
            }
            let (clean_text, mut attachments) = inline_attachments
                .with(|state| state.resolve_submission(raw_text, &staged_attachments));
            let trimmed = clean_text.trim();
            if trimmed.is_empty() && attachments.is_empty() {
                return;
            }
            let active_quote = if !trimmed.is_empty() || !attachments.is_empty() {
                reply_quote.get_untracked()
            } else {
                None
            };
            let full_text =
                compose_with_quote_and_attachments(&clean_text, active_quote, &mut attachments);
            let (
                persisted_user_count,
                persisted_reply_count,
                action_error,
                action_error_revision,
                is_generating,
            ) = snapshot.with_untracked(|snap| {
                let (u, r, _) = room_message_counts(&snap.room_messages);
                let busy = snap.is_room_generating(&room_id)
                    || pending_outgoing.with_untracked(|p| p.awaiting_reply);
                (
                    u,
                    r,
                    snap.action_error.clone(),
                    snap.action_error_revision,
                    busy,
                )
            });
            if !trimmed.is_empty() {
                composer_history.with(|h| h.record(trimmed));
            }
            composer_caret_utf16.with(|c| c.set(0));
            composer_text.set(String::new());
            reply_quote.set(None);
            popover_dismissed_text.set(None);
            popover_selected_idx.set(0);

            if is_generating {
                bridge.send(BotSpaceCommand::EnqueueComposerMessage {
                    scope_key: scope_key.clone(),
                    text: full_text,
                    attachments,
                });
                return;
            }

            if !full_text.trim().is_empty() || !attachments.is_empty() {
                pending_outgoing.update(|state| {
                    state.record_send(
                        full_text.clone(),
                        attachments.clone(),
                        persisted_user_count,
                        persisted_reply_count,
                        action_error.as_deref(),
                        action_error_revision,
                    );
                });
            }
            auto_scroll.scroll_to_end_on_send();
            bridge.send(BotSpaceCommand::SendRoomMessage {
                room_id: room_id.clone(),
                text: full_text,
                attachments,
            });
        })
    };

    // Floating standalone group avatar above a compact room-name capsule pill.
    // The outer animated wrapper stays permanently mounted so opening or closing
    // the right inspector animates smoothly even during streaming.
    let header_memo = {
        let room_id = room_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            snapshot.with(|snap| {
                let room = snap.rooms.iter().find(|r| r.id == room_id)?;
                let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
                    snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
                let streaming_bot_ids: Vec<&BotId> = snap
                    .room_streaming_replies
                    .iter()
                    .filter(|r| r.room_id == room.id)
                    .map(|r| &r.bot_id)
                    .collect();
                let members: Vec<(BotAvatar, BotExpressionState)> = room
                    .member_bot_ids
                    .iter()
                    .filter_map(|id| status_by_id.get(id))
                    .take(3)
                    .map(|s| {
                        let expr = if streaming_bot_ids.contains(&&s.bot.id) {
                            BotExpressionState::Working
                        } else {
                            s.expression
                        };
                        (s.bot.avatar.clone(), expr)
                    })
                    .collect();
                let working_count = room
                    .member_bot_ids
                    .iter()
                    .filter_map(|id| status_by_id.get(id))
                    .filter(|s| {
                        matches!(s.expression, BotExpressionState::Working)
                            || !s.active_workers.is_empty()
                    })
                    .count();
                let has_streaming = !streaming_bot_ids.is_empty();
                Some(RoomHeaderMemo {
                    title: room.title.clone(),
                    members,
                    any_active: working_count > 0
                        || has_streaming
                        || snap.is_sending_room(&room_id),
                    theme,
                })
            })
        })
    };

    let floating_capsule = view()
        .absolute()
        .top(px(8.0))
        .left(px(0.0))
        .right(px(0.0))
        .z_index(2)
        .flex_row()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .opacity(move || {
            if inspector_open.get() {
                0.0_f32
            } else {
                1.0_f32
            }
        })
        .scale(move || {
            if inspector_open.get() {
                0.88_f32
            } else {
                1.0_f32
            }
        })
        .translate_y(move || {
            if inspector_open.get() {
                px(-10.0)
            } else {
                px(0.0)
            }
        })
        .transition_all()
        .duration(180.0)
        .ease_out()
        .child(dynamic(move || {
            let Some(hdr) = header_memo.get() else {
                return view().into_element();
            };
            let theme = hdr.theme;
            let any_active = hdr.any_active;
            button()
                .on_press(move || {
                    if !inspector_open.get() {
                        inspector_open.set(true);
                    }
                })
                .pointer_events(move || {
                    if inspector_open.get() {
                        PointerEvents::None
                    } else {
                        PointerEvents::Auto
                    }
                })
                .flex_col()
                .items_center()
                .cursor_pointer()
                .transition_all()
                .duration(150.0)
                .ease_out()
                .hover(|s| s.scale(1.035))
                .active(|s| s.scale(0.96))
                .child(bot_group_avatar(
                    &hdr.members,
                    64.0,
                    theme.canvas_bg,
                    theme.dark,
                ))
                .child(
                    view()
                        .mt(px(-7.0))
                        .z_index(1)
                        .h(px(26.0))
                        .max_w(px(260.0))
                        .px(px(13.0))
                        .rounded_full()
                        .bg(with_alpha(theme.surface_elevated, 0.96))
                        .shadow_md()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .child(
                            text(hdr.title)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(when(
                            move || any_active,
                            move || {
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(theme.primary)
                                    .animate_pulse()
                            },
                        )),
                )
                .into_element()
        }));

    // Room message stream with consecutive sender grouping, optimistic user
    // bubbles, live streaming replies, and immediate 3-dot generating bubble.
    // Isolated behind a fine-grained PartialEq memo so updates to unrelated Bots,
    // other rooms, or direct timelines never rebuild this room's message stream.
    let room_stream_memo_sig = {
        let room_id = room_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            let pending = pending_outgoing.get();
            snapshot.with(|snap| room_stream_memo(snap, &room_id, &pending, theme))
        })
    };
    let stream_view = {
        let bridge = bridge.clone();
        dynamic(move || {
            let Some(memo) = room_stream_memo_sig.get() else {
                return view().into_element();
            };

            let theme = memo.theme;
            let locale = memo.locale;
            let content_max_w = content_max_w_length(&memo.appearance);
            let bot_max_w = bot_bubble_max_w_length(&memo.appearance);
            let user_max_w = user_bubble_max_w_length(&memo.appearance);

            let mut stream = view()
                .w_full()
                .min_w(px(0.0))
                .max_w(content_max_w)
                .px(px(24.0))
                .pt(px(104.0))
                .pb(px(18.0));

            let mut last_ts: Option<i64> = None;
            let total_msgs = memo.messages.len();
            let optimistic_len = memo.optimistic_messages.len();
            for idx in 0..total_msgs {
                let msg = &memo.messages[idx];
                let show_time = match last_ts {
                    None => msg.sender_kind != BotRoomSenderKind::System,
                    Some(prev) => msg.created_at_ms.saturating_sub(prev) > 15 * 60 * 1_000,
                };
                if show_time {
                    stream = stream.child(render_time_divider(msg.created_at_ms, theme));
                }
                if msg.sender_kind != BotRoomSenderKind::System {
                    last_ts = Some(msg.created_at_ms);
                }

                let same_as_prev =
                    !show_time && idx > 0 && same_room_sender(&memo.messages[idx - 1], msg);
                let next_has_time_break = idx + 1 < total_msgs
                    && memo.messages[idx + 1]
                        .created_at_ms
                        .saturating_sub(msg.created_at_ms)
                        > 15 * 60 * 1_000;
                let same_as_next = if idx + 1 < total_msgs {
                    !next_has_time_break && same_room_sender(msg, &memo.messages[idx + 1])
                } else {
                    msg.sender_kind == BotRoomSenderKind::User && optimistic_len > 0
                };

                let top_gap = if show_time || idx == 0 {
                    px(4.0)
                } else if same_as_prev {
                    px(3.0)
                } else {
                    px(13.0)
                };

                stream = stream.child(view().w_full().min_w(px(0.0)).pt(top_gap).child(
                    render_room_message_row(
                        msg,
                        same_as_prev,
                        same_as_next,
                        &memo.bot_visuals_by_id,
                        &memo.known_entities,
                        &memo.bot_visuals,
                        &memo.appearance,
                        bot_max_w,
                        user_max_w,
                        locale,
                        theme,
                        bridge.clone(),
                        composer_text,
                        reply_quote,
                        hovered_msg_key,
                        bubble_selections,
                        bubble_context_menu,
                    ),
                ));
            }

            // Optimistic outgoing user messages rendered immediately on Send until
            // the runtime persists and refreshes `room_messages`.
            let last_persisted_is_user = memo
                .messages
                .last()
                .is_some_and(|m| m.sender_kind == BotRoomSenderKind::User);
            for (opt_idx, opt_msg) in memo.optimistic_messages.iter().enumerate() {
                let same_as_prev = if opt_idx == 0 {
                    last_persisted_is_user
                } else {
                    true
                };
                let same_as_next = opt_idx + 1 < optimistic_len;
                let top_gap = if total_msgs == 0 && opt_idx == 0 {
                    px(4.0)
                } else if same_as_prev {
                    px(3.0)
                } else {
                    px(13.0)
                };
                stream = stream.child(render_optimistic_user_row(
                    opt_msg,
                    &memo.known_entities,
                    &memo.bot_visuals,
                    locale,
                    &memo.appearance,
                    bridge.clone(),
                    top_gap,
                    same_as_prev,
                    same_as_next,
                    user_max_w,
                    theme,
                ));
            }

            // Live streaming & waking Bot replies for this room
            for streaming in &memo.streaming {
                let sender_visual = memo.bot_visuals_by_id.get(&streaming.bot_id);
                let accent = sender_visual
                    .map(|v| bot_palette(v.avatar.tile_color, theme.dark).accent)
                    .unwrap_or(theme.primary);
                let is_thinking_placeholder = streaming.text.trim().is_empty();
                if !is_thinking_placeholder
                    && (is_bot_quiet_reply(&streaming.text)
                        || is_potential_bot_quiet_prefix(&streaming.text))
                {
                    continue;
                }

                let avatar_slot = view()
                    .w(px(ROOM_BOT_AVATAR_SIZE))
                    .flex_shrink_0()
                    .pt(px(2.0))
                    .child(render_room_bot_avatar_badge(
                        sender_visual.map(|v| &v.avatar),
                        &streaming.sender_label,
                        BotExpressionState::Working,
                        true,
                        accent,
                        theme,
                    ));

                let sender_header = view()
                    .pl(px(4.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        text(streaming.sender_label.clone())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(accent),
                    )
                    .child(
                        view()
                            .size(px(5.5))
                            .rounded_full()
                            .bg(accent)
                            .animate_pulse(),
                    );

                let mut col = view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(3.0))
                    .child(sender_header);

                if is_thinking_placeholder {
                    let bubble = view()
                        .flex_shrink_0()
                        .px(px(15.0))
                        .py(px(12.0))
                        .rounded(px(19.0))
                        .rounded_bl(px(5.0))
                        .bg(theme.bot_bubble_bg)
                        .items_center()
                        .justify_center()
                        .child(render_typing_dots_canvas(theme.fg_secondary, avatar_clock));
                    col = col.child(
                        view()
                            .w_full()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .child(bubble),
                    );
                } else {
                    let live_bubbles = split_bot_message_bubbles_streaming(&streaming.text);
                    if live_bubbles.is_empty() {
                        continue;
                    }
                    let total_bubbles = live_bubbles.len();
                    for (b_idx, bubble_text) in live_bubbles.into_iter().enumerate() {
                        let md_view = render_bot_markdown_with_tokens(
                            &bubble_text,
                            true,
                            &memo.known_entities,
                            &memo.bot_visuals,
                            theme,
                            &memo.appearance,
                            bridge.clone(),
                        );
                        let mut bubble = view()
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .max_w(bot_max_w)
                            .overflow_hidden()
                            .px(px(15.0))
                            .py(px(10.0))
                            .rounded(px(19.0))
                            .bg(theme.bot_bubble_bg)
                            .child(md_view);
                        if b_idx > 0 {
                            bubble = bubble.rounded_tl(px(7.0));
                        }
                        if b_idx + 1 < total_bubbles {
                            bubble = bubble.rounded_bl(px(7.0));
                        } else {
                            bubble = bubble.rounded_bl(px(5.0));
                        }
                        bubble = attach_bubble_context_menu(
                            bubble,
                            format!("room:stream:{}:{b_idx}", streaming.bot_id.as_str()),
                            streaming.sender_label.clone(),
                            String::new(),
                            bubble_text,
                            bubble_selections,
                            bubble_context_menu,
                            bridge.clone(),
                        );
                        col = col.child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .child(bubble),
                        );
                    }
                }
                stream = stream.child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .pt(px(13.0))
                        .flex_row()
                        .items_start()
                        .gap(px(10.0))
                        .child(avatar_slot)
                        .child(col),
                );
            }

            if !memo.unreachable_members.is_empty() {
                let labels: Vec<String> = memo
                    .unreachable_members
                    .iter()
                    .map(|member| {
                        let name = member
                            .cached_name
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| member.bot_id.as_str());
                        match member.instance_id.as_deref() {
                            Some(inst) => format!("{name} (@{inst})"),
                            None => name.to_string(),
                        }
                    })
                    .collect();
                let notice = locale.tr_fmt(
                    "Offline peer members skipped: {members}",
                    "已跳过离线的远程成员：{members}",
                    "已略過離線的遠端成員：{members}",
                    &[("members", labels.join(", "))],
                );
                stream = stream.child(
                    view()
                        .w_full()
                        .pt(px(10.0))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(
                            view()
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded_full()
                                .bg(with_alpha(theme.warning, 0.12))
                                .border(px(1.0))
                                .border_color(with_alpha(theme.warning, 0.25))
                                .child(text(notice).text_size(px(11.0)).text_color(theme.warning)),
                        ),
                );
            }

            // Immediate 3-dot generating indicator while waiting for the first
            // routed Bot streaming token or final reply.
            if memo.show_typing {
                stream = stream.child(render_typing_indicator(theme, avatar_clock));
            }

            if let Some(title) = memo.empty_room_title {
                stream = stream.child(
                    view()
                        .w_full()
                        .py(px(56.0))
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(title)
                                .text_size(px(19.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Mention @Bot to address a specialist, or @everyone to collaborate together.",
                                "输入 @Bot 指定某位专家，或使用 @everyone 让所有成员一起协作。",
                                "輸入 @Bot 指定某位專家，或使用 @everyone 讓所有成員一起協作。",
                            ))
                            .text_size(px(13.0))
                            .text_color(theme.fg_muted),
                        ),
                );
            }

            stream.into_element()
        })
    };

    // Quick @mention pill strip (queue tray & reply quote live in independent memo slots below).
    // Isolated behind a fine-grained PartialEq memo so streaming chunks, unrelated Bots, and
    // draft edits that do not change the resolved audience never rebuild the strip.
    let room_composer_top_memo_sig = {
        let room_id = room_id.clone();
        computed(move || {
            let theme = theme_memo.get();
            composer_text.with(|draft| {
                snapshot.with(|snap| room_composer_top_memo(snap, &room_id, draft, theme))
            })
        })
    };
    let composer_top = dynamic(move || {
        let Some(memo) = room_composer_top_memo_sig.get() else {
            return view().into_element();
        };
        let theme = memo.theme;

        let mut mention_strip = view()
            .w_full()
            .max_w(memo.content_max_w)
            .pb(px(6.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));

        for pill in memo.mention_pills {
            let pal = bot_palette(pill.avatar.tile_color, theme.dark);
            let mention_str = format!("@{} ", pill.name);
            let member_working = pill.working;
            mention_strip = mention_strip.child(
                button()
                    .on_press(move || {
                        let mut cur = composer_text.get();
                        if !cur.is_empty() && !cur.ends_with(' ') {
                            cur.push(' ');
                        }
                        cur.push_str(&mention_str);
                        composer_text.set(cur);
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .pl(px(4.0))
                    .pr(px(9.0))
                    .py(px(3.0))
                    .rounded_full()
                    .bg(pal.soft_tint)
                    .cursor_pointer()
                    .transition_all()
                    .duration(130.0)
                    .hover(|s| s.opacity(0.85))
                    .active(|s| s.scale(0.95))
                    .child(bot_avatar_circle(
                        &pill.avatar,
                        pill.expression,
                        18.0,
                        theme.dark,
                        false,
                    ))
                    .child(
                        text(format!("@{}", pill.name))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(pal.accent),
                    )
                    .child(when(
                        move || member_working,
                        move || {
                            view()
                                .size(px(5.5))
                                .rounded_full()
                                .bg(pal.accent)
                                .animate_pulse()
                        },
                    )),
            );
        }
        mention_strip = mention_strip.child(
            button()
                .on_press(move || {
                    let mut cur = composer_text.get();
                    if !cur.is_empty() && !cur.ends_with(' ') {
                        cur.push(' ');
                    }
                    cur.push_str("@everyone ");
                    composer_text.set(cur);
                })
                .px(px(10.0))
                .py(px(4.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    text("@everyone")
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                ),
        );

        if let Some((caption, is_silent)) = memo.audience_caption {
            mention_strip = mention_strip.child(view().pl(px(6.0)).child(
                text(caption).text_size(px(11.0)).text_color(if is_silent {
                    theme.warning
                } else {
                    theme.fg_muted
                }),
            ));
        }

        view()
            .w_full()
            .items_center()
            .child(mention_strip)
            .into_element()
    });

    // Independent fine-grained memo slot for the room pre-send queue tray so live
    // room streaming chunks never unmount or rebuild its Send Now / Edit / Delete buttons.
    let composer_queue_tray_memo = {
        let room_id = room_id.clone();
        let scope_key = room_scope_key.clone();
        computed(move || {
            let theme = theme_memo.get();
            snapshot.with(|snap| room_composer_queue_tray_memo(snap, &room_id, &scope_key, theme))
        })
    };
    let composer_queue_tray = {
        let bridge = bridge.clone();
        dynamic(move || {
            let Some(tray) = composer_queue_tray_memo.get() else {
                return view().into_element();
            };
            let sk_edit = tray.scope_key.clone();
            let b_edit = bridge.clone();
            view()
                .w_full()
                .items_center()
                .child(render_composer_queue_tray(
                    &tray.scope_key,
                    &tray.items,
                    tray.paused,
                    tray.steering_queue_id,
                    tray.content_max_w,
                    tray.locale,
                    tray.theme,
                    bridge.clone(),
                    move |item: BotComposerQueueItem| {
                        let (font_weight, interface_font_family) =
                            snapshot.with_untracked(|snap| {
                                (
                                    snap.appearance.clamped_interface_font_weight(),
                                    snap.appearance.interface_font_family.clone(),
                                )
                            });
                        let active_font_scale = font_scale();
                        let input_font_spec = bot_composer_measure_font_spec(
                            font_weight,
                            active_font_scale,
                            interface_font_family.as_deref(),
                        );
                        let label_font_spec = bot_composer_measure_font_spec(
                            font_weight.max(500),
                            active_font_scale,
                            interface_font_family.as_deref(),
                        );
                        let vp_w = composer_input_viewport.get_untracked().0;
                        let max_pill_width = if vp_w > 1.0 {
                            (vp_w - 8.0).clamp(
                                INLINE_ATTACHMENT_MIN_PILL_WIDTH,
                                INLINE_ATTACHMENT_MAX_PILL_WIDTH,
                            )
                        } else {
                            INLINE_ATTACHMENT_MAX_PILL_WIDTH
                        };
                        let (restored_text, rev) = inline_attachments.with(|state| {
                            let text = state.rehydrate_from_queued_message_with(
                                &sk_edit,
                                &item.text,
                                &item.attachments,
                                max_pill_width,
                                |s| measure_text(&input_font_spec, s).0,
                                |s| measure_text(&label_font_spec, s).0,
                            );
                            (text, state.revision())
                        });
                        if inline_bindings_version.get_untracked() != rev {
                            inline_bindings_version.set(rev);
                        }
                        let caret_end =
                            u32::try_from(restored_text.encode_utf16().count()).unwrap_or(u32::MAX);
                        composer_caret_utf16.with(|c| c.set(caret_end));
                        composer_last_selection.with(|c| c.set((caret_end, caret_end)));
                        composer_overlay_selection.set((caret_end, caret_end));
                        composer_text.set(restored_text);
                        composer_input_ref.set_selection(caret_end, caret_end);
                        composer_input_ref.focus();
                        if !item.attachments.is_empty() {
                            b_edit.send(BotSpaceCommand::RestoreComposerAttachments {
                                scope_key: sk_edit.clone(),
                                attachments: item.attachments,
                            });
                        }
                        b_edit.send(BotSpaceCommand::RemoveQueuedMessage {
                            scope_key: sk_edit.clone(),
                            queue_id: item.id,
                        });
                    },
                ))
                .into_element()
        })
    };

    let composer_reply_quote_memo = {
        let room_id = room_id.clone();
        computed(move || {
            let quote = reply_quote.get()?;
            let theme = theme_memo.get();
            snapshot.with(|snap| {
                if !snap.rooms.iter().any(|r| r.id == room_id) {
                    return None;
                }
                Some(ComposerReplyQuoteMemo {
                    quote,
                    accent: theme.primary,
                    tint: theme.surface_subtle,
                    content_max_w: content_max_w_length(&snap.appearance),
                    locale: snap.locale,
                    theme,
                })
            })
        })
    };
    let composer_reply_quote = dynamic(move || {
        let Some(memo) = composer_reply_quote_memo.get() else {
            return view().into_element();
        };
        view()
            .w_full()
            .items_center()
            .child(render_quote_preview_bar(
                memo.quote,
                memo.accent,
                memo.tint,
                memo.content_max_w,
                memo.locale,
                memo.theme,
                move || reply_quote.set(None),
            ))
            .into_element()
    });

    let locale_memo = computed(move || snapshot.with(|s| s.locale));
    let is_generating_memo = {
        let room_id = room_id.clone();
        computed(move || {
            pending_outgoing.with(|p| p.awaiting_reply)
                || snapshot.with(|s| s.is_room_generating(&room_id))
        })
    };
    let staged_attachments_memo = {
        let scope_key = room_scope_key.clone();
        computed(move || snapshot.with(|snap| snap.staged_attachments_for(&scope_key).to_vec()))
    };
    {
        let scope_key = room_scope_key.clone();
        effect(move || {
            let atts = staged_attachments_memo.get();
            bot_composer_sync_inline_attachments(
                &scope_key,
                &atts,
                snapshot,
                composer_text,
                inline_attachments,
                inline_bindings_version,
                composer_caret_utf16,
                composer_last_selection,
                composer_overlay_selection,
                composer_geometry,
                composer_input_viewport,
                composer_input_ref,
            );
        });
    }
    let has_draft_memo = computed(move || {
        !composer_text.with(|t| t.trim().is_empty())
            || !staged_attachments_memo.with(|a| a.is_empty())
    });
    let active_popover_memo = {
        let room_id = room_id.clone();
        computed(move || {
            let text = composer_text.get();
            if popover_dismissed_text.with(|d| d.as_deref() == Some(text.as_str())) {
                return None;
            }
            let mode = detect_composer_popover(&text)?;
            let generating = is_generating_memo.get();
            let has_items = snapshot.with(|snap| match &mode {
                ComposerPopoverMode::Mention { query, .. } => {
                    let members = snap
                        .rooms
                        .iter()
                        .find(|r| r.id == room_id)
                        .map(|r| r.member_bot_ids.as_slice());
                    !filter_mention_candidates(snap, members, query).is_empty()
                }
                ComposerPopoverMode::Slash { query } => {
                    !filter_slash_commands(false, false, generating, query, snap.locale).is_empty()
                }
            });
            has_items.then_some(mode)
        })
    };
    let is_slim_memo = computed(move || {
        let has_quote = reply_quote.with(|q| q.is_some());
        let has_attachments = !staged_attachments_memo.with(|a| a.is_empty());
        let (font_weight, interface_font_family) = snapshot.with(|snap| {
            (
                snap.appearance.clamped_interface_font_weight(),
                snap.appearance.interface_font_family.clone(),
            )
        });
        let active_font_scale = font_scale();
        let is_generating = is_generating_memo.get();
        let geometry = composer_geometry.get();

        let (draft_is_empty, draft_rows) = composer_text.with(|draft| {
            composer_composing_text.with(|composing| {
                let draft_is_empty = draft.is_empty() && composing.is_empty();
                let has_draft_for_action =
                    !draft.trim().is_empty() || !composing.trim().is_empty() || has_attachments;
                let trailing_width = if is_generating && has_draft_for_action {
                    BOT_COMPOSER_SLIM_DUAL_ACTION_WIDTH
                } else {
                    BOT_COMPOSER_SLIM_PRIMARY_ACTION_WIDTH
                };
                let slim_width = bot_composer_slim_input_width(
                    geometry.surface_width,
                    BOT_COMPOSER_SLIM_ROOM_LEADING_WIDTH,
                    trailing_width,
                    geometry.slim_input_width,
                );
                let font_spec = bot_composer_measure_font_spec(
                    font_weight,
                    active_font_scale,
                    interface_font_family.as_deref(),
                );
                let font_spec_hash = bot_composer_font_spec_hash(&font_spec);
                let wrap_width = geometry.effective_wrap_width(slim_width, font_spec_hash);
                let measure = |s: &str| measure_text(&font_spec, s).0;
                let draft_rows = if composing.is_empty() {
                    bot_composer_wrapped_rows_with(draft, wrap_width, measure)
                } else {
                    let combined = format!("{draft}{composing}");
                    bot_composer_wrapped_rows_with(&combined, wrap_width, measure)
                };
                (draft_is_empty, draft_rows)
            })
        });

        bot_composer_density(
            draft_rows,
            draft_is_empty,
            has_quote || has_attachments,
            BotComposerDensityPref::Auto,
        ) == BotComposerDensity::Slim
    });
    let content_max_w_memo =
        computed(move || snapshot.with(|s| content_max_w_length(&s.appearance)));
    let command_enter_memo =
        computed(move || snapshot.with(|s| s.appearance.command_enter_to_send));

    let confirm_active_popover: Rc<dyn Fn() -> bool> = {
        let room_id = room_id.clone();
        let stop_fn = stop_room.clone();
        Rc::new(move || {
            let Some(mode) = active_popover_memo.get_untracked() else {
                return false;
            };
            let idx = popover_selected_idx.get_untracked();
            match mode {
                ComposerPopoverMode::Mention {
                    trigger_start,
                    query,
                } => {
                    let picked = snapshot.with_untracked(|snap| {
                        let members = snap
                            .rooms
                            .iter()
                            .find(|r| r.id == room_id)
                            .map(|r| r.member_bot_ids.as_slice());
                        let list = filter_mention_candidates(snap, members, &query);
                        list.get(idx).or_else(|| list.first()).cloned()
                    });
                    if let Some(cand) = picked {
                        let cur = composer_text.get_untracked();
                        let next = apply_mention_insertion(&cur, trigger_start, &cand);
                        composer_text.set(next);
                        popover_selected_idx.set(0);
                        popover_dismissed_text.set(None);
                        return true;
                    }
                    false
                }
                ComposerPopoverMode::Slash { query } => {
                    let generating = is_generating_memo.get_untracked();
                    let picked = snapshot.with_untracked(|snap| {
                        let list =
                            filter_slash_commands(false, false, generating, &query, snap.locale);
                        list.get(idx)
                            .or_else(|| list.first())
                            .map(|i| i.kind.clone())
                    });
                    if let Some(BotSlashCommandKind::Stop) = picked {
                        composer_text.set(String::new());
                        popover_selected_idx.set(0);
                        popover_dismissed_text.set(None);
                        stop_fn();
                        return true;
                    }
                    false
                }
            }
        })
    };

    let dispatch_mod_enter = dispatch_room_send.clone();
    let confirm_mod_enter = confirm_active_popover.clone();
    on_key_with(
        "mod+enter",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            ..Default::default()
        },
        move |_| {
            if composer_focused.get_untracked() {
                if confirm_mod_enter() {
                    return;
                }
                let raw = composer_text.get_untracked();
                dispatch_mod_enter(&raw);
            }
        },
    );
    on_key_with(
        "up",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            pass_through: true,
            ..Default::default()
        },
        move |_| {
            if composer_focused.get_untracked() && active_popover_memo.get_untracked().is_none() {
                let draft = composer_text.get_untracked();
                if let Some(prev) = composer_history.with(|h| h.navigate_up(&draft)) {
                    composer_text.set(prev);
                }
            }
        },
    );
    on_key_with(
        "down",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            pass_through: true,
            ..Default::default()
        },
        move |_| {
            if composer_focused.get_untracked()
                && active_popover_memo.get_untracked().is_none()
                && let Some(next) = composer_history.with(|h| h.navigate_down())
            {
                composer_text.set(next);
            }
        },
    );

    let dispatch_sub = dispatch_room_send.clone();
    let confirm_sub = confirm_active_popover.clone();
    let dispatch_btn_top = dispatch_room_send.clone();
    let dispatch_btn_bottom = dispatch_room_send;
    let stop_btn_top = stop_room.clone();
    let stop_btn_bottom = stop_room.clone();
    let stop_key_escape = stop_room.clone();

    let inline_attachments_overlay_slot = {
        let scope_key = room_scope_key.clone();
        bot_composer_inline_attachments_overlay_slot(
            move || scope_key.clone(),
            staged_attachments_memo,
            inline_attachments,
            inline_bindings_version,
            composer_text,
            composer_composing_text,
            composer_caret_utf16,
            composer_overlay_selection,
            composer_input_scroll_y,
            composer_input_viewport,
            is_slim_memo,
            theme_memo,
            snapshot,
            bridge.clone(),
        )
    };

    let top_leading_slot = {
        let bridge = bridge.clone();
        let scope_key = room_scope_key.clone();
        dynamic(move || {
            if !is_slim_memo.get() {
                return view().into_element();
            }
            let theme = theme_memo.get();
            let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
            let b_attach = bridge.clone();
            let sk_attach = scope_key.clone();
            view()
                .flex_shrink_0()
                .h(px(32.0))
                .flex_row()
                .items_center()
                .child(icon_btn(
                    icons::paperclip(),
                    28.0,
                    14.5,
                    theme.fg_secondary,
                    hover_bg,
                    None,
                    move || {
                        b_attach.send(BotSpaceCommand::PickComposerAttachments {
                            scope_key: sk_attach.clone(),
                        });
                    },
                ))
                .into_element()
        })
    };

    let top_trailing_slot = dynamic(move || {
        if !is_slim_memo.get() {
            return view().into_element();
        }
        let theme = theme_memo.get();
        let dispatch = dispatch_btn_top.clone();
        let stop_fn = stop_btn_top.clone();
        let is_generating = is_generating_memo.get();
        let has_draft = has_draft_memo.get();
        view()
            .flex_shrink_0()
            .h(px(32.0))
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(render_composer_action_buttons(
                theme,
                is_generating,
                has_draft,
                move || {
                    let raw = composer_text.get_untracked();
                    dispatch(&raw);
                },
                move || {
                    stop_fn();
                },
            ))
            .into_element()
    });

    let bottom_toolbar_slot = {
        let bridge = bridge.clone();
        let scope_key = room_scope_key.clone();
        dynamic(move || {
            if is_slim_memo.get() {
                return view().into_element();
            }
            let theme = theme_memo.get();
            let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
            let dispatch = dispatch_btn_bottom.clone();
            let stop_fn = stop_btn_bottom.clone();
            let is_generating = is_generating_memo.get();
            let has_draft = has_draft_memo.get();
            let b_attach = bridge.clone();
            let sk_attach = scope_key.clone();
            view()
                .w_full()
                .min_w(px(0.0))
                .pt(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(icon_btn(
                    icons::paperclip(),
                    30.0,
                    15.0,
                    theme.fg_secondary,
                    hover_bg,
                    None,
                    move || {
                        b_attach.send(BotSpaceCommand::PickComposerAttachments {
                            scope_key: sk_attach.clone(),
                        });
                    },
                ))
                .child(render_composer_action_buttons(
                    theme,
                    is_generating,
                    has_draft,
                    move || {
                        let raw = composer_text.get_untracked();
                        dispatch(&raw);
                    },
                    move || {
                        stop_fn();
                    },
                ))
                .into_element()
        })
    };

    let b_inline_edit = bridge.clone();
    let sk_inline_edit = room_scope_key.clone();
    let composer_pill = view()
        .w_full()
        .min_w(px(0.0))
        .max_w(move || content_max_w_memo.get())
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            let changed = composer_geometry.with_untracked(|g| {
                let mut probe = *g;
                probe.record_surface_width(w)
            });
            if changed {
                composer_geometry.update(|g| {
                    g.record_surface_width(w);
                });
            }
        })
        .px(move || {
            if is_slim_memo.get() {
                px(BOT_COMPOSER_SLIM_HORIZONTAL_PADDING)
            } else {
                px(14.0)
            }
        })
        .pt(move || {
            if is_slim_memo.get() {
                px(7.0)
            } else {
                px(11.0)
            }
        })
        .pb(move || if is_slim_memo.get() { px(7.0) } else { px(9.0) })
        .rounded(move || {
            if is_slim_memo.get() {
                px(24.0)
            } else {
                px(20.0)
            }
        })
        .bg(move || theme_memo.get().input_bg)
        .border_1()
        .border_color(move || {
            let theme = theme_memo.get();
            if composer_focused.get() {
                theme.composer_focus_border
            } else {
                theme.composer_border
            }
        })
        .transition_all()
        .duration(140.0)
        .ease_out()
        .shadow_md()
        .flex_col()
        // [0]: Input row (`input()` permanently at [0, 1, 0]).
        .child(
            view()
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .style_with(move |s| {
                    if is_slim_memo.get() {
                        s.items_center()
                    } else {
                        s.items_start()
                    }
                })
                .gap(move || {
                    if is_slim_memo.get() {
                        px(BOT_COMPOSER_SLIM_ROW_GAP)
                    } else {
                        px(0.0)
                    }
                })
                .child(top_leading_slot)
                .child(
                    view()
                        .relative()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .child(
                            input()
                                .element_ref(&composer_input_ref)
                                .flex_1()
                                .min_w(px(0.0))
                                .min_h(move || {
                                    if is_slim_memo.get() {
                                        px(BOT_COMPOSER_SLIM_INPUT_MIN_HEIGHT)
                                    } else {
                                        px(BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT)
                                    }
                                })
                                .max_h(move || {
                                    if is_slim_memo.get() {
                                        px(BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT)
                                    } else {
                                        px(BOT_COMPOSER_FULL_INPUT_MAX_HEIGHT)
                                    }
                                })
                                .py(move || {
                                    if is_slim_memo.get() {
                                        px(BOT_COMPOSER_SLIM_INPUT_VERTICAL_PADDING)
                                    } else {
                                        px(BOT_COMPOSER_FULL_INPUT_VERTICAL_PADDING)
                                    }
                                })
                                .px(px(BOT_COMPOSER_INPUT_HORIZONTAL_PADDING))
                                .line_height(move || {
                                    if is_slim_memo.get() {
                                        LineHeight::Normal
                                    } else {
                                        LineHeight::Multiple(BOT_COMPOSER_FULL_LINE_HEIGHT_MULTIPLE)
                                    }
                                })
                                .multiline(true)
                                .on_layout(move |bounds: &Bounds<Points>| {
                                    let pad_y = if is_slim_memo.get_untracked() {
                                        BOT_COMPOSER_SLIM_INPUT_VERTICAL_PADDING
                                    } else {
                                        BOT_COMPOSER_FULL_INPUT_VERTICAL_PADDING
                                    };
                                    let content_w = (bounds.size.width.0
                                        - 2.0 * BOT_COMPOSER_INPUT_HORIZONTAL_PADDING)
                                        .max(0.0);
                                    let content_h = (bounds.size.height.0 - 2.0 * pad_y).max(0.0);
                                    let cur_vp = composer_input_viewport.get_untracked();
                                    if (cur_vp.0 - content_w).abs() > 0.5
                                        || (cur_vp.1 - content_h).abs() > 0.5
                                    {
                                        composer_input_viewport.set((content_w, content_h));
                                    }
                                    // Only measurements painted while the input is in Slim mode
                                    // (`min_h 32..max_h 34`) feed `slim_input_width`; Full mode
                                    // (`min_h 80`) is ignored so the probe never oscillates.
                                    let laid_out_as_slim = bounds.size.height.0 > 0.0
                                        && bounds.size.height.0
                                            <= BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT + 1.0;
                                    composer_input_laid_out_slim
                                        .with(|flag| flag.set(laid_out_as_slim));
                                    if !laid_out_as_slim {
                                        return;
                                    }
                                    let w = bounds.size.width.0;
                                    let changed = composer_geometry.with_untracked(|g| {
                                        let mut probe = *g;
                                        probe.record_slim_input_width(w)
                                    });
                                    if changed {
                                        composer_geometry.update(|g| {
                                            g.record_slim_input_width(w);
                                        });
                                    }
                                })
                                .on_content_size_change(move |size: &Size<Points>| {
                                    let laid_out_as_slim =
                                        composer_input_laid_out_slim.with(|flag| flag.get());
                                    let is_slim = is_slim_memo.get_untracked();
                                    let (font_weight, interface_font_family) = snapshot
                                        .with_untracked(|snap| {
                                            (
                                                snap.appearance.clamped_interface_font_weight(),
                                                snap.appearance.interface_font_family.clone(),
                                            )
                                        });
                                    let active_font_scale = font_scale();
                                    composer_text.with_untracked(|draft| {
                                        composer_composing_text.with_untracked(|composing| {
                                            composer_slim_line_height.with(|line_h| {
                                                bot_composer_handle_content_size_change(
                                                    *size,
                                                    laid_out_as_slim,
                                                    is_slim,
                                                    draft,
                                                    composing,
                                                    font_weight,
                                                    active_font_scale,
                                                    interface_font_family.as_deref(),
                                                    line_h,
                                                    composer_geometry,
                                                );
                                            });
                                        });
                                    });
                                })
                                .submit_behavior(move || {
                                    if command_enter_memo.get() {
                                        SubmitBehavior::Newline
                                    } else {
                                        SubmitBehavior::Submit
                                    }
                                })
                                .value(move || composer_text.get())
                                .placeholder(move || {
                                    locale_memo
                                        .get()
                                        .tr(
                                            "Message group (@Bot, @everyone, or attach files)…",
                                            "在群聊中发消息（支持 @Bot、@everyone 或附件）…",
                                            "在群聊中傳訊息（支援 @Bot、@everyone 或附件）…",
                                        )
                                        .to_string()
                                })
                                .placeholder_color(move || theme_memo.get().fg_muted)
                                .caret_color(move || theme_memo.get().fg)
                                .text_size(px(BOT_COMPOSER_INPUT_FONT_SIZE))
                                .text_color(move || theme_memo.get().fg)
                                .on_focus(move || composer_focused.set(true))
                                .on_blur(move || {
                                    composer_focused.set(false);
                                    if composer_composing_text.with_untracked(|cur| !cur.is_empty())
                                    {
                                        composer_composing_text.set(String::new());
                                    }
                                })
                                .on_selection_change(move |sel: &Selection| {
                                    bot_composer_handle_selection_change(
                                        sel,
                                        composer_text,
                                        inline_attachments,
                                        composer_caret_utf16,
                                        composer_last_selection,
                                        composer_overlay_selection,
                                        composer_input_ref,
                                    );
                                })
                                .on_composition_change(move |ev: &Composition| {
                                    let next = if ev.composing { ev.text.as_str() } else { "" };
                                    if composer_composing_text
                                        .with_untracked(|cur| cur.as_str() != next)
                                    {
                                        composer_composing_text.set(next.to_string());
                                    }
                                })
                                .on_change(move |v: &str| {
                                    composer_history.with(|h| h.reset_cursor());
                                    popover_selected_idx.set(0);
                                    popover_dismissed_text.set(None);
                                    let prev = composer_text.get_untracked();
                                    bot_composer_apply_inline_text_edit(
                                        &sk_inline_edit,
                                        &prev,
                                        v,
                                        snapshot,
                                        composer_text,
                                        inline_attachments,
                                        inline_bindings_version,
                                        composer_caret_utf16,
                                        composer_last_selection,
                                        composer_overlay_selection,
                                        composer_input_ref,
                                        &b_inline_edit,
                                    );
                                })
                                .on_key_press(move |key: &str| {
                                    if key == "Escape" {
                                        if active_popover_memo.get_untracked().is_some() {
                                            popover_dismissed_text
                                                .set(Some(composer_text.get_untracked()));
                                            return;
                                        }
                                        if is_generating_memo.get_untracked() {
                                            stop_key_escape();
                                        }
                                    }
                                })
                                .on_submit(move |v: &str| {
                                    if confirm_sub() {
                                        return;
                                    }
                                    dispatch_sub(v);
                                }),
                        )
                        .child(inline_attachments_overlay_slot),
                )
                .child(top_trailing_slot),
        )
        .child(bottom_toolbar_slot);

    let composer = view()
        .w_full()
        .items_center()
        .px(px(24.0))
        .pb(px(18.0))
        .pt(px(6.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            let h = bounds.size.height.0;
            if h > 1.0 && (composer_height.get_untracked() - h).abs() > 0.5 {
                composer_height.set(h);
            }
        })
        .child(composer_top)
        .child(composer_queue_tray)
        .child(composer_reply_quote)
        .child(composer_pill);

    let composer_overlay = {
        let room_id = room_id.clone();
        let stop_fn = stop_room;
        let confirm_tab = confirm_active_popover;
        when(
            move || active_popover_memo.get().is_some(),
            move || {
                let rid_up = room_id.clone();
                let rid_dn = room_id.clone();
                let rid_view = room_id.clone();
                let stop_click = stop_fn.clone();
                let confirm_fn = confirm_tab.clone();

                on_key_with(
                    "escape",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        over_focused: nsh_core::keymap::OverFocused::Always,
                        ..Default::default()
                    },
                    move |_| {
                        popover_dismissed_text.set(Some(composer_text.get_untracked()));
                    },
                );
                on_key_with(
                    "up",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        over_focused: nsh_core::keymap::OverFocused::Always,
                        repeat: true,
                        ..Default::default()
                    },
                    move |_| {
                        let Some(mode) = active_popover_memo.get_untracked() else {
                            return;
                        };
                        let generating = is_generating_memo.get_untracked();
                        let len = snapshot.with_untracked(|snap| match &mode {
                            ComposerPopoverMode::Mention { query, .. } => {
                                let members = snap
                                    .rooms
                                    .iter()
                                    .find(|r| r.id == rid_up)
                                    .map(|r| r.member_bot_ids.as_slice());
                                filter_mention_candidates(snap, members, query).len()
                            }
                            ComposerPopoverMode::Slash { query } => {
                                filter_slash_commands(false, false, generating, query, snap.locale)
                                    .len()
                            }
                        });
                        if len > 0 {
                            let cur = popover_selected_idx.get_untracked();
                            popover_selected_idx.set(if cur == 0 { len - 1 } else { cur - 1 });
                        }
                    },
                );
                on_key_with(
                    "down",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        over_focused: nsh_core::keymap::OverFocused::Always,
                        repeat: true,
                        ..Default::default()
                    },
                    move |_| {
                        let Some(mode) = active_popover_memo.get_untracked() else {
                            return;
                        };
                        let generating = is_generating_memo.get_untracked();
                        let len = snapshot.with_untracked(|snap| match &mode {
                            ComposerPopoverMode::Mention { query, .. } => {
                                let members = snap
                                    .rooms
                                    .iter()
                                    .find(|r| r.id == rid_dn)
                                    .map(|r| r.member_bot_ids.as_slice());
                                filter_mention_candidates(snap, members, query).len()
                            }
                            ComposerPopoverMode::Slash { query } => {
                                filter_slash_commands(false, false, generating, query, snap.locale)
                                    .len()
                            }
                        });
                        if len > 0 {
                            let cur = popover_selected_idx.get_untracked();
                            popover_selected_idx.set((cur + 1) % len);
                        }
                    },
                );
                on_key_with(
                    "tab",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        over_focused: nsh_core::keymap::OverFocused::Always,
                        ..Default::default()
                    },
                    move |_| {
                        confirm_fn();
                    },
                );

                view()
                    .absolute()
                    .inset(px(0.0))
                    .z_index(20)
                    .pointer_events(PointerEvents::None)
                    .flex_col()
                    .justify_end()
                    .items_center()
                    .pt(px(12.0))
                    .px(px(24.0))
                    .pb(move || px(composer_height.get() + 4.0))
                    .child(dynamic(move || {
                        let Some(mode) = active_popover_memo.get() else {
                            return view().into_element();
                        };
                        let snap = snapshot.get();
                        let theme = SpaceTheme::from_snapshot(&snap);
                        let locale = snap.locale;
                        let content_max_w = content_max_w_length(&snap.appearance);
                        let sel_idx = popover_selected_idx.get();
                        match mode {
                            ComposerPopoverMode::Mention {
                                trigger_start,
                                query,
                            } => {
                                let members = snap
                                    .rooms
                                    .iter()
                                    .find(|r| r.id == rid_view)
                                    .map(|r| r.member_bot_ids.as_slice());
                                let cands = filter_mention_candidates(&snap, members, &query);
                                if !cands.is_empty() {
                                    let clamped = sel_idx.min(cands.len().saturating_sub(1));
                                    return view()
                                        .w_full()
                                        .pointer_events(PointerEvents::Auto)
                                        .items_center()
                                        .child(render_mention_popover_card(
                                            &cands,
                                            clamped,
                                            content_max_w,
                                            locale,
                                            theme,
                                            move |cand: BotMentionCandidate| {
                                                let cur = composer_text.get_untracked();
                                                let next = apply_mention_insertion(
                                                    &cur,
                                                    trigger_start,
                                                    &cand,
                                                );
                                                composer_text.set(next);
                                                popover_selected_idx.set(0);
                                                popover_dismissed_text.set(None);
                                            },
                                        ))
                                        .into_element();
                                }
                            }
                            ComposerPopoverMode::Slash { query } => {
                                let generating = is_generating_memo.get();
                                let items =
                                    filter_slash_commands(false, false, generating, &query, locale);
                                if !items.is_empty() {
                                    let clamped = sel_idx.min(items.len().saturating_sub(1));
                                    let stop_cb = stop_click.clone();
                                    return view()
                                        .w_full()
                                        .pointer_events(PointerEvents::Auto)
                                        .items_center()
                                        .child(render_slash_popover_card(
                                            &items,
                                            clamped,
                                            content_max_w,
                                            locale,
                                            theme,
                                            move |kind: BotSlashCommandKind| {
                                                if kind == BotSlashCommandKind::Stop {
                                                    composer_text.set(String::new());
                                                    popover_selected_idx.set(0);
                                                    popover_dismissed_text.set(None);
                                                    stop_cb();
                                                }
                                            },
                                        ))
                                        .into_element();
                                }
                            }
                        }
                        view().into_element()
                    }))
            },
        )
    };

    view()
        .relative()
        .overflow_hidden()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(move || theme_memo.get().canvas_bg)
        .child(
            scroll()
                .element_ref(&scroll_ref)
                .on_scroll(|_: &ScrollEvent| {})
                .w_full()
                .min_w(px(0.0))
                .flex_1()
                .min_h(px(0.0))
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .items_center()
                        .child(stream_view),
                ),
        )
        .child(dynamic(move || render_top_fade_glass(theme_memo.get())))
        .child(floating_capsule)
        .child(composer)
        .child(composer_overlay)
}

const ROOM_BOT_AVATAR_SIZE: f32 = 30.0;

fn room_bot_fallback_monogram(sender_label: &str) -> String {
    sender_label
        .trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "B".to_string())
}

fn render_room_bot_avatar_badge(
    sender_avatar: Option<&BotAvatar>,
    sender_label: &str,
    expression: BotExpressionState,
    show_working_halo: bool,
    accent: Hsla,
    theme: SpaceTheme,
) -> impl IntoElement {
    let container = view()
        .size(px(ROOM_BOT_AVATAR_SIZE))
        .flex_shrink_0()
        .items_center()
        .justify_center();
    if let Some(avatar) = sender_avatar {
        container.child(bot_avatar_circle(
            avatar,
            expression,
            ROOM_BOT_AVATAR_SIZE,
            theme.dark,
            show_working_halo,
        ))
    } else {
        container.rounded_full().bg(with_alpha(accent, 0.16)).child(
            text(room_bot_fallback_monogram(sender_label))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent),
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn render_room_message_row(
    msg: &BotRoomMessage,
    same_as_prev: bool,
    same_as_next: bool,
    bot_visuals_by_id: &HashMap<BotId, BotVisualRef>,
    known_entities: &[vibex_ui::inline_token::KnownInlineEntity],
    bot_visuals: &[BotTokenVisual],
    appearance: &BotSpaceAppearance,
    bot_max_w: Length,
    user_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    composer_text: Signal<String>,
    reply_quote: Signal<Option<(String, String)>>,
    hovered_msg_key: Signal<Option<String>>,
    bubble_selections: Stored<HashMap<String, String>>,
    bubble_context_menu: Signal<Option<BubbleContextMenuState>>,
) -> impl IntoElement {
    match msg.sender_kind {
        BotRoomSenderKind::User => {
            let msg_key = format!("room:user:{}", msg.id);
            let (clean_text, extracted_attachments) =
                extract_room_user_message_attachments(&msg.text);
            let excerpt = if !clean_text.trim().is_empty() {
                make_quote_excerpt(&clean_text)
            } else {
                extracted_attachments
                    .first()
                    .map(|a| format!("[{}]", a.label))
                    .unwrap_or_default()
            };
            let you_label = locale.tr("You", "你", "你").to_string();
            let mut bubble = view()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .max_w(user_max_w)
                .overflow_hidden()
                .px(px(14.0))
                .py(px(9.5))
                .rounded(px(19.0))
                .bg(theme.user_bubble_bg);
            if !clean_text.trim().is_empty() || !extracted_attachments.is_empty() {
                bubble = bubble.child(render_user_message_with_tokens_and_attachments(
                    &clean_text,
                    &extracted_attachments,
                    known_entities,
                    bot_visuals,
                    locale,
                    theme,
                    appearance,
                    bridge.clone(),
                ));
            }
            if same_as_prev {
                bubble = bubble.rounded_tr(px(7.0));
            }
            if same_as_next {
                bubble = bubble.rounded_br(px(7.0));
            } else {
                bubble = bubble.rounded_br(px(5.0));
            }
            bubble = attach_bubble_context_menu(
                bubble,
                msg_key.clone(),
                you_label.clone(),
                excerpt.clone(),
                clean_text.clone(),
                bubble_selections,
                bubble_context_menu,
                bridge.clone(),
            );

            let key_enter = msg_key.clone();
            let key_leave = msg_key.clone();
            let mut row = view()
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .on_mouse_enter(move |_ev: &MouseEvent| {
                    hovered_msg_key.set(Some(key_enter.clone()));
                })
                .on_mouse_leave(move |_ev: &MouseEvent| {
                    if hovered_msg_key.with_untracked(|k| k.as_deref() == Some(key_leave.as_str()))
                    {
                        hovered_msg_key.set(None);
                    }
                });
            if !excerpt.is_empty() {
                let key_op = msg_key.clone();
                let key_pe = msg_key;
                row = row.child(
                    view()
                        .flex_shrink_0()
                        .opacity(move || {
                            if hovered_msg_key.with(|k| k.as_deref() == Some(key_op.as_str())) {
                                0.85_f32
                            } else {
                                0.0_f32
                            }
                        })
                        .pointer_events(move || {
                            if hovered_msg_key.with(|k| k.as_deref() == Some(key_pe.as_str())) {
                                PointerEvents::Auto
                            } else {
                                PointerEvents::None
                            }
                        })
                        .transition_all()
                        .duration(130.0)
                        .hover(|s| s.opacity(1.0))
                        .child(icon_btn(
                            icons::reply(),
                            24.0,
                            12.0,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || reply_quote.set(Some((you_label.clone(), excerpt.clone()))),
                        )),
                );
            }
            let mut block = view().w_full().min_w(px(0.0)).flex_col().items_end();
            if let Some(strip) = render_user_message_thumbnail_strip(
                &clean_text,
                &extracted_attachments,
                theme,
                bridge,
            ) {
                block = block.child(view().max_w(user_max_w).child(strip));
            }
            block.child(row.child(bubble))
        }
        BotRoomSenderKind::System => view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .justify_center()
            .child(
                view()
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .max_w(relative(1.0))
                    .px(px(12.0))
                    .py(px(4.0))
                    .rounded(px(14.0))
                    .bg(theme.surface_subtle)
                    .child(
                        text(msg.text.clone())
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    ),
            ),
        BotRoomSenderKind::Bot => {
            let msg_key = format!("room:bot:{}", msg.id);
            let sender_visual = msg
                .sender_bot_id
                .as_ref()
                .and_then(|id| bot_visuals_by_id.get(id));
            let accent = sender_visual
                .map(|v| bot_palette(v.avatar.tile_color, theme.dark).accent)
                .unwrap_or(theme.primary);
            let copy_txt = msg.text.clone();
            let quote_excerpt = make_quote_excerpt(&msg.text);
            let quote_sender = msg.sender_label.clone();
            let mention_target = sender_visual
                .map(|v| format!("@{} ", v.name))
                .unwrap_or_else(|| format!("@{} ", msg.sender_label));
            let mention_for_avatar = mention_target.clone();
            let b_copy = bridge.clone();

            let md_view = render_bot_markdown_with_tokens(
                &msg.text,
                false,
                known_entities,
                bot_visuals,
                theme,
                appearance,
                bridge.clone(),
            );

            let mut bubble = view()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .max_w(bot_max_w)
                .overflow_hidden()
                .px(px(15.0))
                .py(px(10.0))
                .rounded(px(19.0))
                .bg(theme.bot_bubble_bg)
                .child(md_view);
            if same_as_prev {
                bubble = bubble.rounded_tl(px(7.0));
            }
            if same_as_next {
                bubble = bubble.rounded_bl(px(7.0));
            } else {
                bubble = bubble.rounded_bl(px(5.0));
            }
            bubble = attach_bubble_context_menu(
                bubble,
                msg_key.clone(),
                quote_sender.clone(),
                quote_excerpt.clone(),
                copy_txt.clone(),
                bubble_selections,
                bubble_context_menu,
                bridge,
            );

            let avatar_slot = if !same_as_prev {
                view()
                    .w(px(ROOM_BOT_AVATAR_SIZE))
                    .flex_shrink_0()
                    .pt(px(2.0))
                    .child(
                        button()
                            .on_press(move || {
                                let mut cur = composer_text.get();
                                if !cur.is_empty() && !cur.ends_with(' ') {
                                    cur.push(' ');
                                }
                                cur.push_str(&mention_for_avatar);
                                composer_text.set(cur);
                            })
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.85))
                            .child(render_room_bot_avatar_badge(
                                sender_visual.map(|v| &v.avatar),
                                &msg.sender_label,
                                BotExpressionState::Idle,
                                false,
                                accent,
                                theme,
                            )),
                    )
            } else {
                view().w(px(ROOM_BOT_AVATAR_SIZE)).flex_shrink_0()
            };

            let key_enter = msg_key.clone();
            let key_leave = msg_key.clone();
            let key_op = msg_key.clone();
            let key_pe = msg_key;
            let actions = view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .opacity(move || {
                    if hovered_msg_key.with(|k| k.as_deref() == Some(key_op.as_str())) {
                        0.85_f32
                    } else {
                        0.0_f32
                    }
                })
                .pointer_events(move || {
                    if hovered_msg_key.with(|k| k.as_deref() == Some(key_pe.as_str())) {
                        PointerEvents::Auto
                    } else {
                        PointerEvents::None
                    }
                })
                .transition_all()
                .duration(130.0)
                .hover(|s| s.opacity(1.0))
                .child(icon_btn(
                    icons::reply(),
                    24.0,
                    12.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || reply_quote.set(Some((quote_sender.clone(), quote_excerpt.clone()))),
                ))
                .child(icon_btn(
                    icons::copy(),
                    24.0,
                    12.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || b_copy.send(BotSpaceCommand::CopyText(copy_txt.clone())),
                ));

            let mut col = view().flex_1().min_w(px(0.0)).gap(px(3.0));
            if !same_as_prev {
                let mut header_row = view().flex_row().items_center().gap(px(6.0)).child(
                    button()
                        .on_press(move || {
                            let mut cur = composer_text.get();
                            if !cur.is_empty() && !cur.ends_with(' ') {
                                cur.push(' ');
                            }
                            cur.push_str(&mention_target);
                            composer_text.set(cur);
                        })
                        .pl(px(4.0))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.8))
                        .child(
                            text(msg.sender_label.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent),
                        ),
                );
                if let Some(inst) = msg
                    .sender_instance_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    header_row = header_row.child(
                        view()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded_full()
                            .bg(theme.surface_subtle)
                            .border(px(1.0))
                            .border_color(theme.border_subtle)
                            .child(
                                text(format!("@{inst}"))
                                    .text_size(px(10.0))
                                    .text_color(theme.fg_muted),
                            ),
                    );
                }
                col = col.child(header_row);
            }
            col = col.child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(bubble)
                    .child(actions),
            );

            view()
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .on_mouse_enter(move |_ev: &MouseEvent| {
                    hovered_msg_key.set(Some(key_enter.clone()));
                })
                .on_mouse_leave(move |_ev: &MouseEvent| {
                    if hovered_msg_key.with_untracked(|k| k.as_deref() == Some(key_leave.as_str()))
                    {
                        hovered_msg_key.set(None);
                    }
                })
                .child(avatar_slot)
                .child(col)
        }
    }
}

/// Renders the New Group Chat composer directly inside the center canvas,
/// aligned with the minimalist centered Create Bot Studio aesthetic.
#[allow(clippy::too_many_arguments)]
pub fn render_new_group_composer(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    selected_ids: Signal<Vec<BotId>>,
    selected_remote_refs: Signal<Vec<QualifiedBotRef>>,
    filter_query: Signal<String>,
    group_title: Signal<String>,
    title_focused: Signal<bool>,
    reply_mode: Signal<BotRoomReplyMode>,
) -> impl IntoElement {
    let locale = snap.locale;
    let selected = selected_ids.get();
    let selected_remotes = selected_remote_refs.get();
    let total_selected = selected.len() + selected_remotes.len();
    let query_raw = filter_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let title_raw = group_title.get();
    let is_title_focused = title_focused.get();
    let cur_reply_mode = reply_mode.get();

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let peer_name_by_id: HashMap<&str, &str> = snap
        .peer_instances
        .iter()
        .map(|p| (p.instance_id.as_str(), p.display_name.as_str()))
        .collect();
    let total_remote_bots: usize = snap
        .peer_instances
        .iter()
        .filter_map(|p| snap.remote_peer_bots.get(&p.instance_id))
        .map(Vec::len)
        .sum();
    let total_available = snap.statuses.len() + total_remote_bots;

    let b_close = bridge.clone();
    let b_create = bridge;
    let can_create = total_selected > 0;

    // Live group avatar preview built from currently selected Bots
    let hero_members: Vec<(BotAvatar, BotExpressionState)> = selected
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let hero_stage = if !hero_members.is_empty() {
        view()
            .size(px(88.0))
            .rounded_full()
            .bg(theme.surface_subtle)
            .border_1()
            .border_color(theme.border_subtle)
            .items_center()
            .justify_center()
            .child(bot_group_avatar(
                &hero_members,
                70.0,
                theme.surface_subtle,
                theme.dark,
            ))
    } else {
        view()
            .size(px(80.0))
            .rounded_full()
            .bg(theme.surface_subtle)
            .border_1()
            .border_color(theme.border_subtle)
            .items_center()
            .justify_center()
            .child(
                svg(icons::users())
                    .size(px(28.0))
                    .text_color(theme.fg_muted),
            )
    };

    let subtitle_text = if total_selected == 0 {
        locale
            .tr(
                "Pick Bots to collaborate in one shared thread",
                "选择多位 Bot 加入同一个群聊协作",
                "選擇多位 Bot 加入同一個群聊協作",
            )
            .to_string()
    } else if total_selected == 1 {
        locale
            .tr(
                "1 Bot selected · Add more or create right away",
                "已选 1 位 Bot · 可继续添加或直接创建",
                "已選 1 位 Bot · 可繼續加入或直接建立",
            )
            .to_string()
    } else {
        locale.tr_fmt(
            "{count} Bots selected · First selected leads by default",
            "已选 {count} 位 Bot · 首位默认作为主回复 Bot",
            "已選 {count} 位 Bot · 首位預設作為主回覆 Bot",
            &[("count", total_selected.to_string())],
        )
    };

    // Centered studio-style underline title input with focus-aware centered placeholder
    let mut title_input_wrap = view()
        .relative()
        .w_full()
        .min_h(px(34.0))
        .justify_center()
        .child(
            input()
                .w_full()
                .value(title_raw.clone())
                .caret_color(theme.fg)
                .text_size(px(19.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .text_center()
                .on_focus(move || title_focused.set(true))
                .on_blur(move || title_focused.set(false))
                .on_change(move |v: &str| group_title.set(v.to_string())),
        );
    if title_raw.is_empty() && !is_title_focused {
        title_input_wrap = title_input_wrap.child(
            view()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .pointer_events(PointerEvents::None)
                .child(
                    text(locale.tr(
                        "Group name (optional)",
                        "群聊名称（留空则自动命名）",
                        "群聊名稱（留空則自動命名）",
                    ))
                    .text_size(px(16.0))
                    .text_color(with_alpha(theme.fg_muted, 0.65)),
                ),
        );
    }
    let title_row = view()
        .w_full()
        .max_w(px(360.0))
        .pb(px(6.0))
        .border_b_1()
        .border_color(if is_title_focused {
            theme.border_strong
        } else {
            theme.border
        })
        .child(title_input_wrap);

    // Selected member chips (shown only once at least one Bot is chosen)
    let selected_chips_el = if total_selected == 0 {
        None
    } else {
        let mut chips = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(6.0));
        for (idx, bid) in selected.iter().enumerate() {
            if let Some(st) = status_by_id.get(bid) {
                let pal = bot_palette(st.bot.avatar.tile_color, theme.dark);
                let rm_id = bid.clone();
                let mut chip = button()
                    .on_press(move || {
                        let mut next = selected_ids.get();
                        next.retain(|id| id != &rm_id);
                        selected_ids.set(next);
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(4.0))
                    .pr(px(8.0))
                    .py(px(3.5))
                    .rounded_full()
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(with_alpha(pal.accent, 0.36))
                    .cursor_pointer()
                    .transition_all()
                    .duration(130.0)
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(bot_avatar_circle(
                        &st.bot.avatar,
                        st.expression,
                        20.0,
                        theme.dark,
                        false,
                    ))
                    .child(
                        text(st.bot.name.clone())
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    );
                if idx == 0 && total_selected > 1 {
                    chip = chip.child(
                        view()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded_full()
                            .bg(pal.soft_tint)
                            .child(
                                text(locale.tr("Lead", "主回复", "主回覆"))
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(pal.accent),
                            ),
                    );
                }
                chip = chip.child(
                    svg(icons::x_mark())
                        .size(px(11.0))
                        .text_color(theme.fg_muted),
                );
                chips = chips.child(chip);
            }
        }
        for remote in &selected_remotes {
            let inst_id = remote.instance_id.clone().unwrap_or_default();
            let peer_label = peer_name_by_id
                .get(inst_id.as_str())
                .copied()
                .unwrap_or(inst_id.as_str());
            let bot_label = remote
                .cached_name
                .clone()
                .unwrap_or_else(|| remote.bot_id.as_str().to_string());
            let rm_inst = remote.instance_id.clone();
            let rm_bot = remote.bot_id.clone();
            chips = chips.child(
                button()
                    .on_press(move || {
                        let mut next = selected_remote_refs.get();
                        next.retain(|r| !(r.instance_id == rm_inst && r.bot_id == rm_bot));
                        selected_remote_refs.set(next);
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .pl(px(8.0))
                    .pr(px(8.0))
                    .py(px(3.5))
                    .rounded_full()
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(with_alpha(theme.primary, 0.36))
                    .cursor_pointer()
                    .transition_all()
                    .duration(130.0)
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(bot_label)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(format!("@{peer_label}"))
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        svg(icons::x_mark())
                            .size(px(11.0))
                            .text_color(theme.fg_muted),
                    ),
            );
        }
        Some(chips)
    };

    // Quiet Reply Mode selector pills matching studio.rs's calm pill strip
    let mode_options: [(BotRoomReplyMode, &str); 3] = [
        (
            BotRoomReplyMode::DefaultBot,
            locale.tr("Lead Bot", "默认主 Bot", "預設主 Bot"),
        ),
        (
            BotRoomReplyMode::All,
            locale.tr("All Bots", "全员回复", "全員回覆"),
        ),
        (
            BotRoomReplyMode::MentionsOnly,
            locale.tr("@Mentions only", "仅 @提及时回复", "僅 @提及時回覆"),
        ),
    ];
    let mut mode_pills = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(7.0));
    for (mode, label) in mode_options {
        let is_active = cur_reply_mode == mode;
        mode_pills = mode_pills.child(
            button()
                .on_press(move || reply_mode.set(mode))
                .h(px(28.0))
                .px(px(11.0))
                .rounded_full()
                .bg(if is_active {
                    theme.surface_active
                } else {
                    theme.surface_subtle
                })
                .border_1()
                .border_color(if is_active {
                    theme.border_strong
                } else {
                    theme.border_subtle
                })
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .transition_all()
                .duration(130.0)
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    text(label)
                        .text_size(px(11.5))
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_active {
                            theme.fg
                        } else {
                            theme.fg_secondary
                        }),
                ),
        );
    }

    let mode_caption = match cur_reply_mode {
        BotRoomReplyMode::DefaultBot => locale.tr(
            "Default Bot replies unless you @mention another Bot.",
            "默认由首位主 Bot 回复，也可随时 @其他 Bot 接力。",
            "預設由首位主 Bot 回覆，也可隨時 @其他 Bot 接力。",
        ),
        BotRoomReplyMode::All => locale.tr(
            "All selected Bots reply together on every message.",
            "每条消息都会广播给群内所有 Bot 一同回复。",
            "每條訊息都會廣播給群內所有 Bot 一同回覆。",
        ),
        BotRoomReplyMode::MentionsOnly => locale.tr(
            "Bots stay quiet until explicitly @mentioned.",
            "群内 Bot 默认保持安静，仅在被 @提及时回复。",
            "群內 Bot 預設保持安靜，僅在被 @提及時回覆。",
        ),
    };

    let reply_mode_block = view()
        .w_full()
        .items_center()
        .gap(px(6.0))
        .child(mode_pills)
        .child(
            text(mode_caption)
                .text_size(px(11.5))
                .text_color(with_alpha(theme.fg_muted, 0.85))
                .text_center(),
        );

    // Selectable Bot rows inside a clean studio surface card (Local + Remote grouped by instance)
    let mut picker_rows = view().w_full().gap(px(5.0));
    let mut matched_count = 0usize;
    let has_remote_groups = total_remote_bots > 0;
    let matching_local: Vec<&BotStatusSnapshot> = snap
        .statuses
        .iter()
        .filter(|st| {
            query.is_empty()
                || st.bot.name.to_ascii_lowercase().contains(&query)
                || st.bot.description.to_ascii_lowercase().contains(&query)
        })
        .collect();
    if has_remote_groups && !matching_local.is_empty() {
        picker_rows = picker_rows.child(
            view().w_full().px(px(6.0)).pt(px(2.0)).pb(px(1.0)).child(
                text(locale.tr("This Instance", "当前实例", "目前實例"))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg_muted),
            ),
        );
    }
    for st in matching_local {
        matched_count += 1;
        let is_sel = selected.contains(&st.bot.id);
        let pal = bot_palette(st.bot.avatar.tile_color, theme.dark);
        let toggle_id = st.bot.id.clone();

        picker_rows = picker_rows.child(
            button()
                .on_press(move || {
                    let mut next = selected_ids.get();
                    if let Some(pos) = next.iter().position(|id| id == &toggle_id) {
                        next.remove(pos);
                    } else {
                        next.push(toggle_id.clone());
                    }
                    selected_ids.set(next);
                })
                .w_full()
                .px(px(11.0))
                .py(px(8.5))
                .rounded(px(12.0))
                .bg(if is_sel {
                    theme.surface_card
                } else {
                    rgba(0x00000000).into()
                })
                .border_1()
                .border_color(if is_sel {
                    with_alpha(pal.accent, 0.42)
                } else {
                    rgba(0x00000000).into()
                })
                .flex_row()
                .items_center()
                .gap(px(11.0))
                .cursor_pointer()
                .transition_all()
                .duration(130.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(bot_avatar_circle(
                    &st.bot.avatar,
                    st.expression,
                    36.0,
                    theme.dark,
                    false,
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(st.bot.name.clone())
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(
                                if st.bot.description.trim().is_empty() {
                                    locale.tr("Specialist Bot", "专属 Bot", "專屬 Bot")
                                } else {
                                    st.bot.description.as_str()
                                }
                                .to_string(),
                            )
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                        ),
                )
                .child(
                    view()
                        .size(px(20.0))
                        .rounded_full()
                        .bg(if is_sel {
                            pal.accent
                        } else {
                            rgba(0x00000000).into()
                        })
                        .border_1()
                        .border_color(if is_sel {
                            pal.accent
                        } else {
                            theme.border_strong
                        })
                        .items_center()
                        .justify_center()
                        .child(when(
                            move || is_sel,
                            move || {
                                svg(icons::check())
                                    .size(px(11.5))
                                    .text_color(contrast_fg(pal.accent))
                            },
                        )),
                ),
        );
    }

    for peer in &snap.peer_instances {
        let Some(peer_bots) = snap.remote_peer_bots.get(&peer.instance_id) else {
            continue;
        };
        let matching_remote: Vec<_> = peer_bots
            .iter()
            .filter(|pb| {
                query.is_empty()
                    || pb.name.to_ascii_lowercase().contains(&query)
                    || pb.description.to_ascii_lowercase().contains(&query)
                    || peer.display_name.to_ascii_lowercase().contains(&query)
            })
            .collect();
        if matching_remote.is_empty() {
            continue;
        }
        picker_rows = picker_rows.child(
            view()
                .w_full()
                .px(px(6.0))
                .pt(px(8.0))
                .pb(px(1.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(view().size(px(6.5)).rounded_full().bg(if peer.online {
                    theme.success
                } else {
                    theme.fg_muted
                }))
                .child(
                    text(peer.display_name.clone())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr("Remote", "远程", "遠端"))
                        .text_size(px(9.5))
                        .text_color(with_alpha(theme.fg_muted, 0.72)),
                ),
        );
        for pb in matching_remote {
            matched_count += 1;
            let inst_id = peer.instance_id.clone();
            let pb_bot_id = pb.bot_id.clone();
            let pb_name = pb.name.clone();
            let is_sel = selected_remotes.iter().any(|r| {
                r.instance_id.as_deref() == Some(inst_id.as_str()) && r.bot_id == pb_bot_id
            });
            let toggle_inst = inst_id.clone();
            let toggle_bot = pb_bot_id.clone();
            let toggle_name = pb_name.clone();
            let accent = theme.primary;

            picker_rows = picker_rows.child(
                button()
                    .on_press(move || {
                        let mut next = selected_remote_refs.get();
                        if let Some(pos) = next.iter().position(|r| {
                            r.instance_id.as_deref() == Some(toggle_inst.as_str())
                                && r.bot_id == toggle_bot
                        }) {
                            next.remove(pos);
                        } else {
                            next.push(QualifiedBotRef::remote(
                                toggle_inst.clone(),
                                toggle_bot.clone(),
                                Some(toggle_name.clone()),
                            ));
                        }
                        selected_remote_refs.set(next);
                    })
                    .w_full()
                    .px(px(11.0))
                    .py(px(8.5))
                    .rounded(px(12.0))
                    .bg(if is_sel {
                        theme.surface_card
                    } else {
                        rgba(0x00000000).into()
                    })
                    .border_1()
                    .border_color(if is_sel {
                        with_alpha(accent, 0.42)
                    } else {
                        rgba(0x00000000).into()
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(11.0))
                    .cursor_pointer()
                    .transition_all()
                    .duration(130.0)
                    .ease_out()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        view()
                            .size(px(36.0))
                            .rounded_full()
                            .bg(with_alpha(accent, 0.14))
                            .border_1()
                            .border_color(with_alpha(accent, 0.30))
                            .items_center()
                            .justify_center()
                            .child(
                                text(
                                    pb_name
                                        .chars()
                                        .next()
                                        .map(|c| c.to_uppercase().to_string())
                                        .unwrap_or_else(|| "B".to_string()),
                                )
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent),
                            ),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        text(pb_name)
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    )
                                    .child(
                                        text(format!("@{}", peer.display_name))
                                            .text_size(px(10.5))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                    ),
                            )
                            .child(
                                text(
                                    if pb.description.trim().is_empty() {
                                        locale.tr("Remote Bot", "远程 Bot", "遠端 Bot")
                                    } else {
                                        pb.description.as_str()
                                    }
                                    .to_string(),
                                )
                                .text_size(px(11.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                            ),
                    )
                    .child(
                        view()
                            .size(px(20.0))
                            .rounded_full()
                            .bg(if is_sel {
                                accent
                            } else {
                                rgba(0x00000000).into()
                            })
                            .border_1()
                            .border_color(if is_sel { accent } else { theme.border_strong })
                            .items_center()
                            .justify_center()
                            .child(when(
                                move || is_sel,
                                move || {
                                    svg(icons::check())
                                        .size(px(11.5))
                                        .text_color(contrast_fg(accent))
                                },
                            )),
                    ),
            );
        }
    }

    if matched_count == 0 {
        picker_rows = picker_rows.child(
            view().w_full().py(px(18.0)).items_center().child(
                text(locale.tr("No matching Bots", "没有匹配的 Bot", "沒有符合的 Bot"))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
            ),
        );
    }

    let picker_card = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(16.0))
        .bg(theme.surface_subtle)
        .border_1()
        .border_color(theme.border_subtle)
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(34.0))
                        .px(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.canvas_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            svg(icons::search())
                                .size(px(13.0))
                                .flex_shrink_0()
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            input()
                                .flex_1()
                                .min_w(px(0.0))
                                .value(query_raw)
                                .placeholder(locale.tr(
                                    "Filter bots to add…",
                                    "筛选要加入群聊的 Bot…",
                                    "篩選要加入群聊的 Bot…",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.fg)
                                .text_size(px(12.5))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| filter_query.set(v.to_string())),
                        ),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .h(px(26.0))
                        .px(px(9.0))
                        .rounded_full()
                        .bg(theme.surface_card)
                        .items_center()
                        .justify_center()
                        .child(
                            text(format!("{}/{}", total_selected, total_available))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(picker_rows);

    // Centered monochrome studio primary pill CTA
    let selected_for_create = selected.clone();
    let member_refs_for_create = if selected_remotes.is_empty() {
        None
    } else {
        let mut refs: Vec<QualifiedBotRef> = selected
            .iter()
            .map(|id| QualifiedBotRef {
                instance_id: None,
                bot_id: id.clone(),
                cached_name: status_by_id.get(id).map(|s| s.bot.name.clone()),
            })
            .collect();
        refs.extend(selected_remotes.iter().cloned());
        Some(refs)
    };
    let title_for_create = title_raw;
    let cta_label = if total_selected == 0 {
        locale
            .tr("Create Group", "创建群聊", "建立群聊")
            .to_string()
    } else {
        locale.tr_fmt(
            "Create Group ({count})",
            "创建群聊 ({count})",
            "建立群聊 ({count})",
            &[("count", total_selected.to_string())],
        )
    };
    let mut create_cta = button()
        .disabled(!can_create)
        .on_press(move || {
            let lead = selected_for_create.first().cloned();
            b_create.send(BotSpaceCommand::CreateRoom {
                title: title_for_create.trim().to_string(),
                member_bot_ids: selected_for_create.clone(),
                member_refs: member_refs_for_create.clone(),
                lead_bot_id: lead,
                reply_mode: Some(cur_reply_mode),
            });
            selected_ids.set(Vec::new());
            selected_remote_refs.set(Vec::new());
            filter_query.set(String::new());
            group_title.set(String::new());
            title_focused.set(false);
            reply_mode.set(BotRoomReplyMode::DefaultBot);
        })
        .h(px(44.0))
        .px(px(28.0))
        .rounded_full()
        .bg(if can_create {
            theme.primary
        } else {
            theme.surface_subtle
        })
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .transition_all()
        .duration(150.0)
        .child(
            svg(icons::users())
                .size(px(15.0))
                .text_color(if can_create {
                    theme.primary_fg
                } else {
                    theme.fg_muted
                }),
        )
        .child(
            text(cta_label)
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if can_create {
                    theme.primary_fg
                } else {
                    theme.fg_muted
                }),
        );
    if can_create {
        create_cta = create_cta
            .shadow_sm()
            .cursor_pointer()
            .hover(move |s| s.bg(theme.primary_hover).scale(1.02))
            .active(|s| s.scale(0.97));
    }

    let mut content_col = view()
        .w_full()
        .max_w(px(560.0))
        .px(px(24.0))
        .pt(px(18.0))
        .pb(px(40.0))
        .items_center()
        .gap(px(18.0))
        .child(hero_stage)
        .child(
            view()
                .w_full()
                .items_center()
                .gap(px(5.0))
                .child(
                    text(locale.tr("New Group Chat", "新建群聊", "新建群聊"))
                        .text_size(px(24.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .text_center(),
                )
                .child(
                    text(subtitle_text)
                        .text_size(px(12.5))
                        .text_color(theme.fg_muted)
                        .text_center(),
                ),
        )
        .child(title_row);

    if let Some(chips) = selected_chips_el {
        content_col = content_col.child(chips);
    }

    content_col = content_col
        .child(reply_mode_block)
        .child(picker_card)
        .child(view().pt(px(4.0)).child(create_cta));

    let topbar = view()
        .w_full()
        .h(px(48.0))
        .px(px(18.0))
        .flex_row()
        .items_center()
        .justify_end()
        .child(icon_btn(
            icons::x_mark(),
            32.0,
            16.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || b_close.send(BotSpaceCommand::CloseSubView),
        ));

    view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .child(topbar)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(view().w_full().items_center().child(content_col)),
        )
}

fn render_time_divider(ts_ms: i64, theme: SpaceTheme) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .justify_center()
        .py(px(4.0))
        .child(
            text(format_time_hm(ts_ms))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        )
}

fn render_inline_bot_event_pill(
    event: &BotTimelineEventPayload,
    target_visual: Option<&BotVisualRef>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    inspector_open: Signal<bool>,
    inspector_tab: Signal<usize>,
) -> impl IntoElement {
    let bot_name = event
        .bot_name
        .as_deref()
        .or_else(|| target_visual.map(|v| v.name.as_str()))
        .unwrap_or("Bot");

    let (icon_src, label, is_routine) = match event.kind {
        BotTimelineEventKind::CreatedBot => (
            icons::sparkles(),
            locale.tr_fmt(
                "Created bot {name}",
                "已创建 Bot · {name}",
                "已建立 Bot · {name}",
                &[("name", bot_name.to_string())],
            ),
            false,
        ),
        BotTimelineEventKind::MessagedBot => (
            icons::message_circle(),
            locale.tr_fmt(
                "Messaged {name}",
                "已向 {name} 发送消息",
                "已向 {name} 傳送訊息",
                &[("name", bot_name.to_string())],
            ),
            false,
        ),
        BotTimelineEventKind::MessageFromBot => (
            icons::message_circle(),
            locale.tr_fmt(
                "Message from {name}",
                "收到来自 {name} 的消息",
                "收到來自 {name} 的訊息",
                &[("name", bot_name.to_string())],
            ),
            false,
        ),
        BotTimelineEventKind::CreatedRoutine => {
            let title = event.title.as_deref().unwrap_or("Routine");
            (
                icons::clock(),
                locale.tr_fmt(
                    "Created routine · {title}",
                    "已创建例行任务 · {title}",
                    "已建立例行任務 · {title}",
                    &[("title", title.to_string())],
                ),
                true,
            )
        }
        BotTimelineEventKind::RunningRoutine => {
            let title = event.title.as_deref().unwrap_or("Routine");
            (
                icons::clock(),
                locale.tr_fmt(
                    "Running routine · {title}",
                    "正在执行例行任务 · {title}",
                    "正在執行例行任務 · {title}",
                    &[("title", title.to_string())],
                ),
                true,
            )
        }
        BotTimelineEventKind::UpdatedAvatar => (
            icons::sparkles(),
            locale.tr_fmt(
                "Updated {name}'s avatar",
                "已更新 {name} 的形象",
                "已更新 {name} 的形象",
                &[("name", bot_name.to_string())],
            ),
            true,
        ),
        BotTimelineEventKind::ContextReset => (
            icons::refresh_cw(),
            locale
                .tr("Context reset", "上下文已重置", "上下文已重設")
                .to_string(),
            false,
        ),
    };

    let target_bot_id = event.bot_id.clone();
    let b_click = bridge.clone();

    view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .justify_center()
        .child(
            button()
                .on_press(move || {
                    if is_routine {
                        inspector_open.set(true);
                        inspector_tab.set(0);
                    } else if let Some(bid) = &target_bot_id {
                        b_click.send(BotSpaceCommand::SelectBot(bid.clone()));
                    }
                })
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .max_w(relative(1.0))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .px(px(12.0))
                .py(px(5.0))
                .rounded_full()
                .bg(theme.surface_card)
                .shadow_2xs()
                .cursor_pointer()
                .transition_all()
                .duration(140.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(if let Some(vis) = target_visual {
                    view().flex_shrink_0().child(bot_avatar_circle(
                        &vis.avatar,
                        BotExpressionState::Idle,
                        18.0,
                        theme.dark,
                        false,
                    ))
                } else {
                    view()
                        .flex_shrink_0()
                        .child(svg(icon_src).size(px(13.0)).text_color(theme.primary))
                })
                .child(
                    text(label)
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                ),
        )
}

fn direct_reset_busy_error_message(locale: BotSpaceLocale) -> &'static str {
    locale.tr(
        "Please use /stop to stop the current reply before resetting context.",
        "请先使用 /stop 停止当前回复后再重置上下文。",
        "請先使用 /stop 停止目前回覆後再重設上下文。",
    )
}

fn room_reset_unsupported_error_message(locale: BotSpaceLocale) -> &'static str {
    locale.tr(
        "/reset is only available in direct Bot chats.",
        "/reset 仅支持在 Bot 直聊中使用。",
        "/reset 僅支援在 Bot 直聊中使用。",
    )
}

fn has_direct_blocking_input(
    timeline: &[TimelineItem],
    status: Option<&BotStatusSnapshot>,
    active_session_id: Option<&VibexSessionId>,
) -> bool {
    let elicitation_resolutions: HashMap<&str, &ElicitationResolution> = timeline
        .iter()
        .filter_map(|item| match &item.payload {
            TimelinePayload::ElicitationResolution(res) => Some((res.request_id.as_str(), res)),
            _ => None,
        })
        .collect();
    let has_pending_elicitation = timeline.iter().any(|item| {
        matches!(
            &item.payload,
            TimelinePayload::ElicitationRequest(req)
                if req.status == vibex_core::ElicitationRequestStatus::Pending
                    && !elicitation_resolutions.contains_key(req.id.as_str())
        )
    });
    if has_pending_elicitation {
        return true;
    }
    let resolved_ui_surfaces = resolve_session_ui_surfaces(timeline);
    if resolved_ui_surfaces
        .values()
        .any(|surface| surface.is_blocking() && !surface.is_settled())
    {
        return true;
    }
    status.is_some_and(|st| {
        st.needs_you.iter().any(|entry| {
            entry.approval_request_id.is_some()
                && active_session_id.is_none_or(|sid| &entry.session_id == sid)
        })
    })
}

fn is_direct_slash_busy(snap: &BotSpaceSnapshot, bot_id: &BotId, base_generating: bool) -> bool {
    if base_generating {
        return true;
    }
    let active_sid = snap.active_session_id_for(bot_id);
    let status = snap.statuses.iter().find(|s| &s.bot.id == bot_id);
    status.is_some_and(|st| snap.is_direct_session_busy_for_reset(bot_id, active_sid.as_ref(), st))
        || has_direct_blocking_input(&snap.direct_timeline, status, active_sid.as_ref())
}

/// Renders a hairline context-reset boundary divider inside the direct chat
/// stream. When `is_pending` is `true`, displays the pending lazy-reset message
/// alongside a lightweight Undo action while `on_undo` is `Some` (or without
/// Undo while the first post-reset send is optimistically in flight); when
/// `false`, renders the static historical milestone without Undo.
fn render_context_reset_divider(
    is_pending: bool,
    on_undo: Option<Rc<dyn Fn()>>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
) -> impl IntoElement {
    let label = if is_pending {
        locale.tr(
            "Context will reset on next message",
            "上下文将在下条消息重置",
            "上下文將於下則訊息重設",
        )
    } else {
        locale.tr("Context reset", "上下文已重置", "上下文已重設")
    };
    let line_color = if is_pending {
        theme.border
    } else {
        theme.border_subtle
    };
    let label_color = if is_pending {
        theme.fg_secondary
    } else {
        theme.fg_muted
    };

    let mut center = view()
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(3.5))
        .rounded_full()
        .bg(if is_pending {
            theme.surface_subtle
        } else {
            with_alpha(theme.surface_subtle, 0.0)
        })
        .border_1()
        .border_color(if is_pending {
            theme.border_subtle
        } else {
            with_alpha(theme.border_subtle, 0.0)
        })
        .child(
            svg(icons::refresh_cw())
                .size(px(11.0))
                .flex_shrink_0()
                .text_color(label_color),
        )
        .child(
            text(label)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .truncate()
                .text_size(px(11.0))
                .font_weight(if is_pending {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(label_color),
        );

    if let Some(undo_cb) = on_undo {
        center = center.child(
            button()
                .on_press(move || undo_cb())
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(3.5))
                .px(px(7.0))
                .py(px(2.0))
                .rounded_full()
                .bg(theme.surface_card)
                .border_1()
                .border_color(theme.border)
                .cursor_pointer()
                .transition_all()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .active(|s| s.scale(0.97))
                .child(
                    svg(icons::undo_ccw())
                        .size(px(10.5))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    text(locale.tr("Undo", "撤销", "撤銷"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                ),
        );
    }

    view()
        .w_full()
        .min_w(px(0.0))
        .py(px(12.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(view().flex_1().h(px(1.0)).bg(line_color))
        .child(center)
        .child(view().flex_1().h(px(1.0)).bg(line_color))
}

fn format_live_summary_duration(duration_ms: u64) -> String {
    let total_secs = duration_ms / 1_000;
    if total_secs < 60 {
        format!("{total_secs}s")
    } else if total_secs < 3_600 {
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        if secs == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m {secs:02}s")
        }
    } else {
        let hrs = total_secs / 3_600;
        let mins = (total_secs % 3_600) / 60;
        format!("{hrs}h {mins:02}m")
    }
}

fn live_summary_mode_label(mode: BotLiveCoPilotMode, locale: BotSpaceLocale) -> &'static str {
    match mode {
        BotLiveCoPilotMode::Guide => locale.tr("Guide", "指导", "指導"),
        BotLiveCoPilotMode::CoOp => locale.tr("Co-op", "协同", "協同"),
        BotLiveCoPilotMode::Demonstrate => locale.tr("Demonstrate", "示范", "示範"),
    }
}

fn live_summary_end_reason_label(end_reason: &str, locale: BotSpaceLocale) -> Option<&'static str> {
    if end_reason == bot_live_codes::IDLE_TIMEOUT {
        Some(locale.tr("Idle timeout", "空闲断开", "閒置中斷"))
    } else if end_reason == "handover" {
        Some(locale.tr("Handed over", "已移交", "已移交"))
    } else if end_reason == bot_live_codes::HARD_STOPPED {
        Some(locale.tr("Stopped", "已急停", "已急停"))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn render_live_copilot_summary_card(
    item_id: &str,
    summary: &BotLiveSummary,
    current_bot_id: &BotId,
    pal: BotPalette,
    max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    collapsed_set: Signal<HashSet<String>>,
) -> impl IntoElement {
    let is_collapsed = collapsed_set.with(|set| set.contains(item_id));
    let toggle_id = item_id.to_string();
    let title = locale.tr("Live co-pilot summary", "实时协同摘要", "即時協同摘要");
    let mode_label = live_summary_mode_label(summary.mode, locale);
    let duration_label = format_live_summary_duration(summary.duration_ms);
    let actions_label = locale.tr_fmt(
        "{count} actions",
        "{count} 步操作",
        "{count} 步操作",
        &[("count", summary.action_count.to_string())],
    );
    let end_reason_badge = live_summary_end_reason_label(&summary.end_reason, locale);

    let mut header_meta = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
        .child(badge_pill(mode_label, pal.accent, pal.soft_tint))
        .child(badge_pill(
            duration_label,
            theme.fg_secondary,
            theme.surface_subtle,
        ))
        .child(badge_pill(
            actions_label,
            theme.fg_secondary,
            theme.surface_subtle,
        ));
    if let Some(reason_text) = end_reason_badge {
        header_meta = header_meta.child(badge_pill(
            reason_text,
            theme.warning,
            with_alpha(theme.warning, 0.14),
        ));
    }

    let header = button()
        .on_press(move || {
            let key = toggle_id.clone();
            collapsed_set.update(move |set| {
                if !set.remove(&key) {
                    set.insert(key);
                }
            });
        })
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(9.0))
        .cursor_pointer()
        .hover(move |s| s.bg(theme.surface_hover))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(7.0))
                .child(
                    svg(icons::laptop())
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(pal.accent),
                )
                .child(
                    text(title)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(header_meta),
        )
        .child(
            svg(if is_collapsed {
                icons::chevron_down()
            } else {
                icons::chevron_up()
            })
            .size(px(13.0))
            .flex_shrink_0()
            .text_color(theme.fg_muted),
        );

    let mut content_col = view().flex_1().min_w(px(0.0)).child(header);

    if !is_collapsed {
        let mut body = view()
            .w_full()
            .min_w(px(0.0))
            .px(px(12.0))
            .pb(px(10.0))
            .gap(px(5.0))
            .border_t(px(1.0))
            .border_color(theme.border_subtle)
            .pt(px(8.0));

        for bullet in summary.bullets.iter().take(5) {
            body = body.child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_start()
                    .gap(px(7.0))
                    .child(
                        view()
                            .mt(px(6.0))
                            .size(px(4.5))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(pal.accent),
                    )
                    .child(
                        text(bullet.clone())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.5))
                            .line_height(LineHeight::Multiple(1.45))
                            .text_color(theme.fg_secondary),
                    ),
            );
        }

        let action_btn = |icon_src: nsh_core::element::ImageSrc,
                          label: &'static str,
                          accent_fg: Hsla,
                          bg: Hsla,
                          hover_bg: Hsla,
                          on_press: Box<dyn Fn() + 'static>| {
            button()
                .on_press(on_press)
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(8.0))
                .bg(bg)
                .border_1()
                .border_color(theme.border_subtle)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .child(
                    svg(icon_src)
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(accent_fg),
                )
                .child(
                    text(label)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
        };

        let mut footer = view()
            .w_full()
            .pt(px(6.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));

        // 1. View desktop action audit ledger (Computer Panel).
        {
            let b = bridge.clone();
            footer = footer.child(action_btn(
                icons::clipboard_list(),
                locale.tr("View ledger", "查看账本", "檢視帳本"),
                theme.fg_secondary,
                theme.surface_subtle,
                theme.surface_hover,
                Box::new(move || b.send(BotSpaceCommand::OpenComputerPanel)),
            ));
        }

        // 2. Open linked Worker session when delegated work exists.
        if let Some(worker_sid) = summary.linked_worker_sessions.first().cloned() {
            let b = bridge.clone();
            footer = footer.child(action_btn(
                icons::terminal(),
                locale.tr("Open Worker", "打开 Worker", "開啟 Worker"),
                pal.accent,
                theme.surface_subtle,
                theme.surface_hover,
                Box::new(move || b.send(BotSpaceCommand::OpenWorkerSession(worker_sid.clone()))),
            ));
        }

        // 3. Undo owner-confirmed memory saved during this live session.
        if let Some(journal_id) = summary.memory_journal_ids.first().cloned() {
            let b = bridge.clone();
            let bid = current_bot_id.clone();
            footer = footer.child(action_btn(
                icons::undo_ccw(),
                locale.tr("Undo memory", "撤销记忆", "撤銷記憶"),
                theme.warning,
                theme.surface_subtle,
                theme.surface_hover,
                Box::new(move || {
                    b.send(BotSpaceCommand::UndoMemory {
                        bot_id: bid.clone(),
                        journal_id: journal_id.clone(),
                    });
                }),
            ));
        }

        // 4. Resume Live Co-Pilot session with this Bot.
        {
            let b = bridge.clone();
            let bid = current_bot_id.clone();
            footer = footer.child(action_btn(
                icons::mic(),
                locale.tr("Resume live", "继续协同", "繼續協同"),
                pal.accent,
                pal.soft_tint,
                with_alpha(pal.accent, 0.22),
                Box::new(move || {
                    b.send(BotSpaceCommand::OpenLiveCoPilot {
                        bot_id: bid.clone(),
                    });
                }),
            ));
        }

        body = body.child(footer);
        content_col = content_col.child(body);
    }

    view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .justify_start()
        .child(
            view()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .w_full()
                .max_w(max_w)
                .flex_row()
                .items_stretch()
                .rounded(px(14.0))
                .bg(theme.surface_card)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .child(view().w(px(2.0)).flex_shrink_0().bg(pal.accent))
                .child(content_col),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_inline_avatar_updated_card(
    item_id: &str,
    event: &BotTimelineEventPayload,
    current_bot_id: &BotId,
    target_visual: Option<&BotVisualRef>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    inspector_open: Signal<bool>,
    inspector_tab: Signal<usize>,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let is_self = event.bot_id.as_ref().is_none_or(|id| id == current_bot_id);
    let bot_name = event
        .bot_name
        .as_deref()
        .or_else(|| target_visual.map(|v| v.name.as_str()))
        .unwrap_or("Bot");

    let avatar = event
        .avatar
        .clone()
        .or_else(|| target_visual.map(|v| v.avatar.clone()))
        .unwrap_or_default();
    let pal = bot_palette(avatar.tile_color, theme.dark);
    let live_key = format!("timeline-avatar:{item_id}:v{}", avatar.revision);

    let heading = if is_self {
        locale
            .tr("Updated avatar", "已更新形象", "已更新形象")
            .to_string()
    } else {
        locale.tr_fmt(
            "Updated {name}'s avatar",
            "已更新 {name} 的形象",
            "已更新 {name} 的形象",
            &[("name", bot_name.to_string())],
        )
    };

    let (shape_title, kind_badge) = match &avatar.kind {
        BotAvatarKind::Silhouette { spec } => (
            spec.name.clone(),
            locale.tr("3D Silhouette", "3D 轮廓", "3D 輪廓"),
        ),
        BotAvatarKind::Emoji { emoji } => (emoji.clone(), locale.tr("Emoji", "表情", "表情")),
        BotAvatarKind::CustomImage { .. } => (
            event.title.clone().unwrap_or_else(|| {
                locale
                    .tr("Custom image", "自定义图片", "自訂圖片")
                    .to_string()
            }),
            locale.tr("Image", "图片", "圖片"),
        ),
    };

    let color_label = avatar_color_label(avatar.tile_color, theme.dark, locale);
    let rev_label = format!("v{}", avatar.revision);
    let peer_bot_id = (!is_self).then(|| event.bot_id.clone()).flatten();
    let b_click = bridge.clone();

    view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .justify_center()
        .py(px(2.0))
        .child(
            button()
                .on_press(move || {
                    avatar_clock.trigger_happy();
                    if let Some(bid) = &peer_bot_id {
                        b_click.send(BotSpaceCommand::SelectBot(bid.clone()));
                    }
                    inspector_open.set(true);
                    inspector_tab.set(0);
                })
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .max_w(px(368.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(16.0))
                .bg(theme.surface_card)
                .shadow_2xs()
                .cursor_pointer()
                .transition_all()
                .duration(140.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(view().flex_shrink_0().child(bot_avatar_live_passive(
                    &live_key,
                    &avatar,
                    BotExpressionState::Idle,
                    56.0,
                    theme.dark,
                    false,
                    avatar_clock,
                )))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(3.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(svg(icons::sparkles()).size(px(12.0)).text_color(pal.accent))
                                .child(
                                    text(heading)
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_muted),
                                ),
                        )
                        .child(
                            text(shape_title)
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(view().size(px(8.0)).rounded_full().bg(pal.accent))
                                        .child(
                                            text(color_label)
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg_secondary),
                                        ),
                                )
                                .child(badge_pill(kind_badge, pal.soft_tint, pal.accent))
                                .child(
                                    text(rev_label)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_muted),
                                ),
                        ),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(14.0))
                        .text_color(theme.fg_muted),
                ),
        )
}

#[cfg(test)]
mod tests {
    use vibex_core::{
        AgentMessageDeltaPayload, AgentMessagePayload, AgentMessagePhase, TimelineItem,
        TimelineItemId, TimelineItemKind, TimelinePayload, TimelinePayloadDepth,
        TimelineRedactionState, TimelineSource, UserMessagePayload, VibexSessionId,
    };

    use super::{
        BotComposerDensity, BotComposerDensityPref, BotComposerGeometry, DirectEntryKind,
        DirectRenderEntry, bot_composer_density, bot_composer_slim_input_width,
        bot_composer_wrapped_rows_with, collect_direct_chat_entries, compose_with_quote,
        make_quote_excerpt,
    };

    fn make_item(seq: i64, ts_ms: i64, payload: TimelinePayload) -> TimelineItem {
        let kind = match &payload {
            TimelinePayload::UserMessage(_) => TimelineItemKind::UserMessage,
            TimelinePayload::AgentMessageDelta(_) => TimelineItemKind::AgentMessageDelta,
            TimelinePayload::AgentMessage(_) => TimelineItemKind::AgentMessage,
            _ => TimelineItemKind::SystemNotice,
        };
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: VibexSessionId::new(),
            sequence: seq,
            timestamp_ms: ts_ms,
            source: TimelineSource::Agent,
            kind,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Summary,
            payload,
        }
    }

    #[test]
    fn quote_excerpt_collapses_whitespace_and_truncates_unicode_safely() {
        assert_eq!(make_quote_excerpt("  hello\n\tworld  "), "hello world");
        let long_cjk = "你好世界".repeat(40);
        let excerpt = make_quote_excerpt(&long_cjk);
        assert!(excerpt.ends_with('…'));
        assert_eq!(excerpt.chars().count(), 109);
    }

    #[test]
    fn compose_with_quote_formats_sender_and_falls_back_cleanly() {
        assert_eq!(
            compose_with_quote("  sounds good ", Some(("Grok".into(), "Ship it".into()))),
            "> Grok: Ship it\n\nsounds good"
        );
        assert_eq!(
            compose_with_quote("plain reply", Some(("Grok".into(), "   ".into()))),
            "plain reply"
        );
        assert_eq!(compose_with_quote("  hi  ", None), "hi");
    }

    #[test]
    fn direct_chat_coalesces_streaming_deltas_and_replaces_when_final_arrives() {
        let streaming_timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "hi".into(),
                    ..Default::default()
                }),
            ),
            make_item(
                2,
                1_100,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "thinking...".into(),
                    chunk_index: 0,
                    phase: Some(AgentMessagePhase::Commentary),
                }),
            ),
            make_item(
                3,
                1_200,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "Hello".into(),
                    chunk_index: 1,
                    phase: Some(AgentMessagePhase::FinalAnswer),
                }),
            ),
            make_item(
                4,
                1_250,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: " world!".into(),
                    chunk_index: 2,
                    phase: Some(AgentMessagePhase::FinalAnswer),
                }),
            ),
        ];

        let (entries, active) = collect_direct_chat_entries(&streaming_timeline);
        assert!(active);
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            DirectRenderEntry::TimelineItem {
                orig_idx: 0,
                kind: DirectEntryKind::User,
                ts_ms: 1_000,
            }
        );
        assert_eq!(
            entries[1],
            DirectRenderEntry::StreamingBot {
                text: "Hello world!".into(),
                ts_ms: 1_200,
            }
        );

        let mut finalized = streaming_timeline;
        finalized.push(make_item(
            5,
            1_300,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "Hello world!".into(),
                is_final: true,
            }),
        ));

        let (entries_after, active_after) = collect_direct_chat_entries(&finalized);
        assert!(!active_after);
        assert_eq!(entries_after.len(), 2);
        assert_eq!(
            entries_after[1],
            DirectRenderEntry::TimelineItem {
                orig_idx: 4,
                kind: DirectEntryKind::Bot,
                ts_ms: 1_300,
            }
        );
    }

    #[test]
    fn direct_chat_entries_split_bursts_and_suppress_quiet() {
        let streaming_burst = vec![make_item(
            1,
            1_000,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "收到！[[NEXT]]我这就去看[[NE".into(),
                chunk_index: 0,
                phase: Some(AgentMessagePhase::FinalAnswer),
            }),
        )];
        let (entries, active) = collect_direct_chat_entries(&streaming_burst);
        assert!(active);
        assert_eq!(
            entries,
            vec![
                DirectRenderEntry::StreamingBot {
                    text: "收到！".into(),
                    ts_ms: 1_000,
                },
                DirectRenderEntry::StreamingBot {
                    text: "我这就去看".into(),
                    ts_ms: 1_000,
                },
            ]
        );

        let quiet_prefix = vec![make_item(
            1,
            1_000,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "[[QU".into(),
                chunk_index: 0,
                phase: Some(AgentMessagePhase::FinalAnswer),
            }),
        )];
        let (quiet_entries, quiet_active) = collect_direct_chat_entries(&quiet_prefix);
        assert!(!quiet_active);
        assert!(quiet_entries.is_empty());

        let finalized_burst = vec![
            make_item(
                1,
                1_100,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "[[QUIET]]".into(),
                    is_final: true,
                }),
            ),
            make_item(
                2,
                1_200,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "第一句[[NEXT]]第二句".into(),
                    is_final: true,
                }),
            ),
        ];
        let (final_entries, final_active) = collect_direct_chat_entries(&finalized_burst);
        assert!(!final_active);
        assert_eq!(
            final_entries,
            vec![
                DirectRenderEntry::BotBubble {
                    orig_idx: 1,
                    text: "第一句".into(),
                    ts_ms: 1_200,
                },
                DirectRenderEntry::BotBubble {
                    orig_idx: 1,
                    text: "第二句".into(),
                    ts_ms: 1_200,
                },
            ]
        );
    }

    #[test]
    fn direct_chat_bubbles_shrink_and_wrap_within_narrow_viewport() {
        use std::cell::RefCell;
        use std::collections::HashMap;
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, MountItem, NodeId, Points, Size, TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            geometry::Bounds,
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct FixedWidthTextEngine;

        impl TextEngine for FixedWidthTextEngine {
            type Prepared = usize;

            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }

            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => {
                        let lines = (natural_w / max).ceil().max(1.0);
                        Size {
                            width: Points(max),
                            height: Points(lines * 20.0),
                        }
                    }
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }

            fn layout(&self, _prepared: &usize, _size: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        thread_local! {
            static FIXTURE: RefCell<Option<(BotSpaceSnapshot, BotStatusSnapshot)>> =
                const { RefCell::new(None) };
        }

        #[component]
        fn TestDirectChatRoot() -> impl IntoElement {
            let (snap, status) = FIXTURE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .cloned()
                    .expect("test fixture initialized")
            });
            let snapshot = signal(snap.clone());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(false);
            let runtime_picker = BotRuntimePickerSignals::new();
            let inspector_open = signal(false);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_direct_chat_stage(
                    status.bot.id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    reply_quote,
                    signal(None),
                    quick_menu_open,
                    runtime_menu_open,
                    signal(false),
                    signal(false),
                    runtime_picker,
                    inspector_open,
                    inspector_tab,
                    avatar_clock,
                ))
        }

        let bot = BotRecord {
            id: BotId::new(),
            slug: "bot-12321".into(),
            name: "12321".into(),
            description: "Persistent engineering Bot".into(),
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
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };
        let status = BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };

        let long_user_msg = "What can you do? Please list every single capability in detail so I can try one right now.";
        let long_bot_msg = "Hello! I am 12321, a persistent engineering Bot. I can plan tasks, delegate code changes, inspect git diffs, and run background routines for your workspace.";
        let short_user_msg = "hi";

        let long_user_item = make_item(
            3,
            1_200,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: long_user_msg.into(),
                ..Default::default()
            }),
        );
        let mut reaction_item = make_item(
            4,
            1_250,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "🔥".into(),
            }),
        );
        reaction_item.provider_correlation_id = Some(format!(
            "{}{}",
            vibex_core::VIBEX_USE_REACTION_CORRELATION_PREFIX,
            long_user_item.id
        ));

        let mut snap = BotSpaceSnapshot::default();
        snap.statuses.push(status.clone());
        snap.direct_timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: short_user_msg.into(),
                    ..Default::default()
                }),
            ),
            make_item(
                2,
                1_100,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: long_bot_msg.into(),
                    is_final: true,
                }),
            ),
            long_user_item,
            reaction_item,
        ];

        FIXTURE.with(|cell| {
            *cell.borrow_mut() = Some((snap.clone(), status.clone()));
        });

        let measure_at = |viewport_w: f32| -> HashMap<String, Bounds<Points>> {
            let mut core = Core::new(
                FixedWidthTextEngine,
                Size {
                    width: Points(viewport_w),
                    height: Points(800.0),
                },
            );
            core.mount_root(&Root::new::<TestDirectChatRoot>(|| ()));
            let batch = core.commit().expect("initial layout commit");

            let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
            let mut frames: HashMap<NodeId, Bounds<Points>> = HashMap::new();
            let mut texts: Vec<(NodeId, String)> = Vec::new();
            for item in batch.items {
                match item {
                    MountItem::Insert { parent, child, .. } => {
                        parents.insert(child, parent);
                    }
                    MountItem::Frame { id, frame } => {
                        frames.insert(id, frame);
                    }
                    MountItem::Text { id, text, .. } => {
                        texts.push((id, text.text.to_string()));
                    }
                    _ => {}
                }
            }

            let abs_bounds = |id: NodeId| -> Bounds<Points> {
                let mut cur = id;
                let mut x = 0.0_f32;
                let mut y = 0.0_f32;
                let size = frames.get(&id).map(|b| b.size).unwrap_or_default();
                while let Some(b) = frames.get(&cur) {
                    x += b.origin.x.0;
                    y += b.origin.y.0;
                    match parents.get(&cur).copied() {
                        Some(p) if p != cur => cur = p,
                        _ => break,
                    }
                }
                Bounds {
                    origin: nsh_core::geometry::Point {
                        x: Points(x),
                        y: Points(y),
                    },
                    size,
                }
            };

            let mut found = HashMap::new();
            for (id, txt) in texts {
                if txt == short_user_msg
                    || txt == long_user_msg
                    || txt == "🔥"
                    || txt.contains("persistent engineering Bot")
                {
                    let key = if txt == short_user_msg {
                        "short_user"
                    } else if txt == long_user_msg {
                        "long_user"
                    } else if txt == "🔥" {
                        "reaction_pill"
                    } else {
                        "long_bot"
                    };
                    let bubble_id = parents.get(&id).copied().unwrap_or(id);
                    found.insert(key.to_string(), abs_bounds(bubble_id));
                }
            }
            found
        };

        // 1. Narrow viewport (240px): every bubble and edge reaction pill must stay
        //    completely inside [0, 240] and wrap vertically rather than overflowing.
        let narrow = measure_at(240.0);
        let narrow_user = narrow.get("long_user").expect("long user bubble");
        let narrow_bot = narrow.get("long_bot").expect("long bot bubble");
        let narrow_reaction = narrow
            .get("reaction_pill")
            .expect("bot reaction pill on user message");
        assert!(
            narrow_user.origin.x.0 >= 0.0
                && narrow_user.origin.x.0 + narrow_user.size.width.0 <= 240.5,
            "narrow long user bubble overflowed viewport: {narrow_user:?}"
        );
        assert!(
            narrow_user.size.height.0 > 40.0,
            "narrow long user bubble should wrap onto multiple lines: {narrow_user:?}"
        );
        assert!(
            narrow_reaction.origin.x.0 >= narrow_user.origin.x.0
                && narrow_reaction.origin.x.0 + narrow_reaction.size.width.0 <= 240.5,
            "narrow reaction pill should stay inside viewport and anchor to user bubble: {narrow_reaction:?} vs {narrow_user:?}"
        );
        assert!(
            narrow_bot.origin.x.0 >= 0.0
                && narrow_bot.origin.x.0 + narrow_bot.size.width.0 <= 240.5,
            "narrow long bot bubble overflowed viewport: {narrow_bot:?}"
        );
        assert!(
            narrow_bot.size.height.0 > 60.0,
            "narrow long bot bubble should wrap onto multiple lines: {narrow_bot:?}"
        );

        // 2. Wide viewport (900px): short bubbles still hug content, long bubbles cap at max_w.
        let wide = measure_at(900.0);
        let wide_short = wide.get("short_user").expect("short user bubble");
        let wide_user = wide.get("long_user").expect("long user bubble");
        let wide_bot = wide.get("long_bot").expect("long bot bubble");
        let wide_reaction = wide
            .get("reaction_pill")
            .expect("bot reaction pill on wide viewport");
        assert!(
            wide_short.size.width.0 < 120.0,
            "short user bubble should hug content on wide viewport: {wide_short:?}"
        );
        assert!(
            wide_user.size.width.0 <= 530.5,
            "long user bubble should respect max_w(530): {wide_user:?}"
        );
        assert!(
            wide_bot.size.width.0 <= 620.5,
            "long bot bubble should respect max_w(620): {wide_bot:?}"
        );
        assert!(
            wide_reaction.origin.y.0 >= wide_user.origin.y.0 + wide_user.size.height.0 - 20.0,
            "reaction pill should anchor near lower edge of user bubble: {wide_reaction:?} vs {wide_user:?}"
        );
    }

    #[test]
    fn collect_user_message_reactions_picks_latest_sequence_and_ignores_unrelated_notices() {
        let user = make_item(
            1,
            1_000,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "hello".into(),
                ..Default::default()
            }),
        );
        let mut first_react = make_item(
            2,
            1_100,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "👀".into(),
            }),
        );
        first_react.provider_correlation_id = Some(format!(
            "{}{}",
            vibex_core::VIBEX_USE_REACTION_CORRELATION_PREFIX,
            user.id
        ));

        let mut updated_react = make_item(
            5,
            1_200,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: " ✅ ".into(),
            }),
        );
        updated_react.provider_correlation_id = first_react.provider_correlation_id.clone();

        let unrelated = make_item(
            6,
            1_300,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "plain notice".into(),
            }),
        );

        let reactions = super::collect_user_message_reactions(&[
            user.clone(),
            updated_react,
            first_react,
            unrelated,
        ]);
        assert_eq!(reactions.len(), 1);
        assert_eq!(
            reactions.get(user.id.as_str()).map(String::as_str),
            Some("✅")
        );
    }

    #[test]
    fn top_fade_glass_gradients_resolve_smoothly_within_unit_range() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            prelude::*,
        };

        use crate::{bridge::BotSpaceSnapshot, theme::SpaceTheme};

        #[derive(Default)]
        struct NoopTextEngine;

        impl TextEngine for NoopTextEngine {
            type Prepared = ();
            fn prepare(&self, _: &AttributedText) {}
            fn measure(&self, _: &(), _: Option<Points>) -> Size<Points> {
                Size::default()
            }
            fn layout(&self, _: &(), _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn TopFadeRoot() -> impl IntoElement {
            let theme = SpaceTheme::from_snapshot(&BotSpaceSnapshot::default());
            view()
                .relative()
                .size_full()
                .child(super::render_top_fade_glass(theme))
        }

        let mut core = Core::new(
            NoopTextEngine,
            Size {
                width: Points(400.0),
                height: Points(400.0),
            },
        );
        core.mount_root(&Root::new::<TopFadeRoot>(|| ()));
        let batch = core.commit().expect("top fade commit");

        let mut gradient_stops = Vec::new();
        for item in batch.items {
            if let MountItem::ViewStyle { style, .. } = item {
                assert!(
                    (style.opacity - 1.0).abs() < 1e-4,
                    "top fade veil should remain at full opacity, got {}",
                    style.opacity
                );
                if let Some(effects) = style.effects.as_ref() {
                    for grad in effects.background_images.iter() {
                        let resolved = grad.resolved_stops(Size {
                            width: Points(400.0),
                            height: Points(128.0),
                        });
                        gradient_stops.push(resolved);
                    }
                }
            }
        }

        assert_eq!(
            gradient_stops.len(),
            2,
            "expected two overlapping ease-out fade layers"
        );
        for stops in gradient_stops {
            assert!(
                stops.len() >= 3,
                "each fade layer should have at least 3 stops: {stops:?}"
            );
            let first = stops.first().unwrap();
            let last = stops.last().unwrap();
            assert!((first.1.0 - 0.0).abs() < 1e-4, "first stop must be at 0.0");
            assert!(
                (last.1.0 - 1.0).abs() < 1e-4,
                "last stop must be at 1.0 (not 100.0), got {}",
                last.1.0
            );
            assert_eq!(
                last.0.0 & 0xFF,
                0,
                "bottom edge stop must fade completely to alpha 0"
            );
            for pair in stops.windows(2) {
                assert!(
                    pair[0].1.0 >= 0.0 && pair[1].1.0 <= 1.0 && pair[0].1.0 <= pair[1].1.0,
                    "stops must be monotonic within [0.0, 1.0]: {stops:?}"
                );
                let a0 = pair[0].0.0 & 0xFF;
                let a1 = pair[1].0.0 & 0xFF;
                assert!(
                    a0 >= a1,
                    "alpha must monotonically decrease downward: {stops:?}"
                );
            }
        }
    }

    #[test]
    fn auto_scroll_state_follows_bottom_unpins_on_scroll_up_and_scrolls_on_send() {
        use super::{AutoScrollAction, AutoScrollState};

        let mut st = AutoScrollState::new();

        // 1. Initial mount with overflowing history jumps immediately to bottom.
        assert_eq!(
            st.on_geometry_or_scroll(0.0, 400.0, 1000.0),
            AutoScrollAction::ScrollToEnd { animated: false }
        );
        // Platform reports reaching the bottom (overflow = 600).
        assert_eq!(
            st.on_geometry_or_scroll(600.0, 400.0, 1000.0),
            AutoScrollAction::None
        );

        // 2. While pinned at bottom, streaming growth tracks bottom without animation lag.
        assert_eq!(
            st.on_geometry_or_scroll(600.0, 400.0, 1140.0),
            AutoScrollAction::ScrollToEnd { animated: false }
        );
        assert_eq!(
            st.on_geometry_or_scroll(740.0, 400.0, 1140.0),
            AutoScrollAction::None
        );

        // 3. User scrolls up to read history -> immediately unpins and stops fighting.
        assert_eq!(
            st.on_geometry_or_scroll(400.0, 400.0, 1140.0),
            AutoScrollAction::None
        );
        // Incoming streaming tokens while scrolled up must NOT force scroll down.
        assert_eq!(
            st.on_geometry_or_scroll(400.0, 400.0, 1300.0),
            AutoScrollAction::None
        );

        // 4. User sends a message while scrolled up -> forces animated scroll to end & re-pins.
        st.request_scroll_to_end();
        assert_eq!(
            st.on_geometry_or_scroll(400.0, 400.0, 1380.0),
            AutoScrollAction::ScrollToEnd { animated: true }
        );
        assert_eq!(
            st.on_geometry_or_scroll(980.0, 400.0, 1380.0),
            AutoScrollAction::None
        );
        // Subsequent reply growth now follows bottom again.
        assert_eq!(
            st.on_geometry_or_scroll(980.0, 400.0, 1460.0),
            AutoScrollAction::ScrollToEnd { animated: false }
        );

        // 5. Scrolling up and then manually returning near bottom re-pins.
        assert_eq!(
            st.on_geometry_or_scroll(700.0, 400.0, 1460.0),
            AutoScrollAction::None
        );
        assert_eq!(
            st.on_geometry_or_scroll(1040.0, 400.0, 1460.0),
            AutoScrollAction::None
        );
        assert_eq!(
            st.on_geometry_or_scroll(1040.0, 400.0, 1540.0),
            AutoScrollAction::ScrollToEnd { animated: false }
        );
    }

    #[test]
    fn pending_outgoing_direct_optimistic_and_typing_lifecycle() {
        use super::{EffectivePendingView, OptimisticUserMessage, PendingOutgoingState};

        let mut pending = PendingOutgoingState::default();

        // User sends message when snapshot has 1 user msg & 1 bot reply.
        pending.record_send("hi there".into(), Vec::new(), 1, 1, None, 0);

        // 0ms after send (before backend even marks busy): optimistic bubble + typing dots both show.
        assert_eq!(
            pending.effective_direct(1, 1, false, false, None, 0),
            EffectivePendingView {
                optimistic_messages: vec![OptimisticUserMessage {
                    text: "hi there".into(),
                    attachments: Vec::new(),
                }],
                awaiting_reply: true,
            }
        );

        // Backend marks busy and persists the UserMessage (user_count = 2):
        // optimistic bubble deduplicates seamlessly while typing dots stay visible.
        assert!(pending.reconcile_direct(2, 1, false, true, None, 0).changed);
        assert_eq!(
            pending.effective_direct(2, 1, false, true, None, 0),
            EffectivePendingView {
                optimistic_messages: Vec::new(),
                awaiting_reply: true,
            }
        );

        // First streamed FinalAnswer token arrives -> typing dots hand off to streaming bubble.
        assert!(pending.reconcile_direct(2, 1, true, true, None, 0).changed);
        assert_eq!(
            pending.effective_direct(2, 1, true, true, None, 0),
            EffectivePendingView {
                optimistic_messages: Vec::new(),
                awaiting_reply: false,
            }
        );

        // Second send where backend fails before persisting -> clears optimistic bubble & dots
        // and returns the rejected message so the composer can restore it.
        pending.record_send("retry".into(), Vec::new(), 2, 2, None, 0);
        let failed = pending.reconcile_direct(2, 2, false, false, Some("network timeout"), 1);
        assert!(failed.changed);
        assert_eq!(
            failed.rejected_messages,
            vec![OptimisticUserMessage {
                text: "retry".into(),
                attachments: Vec::new(),
            }]
        );
        assert_eq!(
            pending.effective_direct(2, 2, false, false, Some("network timeout"), 1),
            EffectivePendingView {
                optimistic_messages: Vec::new(),
                awaiting_reply: false,
            }
        );
    }

    #[test]
    fn pending_outgoing_direct_repeated_identical_error_clears_optimistic_and_returns_draft() {
        use super::{EffectivePendingView, OptimisticUserMessage, PendingOutgoingState};

        let mut pending = PendingOutgoingState::default();
        let err = "message submission could not be prepared for dispatch";

        // User sends a second message while the previous identical error toast is still open.
        pending.record_send("hi".into(), Vec::new(), 2, 2, Some(err), 1);

        // Before the host processes the send, the stale error at revision 1 must not cancel it.
        let stale = pending.reconcile_direct(2, 2, false, false, Some(err), 1);
        assert!(!stale.changed);
        assert!(stale.rejected_messages.is_empty());
        assert!(pending.awaiting_reply);

        // Even if the intermediate `action_error = None` frame is coalesced, a bumped
        // revision with the identical error text must clear `hi` + typing dots and hand
        // the unsent message back for composer restoration.
        let failed = pending.reconcile_direct(2, 2, false, false, Some(err), 2);
        assert!(failed.changed);
        assert_eq!(
            failed.rejected_messages,
            vec![OptimisticUserMessage {
                text: "hi".into(),
                attachments: Vec::new(),
            }]
        );
        assert_eq!(
            pending.effective_direct(2, 2, false, false, Some(err), 2),
            EffectivePendingView {
                optimistic_messages: Vec::new(),
                awaiting_reply: false,
            }
        );

        // A failure AFTER the user message persisted must NOT return it for draft restoration.
        pending.record_send("persisted".into(), Vec::new(), 2, 2, Some(err), 2);
        assert!(pending.reconcile_direct(3, 2, false, true, None, 2).changed);
        let post_persist_fail = pending.reconcile_direct(3, 2, false, false, Some(err), 3);
        assert!(post_persist_fail.changed);
        assert!(post_persist_fail.rejected_messages.is_empty());
        assert!(!pending.awaiting_reply);

        // A suppressed local warning (like `/reset` while busy) must not cancel an active send.
        pending.record_send("active".into(), Vec::new(), 3, 2, None, 3);
        pending.suppress_action_error("wait for turn".into());
        let suppressed = pending.reconcile_direct(3, 2, false, true, Some("wait for turn"), 4);
        assert!(suppressed.changed);
        assert!(suppressed.rejected_messages.is_empty());
        assert!(pending.awaiting_reply);
    }

    #[test]
    fn pending_outgoing_preserves_image_attachments_for_image_only_and_inline_sends() {
        use super::{EffectivePendingView, OptimisticUserMessage, PendingOutgoingState};
        use vibex_core::MessageAttachment;

        let mut pending = PendingOutgoingState::default();
        let img = MessageAttachment {
            label: "粘贴的图片.png".into(),
            uri: Some("file:///tmp/pasted.png".into()),
            mime_type: Some("image/png".into()),
            inline_text_offset: Some(0),
        };

        // Image-only send (empty text) still produces an optimistic bubble with thumbnail & chip.
        pending.record_send(String::new(), vec![img.clone()], 0, 0, None, 0);
        assert_eq!(
            pending.effective_direct(0, 0, false, false, None, 0),
            EffectivePendingView {
                optimistic_messages: vec![OptimisticUserMessage {
                    text: String::new(),
                    attachments: vec![img],
                }],
                awaiting_reply: true,
            }
        );
        // Persisted user message deduplicates seamlessly once saved.
        assert!(pending.reconcile_direct(1, 0, false, true, None, 0).changed);
        assert!(
            pending
                .effective_direct(1, 0, false, true, None, 0)
                .optimistic_messages
                .is_empty()
        );
    }

    #[test]
    fn compose_with_quote_and_attachments_shifts_utf16_inline_offsets() {
        use super::compose_with_quote_and_attachments;
        use vibex_core::MessageAttachment;

        let mut atts = vec![MessageAttachment {
            label: "shot.png".into(),
            uri: Some("file:///tmp/shot.png".into()),
            mime_type: Some("image/png".into()),
            inline_text_offset: Some(5), // after "  看图 " -> after trimming 2 leading spaces -> 3
        }];
        let composed = compose_with_quote_and_attachments(
            "  看图 这里 ",
            Some(("小猫".into(), "原话".into())),
            &mut atts,
        );
        let expected_prefix = "> 小猫: 原话\n\n";
        assert_eq!(composed, format!("{expected_prefix}看图 这里"));
        assert_eq!(
            atts[0].inline_text_offset,
            Some((expected_prefix.encode_utf16().count() + 3) as u32)
        );
    }

    #[test]
    fn pending_outgoing_room_optimistic_and_typing_lifecycle() {
        use super::{EffectivePendingView, OptimisticUserMessage, PendingOutgoingState};

        let mut pending = PendingOutgoingState::default();

        // Send a routed message in a group room.
        pending.record_send("@alpha check status".into(), Vec::new(), 2, 3, None, 0);
        assert_eq!(
            pending.effective_room(2, 3, false, false, 0, false, None, 0),
            EffectivePendingView {
                optimistic_messages: vec![OptimisticUserMessage {
                    text: "@alpha check status".into(),
                    attachments: Vec::new(),
                }],
                awaiting_reply: true,
            }
        );

        // Persisted user message lands (count = 3) and 1 bot starts working.
        assert!(
            pending
                .reconcile_room(3, 3, false, false, 1, false, None, 0)
                .changed
        );
        assert_eq!(
            pending.effective_room(3, 3, false, false, 1, false, None, 0),
            EffectivePendingView {
                optimistic_messages: Vec::new(),
                awaiting_reply: true,
            }
        );

        // Bot posts reply (reply_count = 4) -> typing dots clear.
        assert!(
            pending
                .reconcile_room(3, 4, false, false, 0, false, None, 0)
                .changed
        );
        assert!(!pending.awaiting_reply);

        // Send an unrouted message (no @mention and no default responder) -> clears once persisted.
        pending.record_send("just a note".into(), Vec::new(), 3, 4, None, 0);
        assert!(
            pending
                .reconcile_room(4, 4, true, false, 0, false, None, 0)
                .changed
        );
        assert_eq!(
            pending.effective_room(4, 4, true, false, 0, false, None, 0),
            EffectivePendingView {
                optimistic_messages: Vec::new(),
                awaiting_reply: false,
            }
        );
    }

    #[test]
    fn typing_dot_wave_staggers_across_three_dots_and_respects_reduce_motion() {
        let reduced: Vec<(f32, f32)> = (0..3)
            .map(|i| super::typing_dot_wave(0.0, i, true))
            .collect();
        assert!(reduced[1].0 > reduced[0].0 && reduced[1].0 > reduced[2].0);
        assert!((reduced[0].0 - reduced[2].0).abs() < 1e-4);

        // Peak at dot 0 around phase 0.16 (t = 0.20s for period 1.25s).
        let at_dot0: Vec<f32> = (0..3)
            .map(|i| super::typing_dot_wave(0.20, i, false).0)
            .collect();
        assert!(at_dot0[0] > at_dot0[1] && at_dot0[1] >= at_dot0[2]);

        // Peak moves to dot 2 around phase 0.64 (t = 0.80s).
        let at_dot2: Vec<f32> = (0..3)
            .map(|i| super::typing_dot_wave(0.80, i, false).0)
            .collect();
        assert!(at_dot2[2] > at_dot2[1] && at_dot2[2] > at_dot2[0]);

        for step in 0..25 {
            let t = (step as f32) * 0.05;
            for i in 0..3 {
                let (alpha, r) = super::typing_dot_wave(t, i, false);
                assert!((0.25..=0.90).contains(&alpha), "unexpected alpha {alpha}");
                assert!((2.9..=3.6).contains(&r), "unexpected radius {r}");
            }
        }
    }

    #[test]
    fn direct_chat_stage_keeps_top_fade_veil_visible_when_inspector_opens_and_scrolls_to_bottom() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Command, Core, MountItem, Points, Size, TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn InspectorOpenDirectStage() -> impl IntoElement {
            let bot = BotRecord {
                id: BotId::new(),
                slug: "bot-fade".into(),
                name: "FadeBot".into(),
                description: "Test Bot".into(),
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
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            };
            let bot_id = bot.id.clone();
            let mut snap = BotSpaceSnapshot::default();
            snap.statuses.push(BotStatusSnapshot {
                bot,
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            });
            for idx in 0..12 {
                snap.direct_timeline.push(make_item(
                    idx * 2 + 1,
                    1_000 + idx * 100,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: format!("Question #{idx} about our engineering roadmap"),
                        ..Default::default()
                    }),
                ));
                snap.direct_timeline.push(make_item(
                    idx * 2 + 2,
                    1_050 + idx * 100,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: format!("Answer #{idx}: everything is on track and verified."),
                        is_final: true,
                    }),
                ));
            }
            let snapshot = signal(snap.clone());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(false);
            let runtime_picker = BotRuntimePickerSignals::new();
            let inspector_open = signal(true);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    reply_quote,
                    signal(None),
                    quick_menu_open,
                    runtime_menu_open,
                    signal(false),
                    signal(false),
                    runtime_picker,
                    inspector_open,
                    inspector_tab,
                    avatar_clock,
                ))
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(720.0),
                height: Points(420.0),
            },
        );
        core.mount_root(&Root::new::<InspectorOpenDirectStage>(|| ()));
        let batch = core.commit().expect("commit with inspector open");

        let mut visible_fade_layers = 0usize;
        let mut saw_scroll_to_bottom = false;
        for item in batch.items {
            match item {
                MountItem::ViewStyle { style, .. } => {
                    let is_visible = style.opacity > 0.99;
                    if is_visible
                        && let Some(effects) = style.effects.as_ref()
                        && !effects.background_images.is_empty()
                    {
                        visible_fade_layers += effects.background_images.len();
                    }
                }
                MountItem::Command {
                    command: Command::ScrollTo { y, animated, .. },
                    ..
                } if y.0 > 50.0 && !animated => {
                    saw_scroll_to_bottom = true;
                }
                _ => {}
            }
        }

        assert!(
            visible_fade_layers >= 2,
            "top fade veil layers must remain visible at full opacity when inspector is open, found {visible_fade_layers}"
        );
        assert!(
            saw_scroll_to_bottom,
            "initial mount with overflowing messages must emit ScrollTo bottom command"
        );
    }

    #[test]
    fn derive_direct_avatar_behavior_maps_conversation_states() {
        use super::derive_direct_avatar_behavior;
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };
        use vibex_ui::bot_avatar::{AvatarMood, AvatarMotionState};

        let mut status = BotStatusSnapshot {
            bot: BotRecord {
                id: BotId::new(),
                slug: "bot-helper".into(),
                name: "Helper".into(),
                description: "desc".into(),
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
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };

        // Idle default
        assert_eq!(
            derive_direct_avatar_behavior(&status, &[], false, false, false, false, false, false),
            (AvatarMotionState::Idle, AvatarMood::Neutral, None)
        );

        // User typing -> Eager + downward gaze toward composer
        let (state, mood, gaze) =
            derive_direct_avatar_behavior(&status, &[], false, false, false, false, false, true);
        assert_eq!(state, AvatarMotionState::Idle);
        assert_eq!(mood, AvatarMood::Eager);
        assert!(gaze.is_some());

        // Sending / awaiting reply -> Thinking
        assert_eq!(
            derive_direct_avatar_behavior(&status, &[], false, true, false, false, false, false),
            (AvatarMotionState::Thinking, AvatarMood::Neutral, None)
        );

        // Streaming reply -> Working
        assert_eq!(
            derive_direct_avatar_behavior(&status, &[], true, false, false, false, false, false),
            (AvatarMotionState::Working, AvatarMood::Neutral, None)
        );

        // Action error / soul drift -> Blocked
        assert_eq!(
            derive_direct_avatar_behavior(&status, &[], false, false, false, false, true, false),
            (AvatarMotionState::Blocked, AvatarMood::Neutral, None)
        );
        assert_eq!(
            derive_direct_avatar_behavior(&status, &[], false, false, false, true, false, false),
            (AvatarMotionState::Blocked, AvatarMood::Neutral, None)
        );

        // Waiting state
        status.expression = BotExpressionState::Waiting;
        assert_eq!(
            derive_direct_avatar_behavior(&status, &[], false, false, false, false, false, false),
            (AvatarMotionState::Waiting, AvatarMood::Neutral, None)
        );

        // Paused overrides everything
        status.bot.paused = true;
        assert_eq!(
            derive_direct_avatar_behavior(&status, &[], true, true, true, true, true, true),
            (AvatarMotionState::Paused, AvatarMood::Neutral, None)
        );
    }

    #[test]
    fn bot_composer_density_matches_desktop_rules() {
        // Auto mode stays Slim for empty or single-row draft without inline chrome.
        assert_eq!(
            bot_composer_density(1, true, false, BotComposerDensityPref::Auto),
            BotComposerDensity::Slim
        );
        assert_eq!(
            bot_composer_density(1, false, false, BotComposerDensityPref::Auto),
            BotComposerDensity::Slim
        );
        // Empty draft ignores stale wrapped_rows > 1 unless predicted input already
        // cleared `draft_empty` (mirrors desktop `composer_density`).
        assert_eq!(
            bot_composer_density(3, true, false, BotComposerDensityPref::Auto),
            BotComposerDensity::Slim
        );

        // Auto mode expands to Full when wrapped >= 2 rows or inline chrome is present.
        assert_eq!(
            bot_composer_density(2, false, false, BotComposerDensityPref::Auto),
            BotComposerDensity::Full
        );
        assert_eq!(
            bot_composer_density(1, true, true, BotComposerDensityPref::Auto),
            BotComposerDensity::Full
        );
        assert_eq!(
            bot_composer_density(1, false, true, BotComposerDensityPref::Auto),
            BotComposerDensity::Full
        );

        // Explicit user overrides always win.
        assert_eq!(
            bot_composer_density(1, true, false, BotComposerDensityPref::ForceFull),
            BotComposerDensity::Full
        );
        assert_eq!(
            bot_composer_density(4, false, true, BotComposerDensityPref::ForceSlim),
            BotComposerDensity::Slim
        );
    }

    #[test]
    fn bot_composer_slim_input_width_prefers_measured_and_invalidates_on_resize() {
        // Prefers measured Slim input width when surface width matches within 0.5pt,
        // even when narrower than the 120pt fallback floor.
        assert_eq!(
            bot_composer_slim_input_width(520.0, 60.0, 296.0, Some((520.2, 92.0))),
            92.0
        );

        // Ignores stale measurement after surface resize and falls back to conservative estimate.
        let fallback = bot_composer_slim_input_width(760.0, 60.0, 296.0, Some((520.0, 92.0)));
        assert_eq!(fallback, 760.0 - 20.0 - 2.0 - 12.0 - 60.0 - 296.0);

        // Fallback clamps narrow unmeasured surfaces to 120pt minimum.
        assert_eq!(
            bot_composer_slim_input_width(300.0, 60.0, 296.0, None),
            120.0
        );
    }

    #[test]
    fn bot_composer_wrapped_rows_matches_single_line_wrapping() {
        let fixed_char = |s: &str| (s.chars().count() as f32) * 8.0;

        assert_eq!(bot_composer_wrapped_rows_with("", 160.0, fixed_char), 1);
        assert_eq!(bot_composer_wrapped_rows_with("a", 4.0, fixed_char), 1);
        assert_eq!(
            bot_composer_wrapped_rows_with("line 1\nline 2", 400.0, fixed_char),
            2
        );
        // Trailing whitespace hangs past the line edge without forcing a wrap.
        assert_eq!(
            bot_composer_wrapped_rows_with("hello     ", 40.0, fixed_char),
            1
        );
        // Text shorter than 48 chars still wraps when it exceeds Slim input width.
        let short_wrapped = "a".repeat(25); // 200pt > 160pt
        assert_eq!(
            bot_composer_wrapped_rows_with(&short_wrapped, 160.0, fixed_char),
            2
        );
        // Text longer than 48 chars stays 1 row when Slim input width is wide enough.
        let long_single_line = "a".repeat(60); // 480pt <= 520pt
        assert_eq!(
            bot_composer_wrapped_rows_with(&long_single_line, 520.0, fixed_char),
            1
        );
    }

    #[test]
    fn bot_composer_geometry_records_initial_and_resize_widths_without_stale_pairing() {
        let mut g = BotComposerGeometry::default();
        // Child layout arriving before parent surface layout is held until first surface width.
        assert!(!g.record_slim_input_width(210.0));
        assert!(g.record_surface_width(600.0));
        assert_eq!(g.slim_input_width, Some((600.0, 210.0)));

        // Small sub-0.5pt jitter is ignored.
        assert!(!g.record_surface_width(600.2));
        assert!(!g.record_slim_input_width(210.3));

        // Subsequent Slim input width updates under the same surface width.
        assert!(g.record_slim_input_width(240.0));
        assert_eq!(g.slim_input_width, Some((600.0, 240.0)));

        // Surface resize updates surface_width without overwriting the old pair with mismatched width.
        assert!(g.record_surface_width(780.0));
        assert_eq!(g.surface_width, 780.0);
        assert_eq!(g.slim_input_width, Some((600.0, 240.0)));
    }

    #[test]
    fn bot_composer_measure_font_spec_applies_font_scale_and_family() {
        use nsh_core::canvas::CanvasFont;

        let default_spec = super::bot_composer_measure_font_spec(400, 1.0, None);
        let parsed_default = CanvasFont::parse(&default_spec).expect("valid default font spec");
        assert!((parsed_default.size.0 - super::BOT_COMPOSER_INPUT_FONT_SIZE).abs() < 1e-3);
        assert_eq!(parsed_default.weight, 400);
        assert_eq!(parsed_default.family, None);

        let scaled_spec = super::bot_composer_measure_font_spec(500, 1.25, Some("Inter Variable"));
        let parsed_scaled = CanvasFont::parse(&scaled_spec).expect("valid scaled font spec");
        assert!((parsed_scaled.size.0 - super::BOT_COMPOSER_INPUT_FONT_SIZE * 1.25).abs() < 1e-2);
        assert_eq!(parsed_scaled.weight, 500);
        assert_eq!(parsed_scaled.family.as_deref(), Some("Inter Variable"));

        // Blank family string falls back to system-ui cleanly.
        let blank_spec = super::bot_composer_measure_font_spec(400, 1.0, Some("   "));
        let parsed_blank = CanvasFont::parse(&blank_spec).expect("valid blank-family font spec");
        assert_eq!(parsed_blank.family, None);
    }

    #[test]
    fn bot_composer_geometry_wrap_cap_tightens_and_clears_on_resize() {
        let mut g = BotComposerGeometry::default();
        let hash_a = super::bot_composer_font_spec_hash("400 13.500px system-ui");
        let hash_b = super::bot_composer_font_spec_hash("400 16.875px \"Inter Variable\"");

        // Ignored until surface_width is measured.
        assert!(!g.record_slim_wrap_cap(200.0, hash_a));
        assert!(g.record_surface_width(600.0));
        assert!(g.record_slim_input_width(240.0));

        let base_wrap = 240.0 - super::BOT_COMPOSER_INPUT_TEXT_INSET;
        assert!((g.effective_wrap_width(240.0, hash_a) - base_wrap).abs() < 1e-3);

        // Recording a tighter wrap cap lowers effective_wrap_width for the matching font.
        assert!(g.record_slim_wrap_cap(215.0, hash_a));
        assert!((g.effective_wrap_width(240.0, hash_a) - 214.5).abs() < 1e-3);
        // Different font spec hash does not inherit a stale cap.
        assert!((g.effective_wrap_width(240.0, hash_b) - base_wrap).abs() < 1e-3);
        // Looser or identical cap does not churn state.
        assert!(!g.record_slim_wrap_cap(220.0, hash_a));
        assert!(!g.record_slim_wrap_cap(215.0, hash_a));
        // Even tighter cap updates cleanly.
        assert!(g.record_slim_wrap_cap(200.0, hash_a));
        assert!((g.effective_wrap_width(240.0, hash_a) - 199.5).abs() < 1e-3);

        // Slim input width change clears the old cap.
        assert!(g.record_slim_input_width(260.0));
        assert_eq!(g.slim_wrap_cap, None);

        // Surface resize also clears the old cap.
        assert!(g.record_slim_wrap_cap(230.0, hash_a));
        assert!(g.slim_wrap_cap.is_some());
        assert!(g.record_surface_width(720.0));
        assert_eq!(g.slim_wrap_cap, None);
    }

    #[test]
    fn direct_chat_composer_switches_immediately_with_font_scale_and_content_wrap() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{Environment, IntoElement, JsEvent, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        /// Scales glyph advance linearly with the shaped font size, and optionally
        /// applies a wider multiplier during constrained (`Some(max_width)`) wrapping
        /// to simulate platform CJK fallback / kerning wrapping slightly earlier than
        /// single-line `measure_text`.
        #[derive(Clone, Copy)]
        struct ScaledTextEngine {
            wrap_extra_factor: f32,
        }

        impl TextEngine for ScaledTextEngine {
            type Prepared = (usize, f32);
            fn prepare(&self, text: &AttributedText) -> (usize, f32) {
                let font_size = text
                    .spans
                    .first()
                    .map(|s| s.style.font_size.0)
                    .or_else(|| text.paragraph_strut.map(|s| s.font_size.0))
                    .unwrap_or(super::BOT_COMPOSER_INPUT_FONT_SIZE);
                let visible_chars = text.text.chars().filter(|&c| c != '\u{200b}').count();
                (visible_chars, font_size)
            }
            fn measure(
                &self,
                &(chars, font_size): &(usize, f32),
                max_width: Option<Points>,
            ) -> Size<Points> {
                let char_w = 8.0 * (font_size / super::BOT_COMPOSER_INPUT_FONT_SIZE);
                let line_h = (font_size * 1.4).max(16.0);
                let natural_w = (chars as f32) * char_w;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 => {
                        let wrapped_w = natural_w * self.wrap_extra_factor;
                        if wrapped_w > max {
                            Size {
                                width: Points(max),
                                height: Points((wrapped_w / max).ceil().max(2.0) * line_h),
                            }
                        } else {
                            Size {
                                width: Points(wrapped_w),
                                height: Points(line_h),
                            }
                        }
                    }
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(line_h),
                    },
                }
            }
            fn layout(&self, _: &(usize, f32), _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn DirectStageScaled() -> impl IntoElement {
            let bot = BotRecord {
                id: BotId::new(),
                slug: "bot-scaled".into(),
                name: "ScaledBot".into(),
                description: "Test Bot".into(),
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
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            };
            let bot_id = bot.id.clone();
            let mut snap = BotSpaceSnapshot::default();
            snap.appearance.interface_font_family = Some("Inter Variable".into());
            snap.statuses.push(BotStatusSnapshot {
                bot,
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            });
            let snapshot = signal(snap.clone());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(false);
            let runtime_picker = BotRuntimePickerSignals::new();
            let inspector_open = signal(false);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    reply_quote,
                    signal(None),
                    quick_menu_open,
                    runtime_menu_open,
                    signal(false),
                    signal(false),
                    runtime_picker,
                    inspector_open,
                    inspector_tab,
                    avatar_clock,
                ))
        }

        fn settle(
            core: &mut Core<ScaledTextEngine>,
            input_id: &mut Option<NodeId>,
            input_frame: &mut Option<Bounds<Points>>,
        ) -> usize {
            let mut commits = 0;
            for _ in 0..10 {
                let mut events = Vec::new();
                core.take_events(&mut events);
                let had_events = !events.is_empty();
                for ev in events {
                    match ev {
                        JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } => {
                            core.component_layout(host, id, &listener, frame);
                        }
                        JsEvent::Event(id, kind, payload) => {
                            core.component_event(id, kind, &payload);
                        }
                        _ => {}
                    }
                }
                if let Some(batch) = core.commit() {
                    commits += 1;
                    for item in batch.items {
                        match item {
                            MountItem::Create {
                                id,
                                kind: ViewKind::Input,
                            } => {
                                *input_id = Some(id);
                            }
                            MountItem::Frame { id, frame } if Some(id) == *input_id => {
                                *input_frame = Some(frame);
                            }
                            _ => {}
                        }
                    }
                } else if !had_events {
                    break;
                }
            }
            commits
        }

        fn simulate_input_change(
            core: &mut Core<ScaledTextEngine>,
            id: NodeId,
            text: &str,
            count: u32,
        ) {
            core.input_changed(id, text, count);
            core.component_event(
                id,
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: text.to_string(),
                    count,
                },
            );
        }

        // Case 1: font_scale = 1.25 widens glyphs by 25%. A draft that would fit
        // at unscaled 13.5px (8pt/char) but wraps at 16.875px (10pt/char) must
        // switch immediately to Full without waiting for extra characters.
        let mut core = Core::new(
            ScaledTextEngine {
                wrap_extra_factor: 1.0,
            },
            Size {
                width: Points(640.0),
                height: Points(680.0),
            },
        );
        core.set_font_scale(1.25);
        core.set_environment(Environment {
            font_scale: 1.25,
            ..Environment::default()
        });
        let root = Root::new::<DirectStageScaled>(|| ());
        core.mount_root(&root);
        let mut input_id = None;
        let mut input_frame = None;
        settle(&mut core, &mut input_id, &mut input_frame);

        let id = input_id.expect("scaled input mounted");
        let slim_frame = input_frame.expect("scaled slim frame");
        assert!(slim_frame.size.height.0 <= super::BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT + 0.5);

        let wrap_w = (slim_frame.size.width.0 - super::BOT_COMPOSER_INPUT_TEXT_INSET).max(1.0);
        // Pick a char count that wraps at 10pt/char (1.25x) but would NOT wrap at 8pt/char (1.0x).
        let scaled_wrap_chars = ((wrap_w / 10.0).floor() as usize) + 1;
        assert!(
            (scaled_wrap_chars as f32) * 8.0 < wrap_w - 10.0,
            "test draft ({scaled_wrap_chars} chars) should sit well inside unscaled wrap width {wrap_w}"
        );
        simulate_input_change(&mut core, id, &"测".repeat(scaled_wrap_chars), 1);
        let commits = settle(&mut core, &mut input_id, &mut input_frame);
        let full_frame = input_frame.expect("scaled full frame");
        assert!(
            full_frame.size.height.0 >= super::BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT - 0.5,
            "draft wrapping at font_scale=1.25 must expand immediately to Full, got height {}",
            full_frame.size.height.0
        );
        assert!(commits <= 3, "must settle without oscillating ({commits})");

        // Case 2: Even when real multiline input wrapping wraps 15% earlier than
        // single-line `measure_text`, `on_content_size_change` calibrates
        // `slim_wrap_cap` and switches immediately to Full without oscillating.
        let mut wrap_core = Core::new(
            ScaledTextEngine {
                wrap_extra_factor: 1.15,
            },
            Size {
                width: Points(640.0),
                height: Points(680.0),
            },
        );
        let wrap_root = Root::new::<DirectStageScaled>(|| ());
        wrap_core.mount_root(&wrap_root);
        let mut wrap_id = None;
        let mut wrap_frame = None;
        settle(&mut wrap_core, &mut wrap_id, &mut wrap_frame);

        let wid = wrap_id.expect("wrap input mounted");
        let w_slim = wrap_frame.expect("wrap slim frame");
        let content_w =
            (w_slim.size.width.0 - 2.0 * super::BOT_COMPOSER_INPUT_HORIZONTAL_PADDING).max(1.0);
        let base_wrap_w = (w_slim.size.width.0 - super::BOT_COMPOSER_INPUT_TEXT_INSET).max(1.0);
        // Single-line measure_text sees `chars * 8.0 <= base_wrap_w`, while
        // wrapped layout sees `chars * 8.0 * 1.15 > content_w`.
        let mismatch_chars = ((content_w / (8.0 * 1.15)).floor() as usize) + 1;
        assert!(
            (mismatch_chars as f32) * 8.0 < base_wrap_w,
            "single-line measure_text should still think {mismatch_chars} chars fits ({} < {base_wrap_w})",
            (mismatch_chars as f32) * 8.0
        );

        simulate_input_change(&mut wrap_core, wid, &"字".repeat(mismatch_chars), 1);
        let wrap_commits = settle(&mut wrap_core, &mut wrap_id, &mut wrap_frame);
        let w_full = wrap_frame.expect("calibrated full frame");
        assert!(
            w_full.size.height.0 >= super::BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT - 0.5,
            "on_content_size_change wrap calibration must expand to Full immediately, got height {}",
            w_full.size.height.0
        );
        assert!(
            wrap_commits <= 4,
            "calibrated Slim -> Full transition must settle cleanly ({wrap_commits})"
        );

        // Shortening the draft collapses cleanly back to Slim mode.
        simulate_input_change(&mut wrap_core, wid, "短", 2);
        settle(&mut wrap_core, &mut wrap_id, &mut wrap_frame);
        let w_collapsed = wrap_frame.expect("calibrated collapsed frame");
        assert!(
            w_collapsed.size.height.0 <= super::BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT + 0.5,
            "shortening draft after wrap calibration must collapse back to Slim, got height {}",
            w_collapsed.size.height.0
        );
    }

    #[test]
    fn direct_chat_composer_auto_switches_slim_to_full_without_oscillation() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue, Points,
            Size, TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotPredictedInput, BotSpaceBridge, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct FixedWidthTextEngine;

        impl TextEngine for FixedWidthTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        use nsh_core::element::JsEvent;

        fn build_direct_stage(predicted_text: Option<String>) -> impl IntoElement {
            let bot = BotRecord {
                id: BotId::new(),
                slug: "bot-composer".into(),
                name: "ComposerBot".into(),
                description: "Test Bot".into(),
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
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            };
            let bot_id = bot.id.clone();
            let mut snap = BotSpaceSnapshot::default();
            snap.statuses.push(BotStatusSnapshot {
                bot,
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            });
            if let Some(pred) = predicted_text {
                snap.direct_predicted_input = Some(BotPredictedInput {
                    item_id: "pred-1".into(),
                    text: pred,
                });
            }
            let snapshot = signal(snap.clone());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(false);
            let runtime_picker = BotRuntimePickerSignals::new();
            let inspector_open = signal(false);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    reply_quote,
                    signal(None),
                    quick_menu_open,
                    runtime_menu_open,
                    signal(false),
                    signal(false),
                    runtime_picker,
                    inspector_open,
                    inspector_tab,
                    avatar_clock,
                ))
        }

        #[component]
        fn DirectStageEmpty() -> impl IntoElement {
            build_direct_stage(None)
        }

        #[component]
        fn DirectStageLongPredicted() -> impl IntoElement {
            build_direct_stage(Some("a".repeat(42)))
        }

        fn settle_and_track_input(
            core: &mut Core<FixedWidthTextEngine>,
            input_id: &mut Option<NodeId>,
            input_frame: &mut Option<Bounds<Points>>,
        ) -> usize {
            let mut commits = 0;
            for _ in 0..8 {
                let mut events = Vec::new();
                core.take_events(&mut events);
                let had_events = !events.is_empty();
                for ev in events {
                    match ev {
                        JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } => {
                            core.component_layout(host, id, &listener, frame);
                        }
                        JsEvent::Event(id, kind, payload) => {
                            core.component_event(id, kind, &payload);
                        }
                        _ => {}
                    }
                }
                if let Some(batch) = core.commit() {
                    commits += 1;
                    for item in batch.items {
                        match item {
                            MountItem::Create {
                                id,
                                kind: ViewKind::Input,
                            } => {
                                if let Some(existing) = *input_id {
                                    assert_eq!(
                                        id, existing,
                                        "Input node must remain mounted across Slim <-> Full transitions"
                                    );
                                }
                                *input_id = Some(id);
                            }
                            MountItem::Frame { id, frame } if Some(id) == *input_id => {
                                *input_frame = Some(frame);
                            }
                            _ => {}
                        }
                    }
                } else if !had_events {
                    break;
                }
            }
            commits
        }

        // Narrow stage (540pt) where Slim input slot is well under 48 * 8pt = 384pt.
        let mut core = Core::new(
            FixedWidthTextEngine,
            Size {
                width: Points(540.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<DirectStageEmpty>(|| ());
        core.mount_root(&root);
        let mut input_id = None;
        let mut input_frame = None;
        settle_and_track_input(&mut core, &mut input_id, &mut input_frame);

        let id = input_id.expect("composer input mounted");
        let slim_frame = input_frame.expect("initial slim input frame");
        assert!(
            slim_frame.size.height.0 <= super::BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT + 0.5,
            "empty draft should mount in Slim mode, got height {}",
            slim_frame.size.height.0
        );

        // Compute text shorter than 48 chars that exceeds Slim input's measured wrap width.
        let wrap_w = (slim_frame.size.width.0 - super::BOT_COMPOSER_INPUT_TEXT_INSET).max(1.0);
        let chars_to_wrap = ((wrap_w / 8.0).floor() as usize) + 2;
        assert!(
            chars_to_wrap < 48,
            "expected narrow Slim slot to wrap before 48 chars, got {chars_to_wrap} (slim_w={})",
            slim_frame.size.width.0
        );
        let wrapping_draft = "a".repeat(chars_to_wrap);

        // 1. Typing text that wraps past 1 Slim line switches immediately to Full.
        core.component_event(
            id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: wrapping_draft,
                count: 1,
            },
        );
        let commits_after_wrap = settle_and_track_input(&mut core, &mut input_id, &mut input_frame);
        let full_frame = input_frame.expect("full input frame");
        assert!(
            full_frame.size.height.0 >= super::BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT - 0.5,
            "wrapping draft ({chars_to_wrap} chars) must expand to Full mode, got height {}",
            full_frame.size.height.0
        );
        assert!(
            full_frame.size.width.0 > slim_frame.size.width.0 + 20.0,
            "Full input should span wider than Slim input ({} vs {})",
            full_frame.size.width.0,
            slim_frame.size.width.0
        );
        assert!(
            commits_after_wrap <= 3,
            "Slim -> Full transition must settle without oscillating, took {commits_after_wrap} commits"
        );

        // 2. Deleting back down to a short single-line draft collapses back to Slim.
        core.component_event(
            id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "hi".into(),
                count: 2,
            },
        );
        settle_and_track_input(&mut core, &mut input_id, &mut input_frame);
        let collapsed_frame = input_frame.expect("collapsed slim frame");
        assert!(
            collapsed_frame.size.height.0 <= super::BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT + 0.5,
            "short draft must collapse back to Slim mode, got height {}",
            collapsed_frame.size.height.0
        );

        // 3. Active IME composition that wraps past 1 Slim line expands to Full immediately.
        core.component_event(
            id,
            EventKind::CompositionChange,
            &EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(true)),
                ("text", PayloadValue::Str("中".repeat(chars_to_wrap))),
            ]),
        );
        settle_and_track_input(&mut core, &mut input_id, &mut input_frame);
        let composing_frame = input_frame.expect("composing full frame");
        assert!(
            composing_frame.size.height.0 >= super::BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT - 0.5,
            "wrapping IME composition must expand to Full mode, got height {}",
            composing_frame.size.height.0
        );

        // Ending IME composition without committing collapses back to Slim.
        core.component_event(
            id,
            EventKind::CompositionChange,
            &EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(false)),
                ("text", PayloadValue::Str(String::new())),
            ]),
        );
        settle_and_track_input(&mut core, &mut input_id, &mut input_frame);
        let ended_frame = input_frame.expect("post-composition slim frame");
        assert!(
            ended_frame.size.height.0 <= super::BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT + 0.5,
            "clearing IME composition must return to Slim mode, got height {}",
            ended_frame.size.height.0
        );

        // 4. Empty draft with a predicted follow-up that wraps past 1 Slim line opens in Full.
        let mut pred_core = Core::new(
            FixedWidthTextEngine,
            Size {
                width: Points(540.0),
                height: Points(680.0),
            },
        );
        let pred_root = Root::new::<DirectStageLongPredicted>(|| ());
        pred_core.mount_root(&pred_root);
        let mut pred_input_id = None;
        let mut pred_input_frame = None;
        settle_and_track_input(&mut pred_core, &mut pred_input_id, &mut pred_input_frame);
        let pred_frame = pred_input_frame.expect("predicted input frame");
        assert!(
            pred_frame.size.height.0 >= super::BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT - 0.5,
            "long predicted input on empty draft must expand to Full mode, got height {}",
            pred_frame.size.height.0
        );
    }

    #[test]
    fn room_chat_composer_auto_switches_slim_to_full_without_oscillation() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotRoomRecord, BotRoomReplyMode, BotStatusSnapshot, SessionToolSettings,
            WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct FixedWidthTextEngine;

        impl TextEngine for FixedWidthTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn RoomComposerStage() -> impl IntoElement {
            let bot = BotRecord {
                id: BotId::new(),
                slug: "bot-room-member".into(),
                name: "RoomBot".into(),
                description: "Test Room Bot".into(),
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
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            };
            let bot_id = bot.id.clone();
            let room_id = "room-composer-test".to_string();
            let mut snap = BotSpaceSnapshot::default();
            snap.statuses.push(BotStatusSnapshot {
                bot,
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            });
            snap.rooms.push(BotRoomRecord {
                id: room_id.clone(),
                group_id: None,
                title: "Test Room".into(),
                member_bot_ids: vec![bot_id.clone()],
                member_refs: Vec::new(),
                lead_bot_id: bot_id,
                reply_mode: BotRoomReplyMode::default(),
                last_addressed_bot_id: None,
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            });
            let snapshot = signal(snap.clone());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let inspector_open = signal(false);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_room_chat_stage(
                    room_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    reply_quote,
                    signal(None),
                    inspector_open,
                    inspector_tab,
                    avatar_clock,
                ))
        }

        use nsh_core::element::JsEvent;

        let mut core = Core::new(
            FixedWidthTextEngine,
            Size {
                width: Points(360.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<RoomComposerStage>(|| ());
        core.mount_root(&root);

        let settle = |core: &mut Core<FixedWidthTextEngine>,
                      input_id: &mut Option<NodeId>,
                      input_frame: &mut Option<Bounds<Points>>| {
            let mut commits = 0;
            for _ in 0..8 {
                let mut events = Vec::new();
                core.take_events(&mut events);
                let had_events = !events.is_empty();
                for ev in events {
                    match ev {
                        JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } => {
                            core.component_layout(host, id, &listener, frame);
                        }
                        JsEvent::Event(id, kind, payload) => {
                            core.component_event(id, kind, &payload);
                        }
                        _ => {}
                    }
                }
                if let Some(batch) = core.commit() {
                    commits += 1;
                    for item in batch.items {
                        match item {
                            MountItem::Create {
                                id,
                                kind: ViewKind::Input,
                            } => {
                                if let Some(existing) = *input_id {
                                    assert_eq!(id, existing);
                                }
                                *input_id = Some(id);
                            }
                            MountItem::Frame { id, frame } if Some(id) == *input_id => {
                                *input_frame = Some(frame);
                            }
                            _ => {}
                        }
                    }
                } else if !had_events {
                    break;
                }
            }
            commits
        };

        let mut input_id = None;
        let mut input_frame = None;
        settle(&mut core, &mut input_id, &mut input_frame);

        let id = input_id.expect("room composer input mounted");
        let slim_frame = input_frame.expect("initial room slim frame");
        assert!(slim_frame.size.height.0 <= super::BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT + 0.5);

        let wrap_w = (slim_frame.size.width.0 - super::BOT_COMPOSER_INPUT_TEXT_INSET).max(1.0);
        let chars_to_wrap = ((wrap_w / 8.0).floor() as usize) + 2;
        assert!(chars_to_wrap < 48);

        core.component_event(
            id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "b".repeat(chars_to_wrap),
                count: 1,
            },
        );
        let commits = settle(&mut core, &mut input_id, &mut input_frame);
        let full_frame = input_frame.expect("room full frame");
        assert!(full_frame.size.height.0 >= super::BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT - 0.5);
        assert!(commits <= 3);

        core.component_event(
            id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "ok".into(),
                count: 2,
            },
        );
        settle(&mut core, &mut input_id, &mut input_frame);
        let collapsed_frame = input_frame.expect("room collapsed frame");
        assert!(collapsed_frame.size.height.0 <= super::BOT_COMPOSER_SLIM_INPUT_MAX_HEIGHT + 0.5);
    }

    #[test]
    fn direct_chat_runtime_popover_floats_and_hides_authorize_project_offer() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotOfferCard,
            BotRecord, BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        fn build_stage(runtime_open_initial: bool) -> impl IntoElement {
            let bot = BotRecord {
                id: BotId::new(),
                slug: "bot-overlay".into(),
                name: "OverlayBot".into(),
                description: "Test Bot".into(),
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
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            };
            let bot_id = bot.id.clone();
            let mut snap = BotSpaceSnapshot::default();
            snap.statuses.push(BotStatusSnapshot {
                bot,
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            });
            snap.direct_offers.push(BotOfferCard {
                offer_id: "authorize_project:p1".into(),
                kind: "authorize_project".into(),
                title: "Authorize access to flink-job".into(),
                description: "Allow this Bot to delegate worktree workers inside flink-job.".into(),
                action_label: "Authorize project".into(),
                payload: serde_json::Value::Null,
                accepted: false,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            });
            for idx in 0..8 {
                snap.direct_timeline.push(make_item(
                    idx + 1,
                    1_000 + idx * 100,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: format!("Message #{idx}"),
                        ..Default::default()
                    }),
                ));
            }
            let snapshot = signal(snap.clone());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(runtime_open_initial);
            let runtime_picker = BotRuntimePickerSignals::new();
            let inspector_open = signal(false);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    reply_quote,
                    signal(None),
                    quick_menu_open,
                    runtime_menu_open,
                    signal(false),
                    signal(false),
                    runtime_picker,
                    inspector_open,
                    inspector_tab,
                    avatar_clock,
                ))
        }

        #[component]
        fn StageClosed() -> impl IntoElement {
            build_stage(false)
        }

        #[component]
        fn StageOpen() -> impl IntoElement {
            build_stage(true)
        }

        let measure_stage = |root: Root| {
            let mut core = Core::new(
                SimpleTextEngine,
                Size {
                    width: Points(960.0),
                    height: Points(680.0),
                },
            );
            core.mount_root(&root);
            let batch = core.commit().expect("commit stage");
            let mut scroll_node = None;
            let mut scroll_frame = None;
            let mut saw_auth_offer_text = false;
            for item in batch.items {
                match item {
                    MountItem::Create {
                        id,
                        kind: ViewKind::Scroll,
                    } if scroll_node.is_none() => {
                        scroll_node = Some(id);
                    }
                    MountItem::Frame { id, frame } if Some(id) == scroll_node => {
                        scroll_frame = Some(frame);
                    }
                    MountItem::Text { text, .. }
                        if text.text.contains("Authorize access to")
                            || text.text.contains("Authorize project") =>
                    {
                        saw_auth_offer_text = true;
                    }
                    _ => {}
                }
            }
            (
                scroll_frame.expect("conversation scroll frame"),
                saw_auth_offer_text,
            )
        };

        let (closed_frame, closed_saw_auth) = measure_stage(Root::new::<StageClosed>(|| ()));
        let (open_frame, open_saw_auth) = measure_stage(Root::new::<StageOpen>(|| ()));

        assert!(
            !closed_saw_auth && !open_saw_auth,
            "authorize_project offer cards must never render in direct chat"
        );
        assert!(
            (closed_frame.size.height.0 - open_frame.size.height.0).abs() < 0.5,
            "opening runtime popover must float over stream without shrinking scroll height: closed={}, open={}",
            closed_frame.size.height.0,
            open_frame.size.height.0
        );
    }

    #[test]
    fn direct_chat_empty_state_hides_top_floating_capsule() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        fn build_stage(with_message: bool) -> impl IntoElement {
            let bot = BotRecord {
                id: BotId::new(),
                slug: "bot-empty".into(),
                name: "UniqueCapsuleBot".into(),
                description: "Helper".into(),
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
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            };
            let bot_id = bot.id.clone();
            let mut snap = BotSpaceSnapshot::default();
            snap.statuses.push(BotStatusSnapshot {
                bot,
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            });
            if with_message {
                snap.direct_timeline.push(make_item(
                    1,
                    1_000,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: "hello".into(),
                        ..Default::default()
                    }),
                ));
            }
            let snapshot = signal(snap.clone());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(false);
            let runtime_picker = BotRuntimePickerSignals::new();
            let inspector_open = signal(false);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    reply_quote,
                    signal(None),
                    quick_menu_open,
                    runtime_menu_open,
                    signal(false),
                    signal(false),
                    runtime_picker,
                    inspector_open,
                    inspector_tab,
                    avatar_clock,
                ))
        }

        #[component]
        fn EmptyStage() -> impl IntoElement {
            build_stage(false)
        }

        #[component]
        fn ActiveStage() -> impl IntoElement {
            build_stage(true)
        }

        let count_bot_name_nodes = |root: Root| {
            let mut core = Core::new(
                SimpleTextEngine,
                Size {
                    width: Points(960.0),
                    height: Points(680.0),
                },
            );
            core.mount_root(&root);
            let batch = core.commit().expect("commit stage");
            batch
                .items
                .into_iter()
                .filter(|item| {
                    matches!(
                        item,
                        MountItem::Text { text, .. } if text.text == "UniqueCapsuleBot"
                    )
                })
                .count()
        };

        // Empty state renders the Bot name only once (in the central hero), never duplicated
        // in the top floating capsule; once messages exist, the top capsule renders it once.
        assert_eq!(count_bot_name_nodes(Root::new::<EmptyStage>(|| ())), 1);
        assert_eq!(count_bot_name_nodes(Root::new::<ActiveStage>(|| ())), 1);
    }

    #[test]
    fn sending_in_room_or_other_bot_never_triggers_generating_on_idle_bot() {
        use crate::bridge::{BotSpaceSnapshot, BotSpaceViewTarget};
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        let idle_bot_id = BotId::new();
        let other_bot_id = BotId::new();
        let mut status = BotStatusSnapshot {
            bot: BotRecord {
                id: idle_bot_id.clone(),
                slug: "idle-bot".into(),
                name: "IdleBot".into(),
                description: "Helper".into(),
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
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };

        let mut snap = BotSpaceSnapshot {
            is_sending: true,
            sending_bot_ids: vec![other_bot_id],
            sending_room_ids: vec!["room_test".to_string()],
            target: BotSpaceViewTarget::Bot(idle_bot_id.clone()),
            direct_session_running: Some(false),
            ..Default::default()
        };

        assert!(!snap.is_sending_bot(&idle_bot_id));
        assert!(snap.is_sending_room("room_test"));
        assert!(!snap.is_direct_bot_generating(&idle_bot_id, &status));

        // Even when the bot's aggregate expression is `Working` (e.g. replying in a
        // group room), an idle 1:1 home session (`direct_session_running == Some(false)`)
        // must NOT show the 1:1 typing bubble or Thinking dots.
        status.expression = BotExpressionState::Working;
        assert!(!snap.is_direct_bot_generating(&idle_bot_id, &status));
        let (motion, _, _) = super::derive_direct_avatar_behavior_with_session_state(
            &status,
            &[],
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            Some(false),
            &[],
        );
        assert_eq!(motion, vibex_ui::bot_avatar::AvatarMotionState::Idle);

        // Once the 1:1 home session itself starts running or sending, it DOES show generating.
        snap.direct_session_running = Some(true);
        assert!(snap.is_direct_bot_generating(&idle_bot_id, &status));
        let (motion_running, _, _) = super::derive_direct_avatar_behavior_with_session_state(
            &status,
            &[],
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            Some(true),
            &[],
        );
        assert_eq!(
            motion_running,
            vibex_ui::bot_avatar::AvatarMotionState::Thinking
        );

        // An unresolved PermissionRequest in the timeline keeps the avatar Blocked until
        // either PermissionResolution lands or the request ID is optimistically suppressed.
        let req_id = vibex_core::RequestId::parse("request_opt_avatar").expect("request id");
        let perm_timeline = vec![vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: vibex_core::VibexSessionId::new(),
            sequence: 1,
            timestamp_ms: 1_000,
            source: vibex_core::TimelineSource::Provider,
            kind: vibex_core::TimelineItemKind::PermissionRequest,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: vibex_core::TimelinePayload::PermissionRequest(
                vibex_core::PermissionRequest {
                    id: req_id.clone(),
                    session_id: vibex_core::VibexSessionId::new(),
                    project_id: None,
                    workspace_id: None,
                    provider_request_id: None,
                    risk_category: vibex_core::PermissionRiskCategory::Command,
                    title: "Run cargo test".to_string(),
                    details: Vec::new(),
                    allowed_responses: vec![vibex_core::PermissionResponseKind::Approve],
                    response_options: Vec::new(),
                    status: vibex_core::PermissionRequestStatus::Pending,
                    requested_at_ms: 1_000,
                    expires_at_ms: None,
                },
            ),
        }];
        let (blocked_motion, _, _) = super::derive_direct_avatar_behavior_with_session_state(
            &status,
            &perm_timeline,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            Some(true),
            &[],
        );
        assert_eq!(
            blocked_motion,
            vibex_ui::bot_avatar::AvatarMotionState::Blocked
        );

        let suppressed = vec![req_id.as_str().to_string()];
        let (unblocked_motion, _, _) = super::derive_direct_avatar_behavior_with_session_state(
            &status,
            &perm_timeline,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            Some(true),
            &suppressed,
        );
        assert_eq!(
            unblocked_motion,
            vibex_ui::bot_avatar::AvatarMotionState::Thinking
        );
    }

    #[test]
    fn direct_entries_hide_internal_greeting_trigger_and_surface_deduped_forms() {
        use vibex_core::{
            AgentMessagePayload, BOT_FIRST_LOOK_GREETING_POLICY_ID, ElicitationRequest,
            ElicitationRequestStatus, MessageProvenance, RequestId, TimelinePayload,
            UiInteractionMode, UiSurfaceId, UiSurfaceMode, UiSurfacePayload, UiSurfaceStatus,
            UserMessagePayload, VibexSessionId,
        };

        let session_id = VibexSessionId::new();
        let surface_id = UiSurfaceId::new();
        let timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Internal greeting bootstrap prompt".into(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    delivery: Default::default(),
                    provenance: MessageProvenance::SystemContinuation {
                        policy_id: BOT_FIRST_LOOK_GREETING_POLICY_ID.into(),
                        trigger_event_id: String::new(),
                    },
                }),
            ),
            make_item(
                2,
                1_500,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "嗨，我是你的专属小助手，有什么事随时找我！".into(),
                    is_final: true,
                }),
            ),
            make_item(
                3,
                2_000,
                TimelinePayload::ElicitationRequest(ElicitationRequest {
                    id: RequestId::new(),
                    session_id: session_id.clone(),
                    provider_request_id: None,
                    tool_call_id: None,
                    message: "你更喜欢哪种汇报节奏？".into(),
                    title: Some("选择节奏".into()),
                    description: None,
                    fields: Vec::new(),
                    status: ElicitationRequestStatus::Pending,
                    requested_at_ms: 2_000,
                }),
            ),
            make_item(
                4,
                2_500,
                TimelinePayload::UiSurface(UiSurfacePayload {
                    surface_id: surface_id.clone(),
                    revision: 1,
                    mode: UiSurfaceMode::Spec,
                    interaction: UiInteractionMode::Blocking,
                    status: UiSurfaceStatus::Waiting,
                    title: "偏好设置".into(),
                    subtitle: None,
                    origin_label: "Bot".into(),
                    spec: None,
                    html_meta: None,
                    fallback_markdown: String::new(),
                    pinned: false,
                }),
            ),
            make_item(
                5,
                2_800,
                TimelinePayload::UiSurface(UiSurfacePayload {
                    surface_id: surface_id.clone(),
                    revision: 2,
                    mode: UiSurfaceMode::Spec,
                    interaction: UiInteractionMode::Blocking,
                    status: UiSurfaceStatus::Waiting,
                    title: "偏好设置（已更新）".into(),
                    subtitle: None,
                    origin_label: "Bot".into(),
                    spec: None,
                    html_meta: None,
                    fallback_markdown: String::new(),
                    pinned: false,
                }),
            ),
        ];

        let (entries, has_streaming) = super::collect_direct_chat_entries(&timeline);
        assert!(!has_streaming);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].kind(), super::DirectEntryKind::Bot);
        assert_eq!(entries[1].kind(), super::DirectEntryKind::Form);
        assert!(matches!(
            &entries[2],
            super::DirectRenderEntry::UiSurface { surface_id: sid, .. } if sid == &surface_id
        ));

        // Internal greeting trigger must NOT count as a human user turn.
        let (user_count, reply_count) = super::direct_timeline_counts(&timeline);
        assert_eq!(user_count, 0);
        assert_eq!(reply_count, 1);
    }

    #[test]
    fn direct_entries_hide_worker_wake_and_system_continuation_prompts() {
        use vibex_core::{
            AgentMessagePayload, MessageProvenance, TimelinePayload, UserMessagePayload,
        };

        let timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "帮我检查一下 git status".into(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    delivery: Default::default(),
                    provenance: MessageProvenance::human_input(),
                }),
            ),
            make_item(
                2,
                2_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "[From Worker Coordinator · worker_wake · authority=info_only]\nDelegated worker update(s) ready for review.".into(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    delivery: Default::default(),
                    provenance: MessageProvenance::SystemContinuation {
                        policy_id: "bot:worker_wake".into(),
                        trigger_event_id: "bot-wake-1".into(),
                    },
                }),
            ),
            make_item(
                3,
                2_500,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "检查完成了，当前工作区干净。".into(),
                    is_final: true,
                }),
            ),
        ];

        let (entries, has_streaming) = super::collect_direct_chat_entries(&timeline);
        assert!(!has_streaming);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].kind(), super::DirectEntryKind::User);
        assert_eq!(entries[1].kind(), super::DirectEntryKind::Bot);

        let (user_count, reply_count) = super::direct_timeline_counts(&timeline);
        assert_eq!(user_count, 1);
        assert_eq!(reply_count, 1);
    }

    #[test]
    fn turn_tool_activities_coalesce_updates_suppress_predict_and_include_workers() {
        use vibex_core::{
            AgentDelegationId, BotId, BotWorkerSummary, TimelinePayload, ToolCallPayload,
            ToolCallStatus, UserMessagePayload,
        };

        let timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "帮我查一下今天的 PR".into(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    delivery: Default::default(),
                    provenance: Default::default(),
                }),
            ),
            make_item(
                2,
                1_100,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tc_predict".into(),
                    tool_name: "Agent-delegation_vibex_predict_input".into(),
                    status: ToolCallStatus::Completed,
                    summary: "predict".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            make_item(
                3,
                1_200,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tc_delegate".into(),
                    tool_name: "Agent-delegation_vibex_delegate".into(),
                    status: ToolCallStatus::Started,
                    summary: "Inspect open PRs".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            make_item(
                4,
                1_600,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tc_delegate".into(),
                    tool_name: "Agent-delegation_vibex_delegate".into(),
                    status: ToolCallStatus::Completed,
                    summary: "Inspect open PRs".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
        ];

        let workers = vec![BotWorkerSummary {
            delegation_id: AgentDelegationId::new(),
            bot_id: BotId::new(),
            parent_session_id: None,
            item_id: None,
            item_number: None,
            child_session_id: None,
            project_id: None,
            workspace_id: None,
            title: "PR 巡检任务".into(),
            status: "running".into(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: 1_700,
        }];

        let summary = super::collect_turn_tool_activities(
            &timeline,
            &workers,
            crate::bridge::BotSpaceLocale::ZhCn,
        );
        // `vibex_predict_input` is suppressed, `tc_delegate` is coalesced to 1 completed row,
        // and the active background worker adds 1 running row.
        assert_eq!(summary.items.len(), 2);
        assert_eq!(summary.running_count, 1);
        assert_eq!(
            summary.items[0].state,
            super::BotToolActivityState::Completed
        );
        assert_eq!(summary.items[1].state, super::BotToolActivityState::Running);
        assert!(
            summary
                .headline(true, crate::bridge::BotSpaceLocale::ZhCn)
                .contains("PR 巡检任务")
        );
    }

    #[test]
    fn active_plan_picks_latest_plan_or_todo_and_tracks_completion() {
        use vibex_core::{
            PlanPayload, PlanStepPayload, PlanStepStatus, TimelinePayload, TodoUpdatePayload,
        };

        let timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::Plan(PlanPayload {
                    title: "旧计划".into(),
                    steps: vec![PlanStepPayload {
                        title: "步骤 A".into(),
                        status: PlanStepStatus::Completed,
                    }],
                }),
            ),
            make_item(
                2,
                2_000,
                TimelinePayload::TodoUpdate(TodoUpdatePayload {
                    title: "本周发布计划".into(),
                    items: vec![
                        PlanStepPayload {
                            title: "核对变更日志".into(),
                            status: PlanStepStatus::Completed,
                        },
                        PlanStepPayload {
                            title: "派发后台 Agent 跑测试".into(),
                            status: PlanStepStatus::Running,
                        },
                        PlanStepPayload {
                            title: "汇总结果给用户".into(),
                            status: PlanStepStatus::Pending,
                        },
                    ],
                    raw_extension: None,
                }),
            ),
        ];

        let plan = super::collect_active_plan(&timeline).expect("active plan");
        assert_eq!(plan.title, "本周发布计划");
        assert_eq!(plan.completed_count, 1);
        assert_eq!(plan.total_count, 3);
        assert_eq!(plan.running_step.as_deref(), Some("派发后台 Agent 跑测试"));
        assert!(!plan.all_completed);
    }

    #[test]
    fn room_bot_fallback_monogram_handles_latin_cjk_and_blank_labels() {
        assert_eq!(super::room_bot_fallback_monogram("小猫"), "小");
        assert_eq!(super::room_bot_fallback_monogram("  atlas"), "A");
        assert_eq!(super::room_bot_fallback_monogram("   "), "B");
    }

    #[test]
    fn direct_composer_queue_tray_memo_ignores_streaming_and_tracks_queue_changes() {
        use vibex_core::{
            AgentMessagePayload, AgentSessionSafety, BotAutonomyPreset, BotAvatar,
            BotExecutionPolicy, BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig,
            BotRecord, BotReplyStyle, BotStatusSnapshot, SessionToolSettings, TimelinePayload,
            VibexSessionId, WorkspaceId,
        };

        use crate::{
            bridge::{BotComposerQueueItem, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        let bot_id = BotId::new();
        let sid = VibexSessionId::new();
        let scope_key = BotSpaceSnapshot::bot_session_scope_key(&bot_id, &sid);
        let bot = BotRecord {
            id: bot_id.clone(),
            slug: "bot-queue-memo".into(),
            name: "QueueBot".into(),
            description: "Test Bot".into(),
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
            home_session_id: Some(sid),
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };

        let mut snap = BotSpaceSnapshot::default();
        snap.statuses.push(BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Working,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        });
        snap.direct_session_running = Some(true);
        snap.composer_queue.insert(
            scope_key.clone(),
            vec![BotComposerQueueItem {
                id: 1,
                text: "Steer me now".into(),
                attachments: Vec::new(),
                created_at_ms: 2_000,
            }],
        );

        let theme = SpaceTheme::from_snapshot(&snap);
        let initial = super::direct_composer_queue_tray_memo(&snap, &bot_id, theme)
            .expect("queued item should produce tray memo");

        // High-frequency streaming chunks, tool updates, and revision bumps must NOT
        // change the memo key so the queue tray buttons stay mounted.
        snap.revision = 42;
        snap.direct_timeline.push(make_item(
            1,
            2_100,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "Streaming chunk 1...".into(),
                is_final: false,
            }),
        ));
        snap.direct_timeline.push(make_item(
            2,
            2_200,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "Streaming chunk 1... chunk 2...".into(),
                is_final: false,
            }),
        ));
        snap.statuses[0].expression = BotExpressionState::Idle;
        snap.direct_session_running = Some(false);
        let during_stream = super::direct_composer_queue_tray_memo(&snap, &bot_id, theme)
            .expect("queued item should remain present");
        assert!(
            initial == during_stream,
            "streaming timeline updates must not invalidate the direct queue tray memo"
        );

        // Pausing the queue updates the memo.
        snap.composer_queue_paused.push(scope_key.clone());
        let paused = super::direct_composer_queue_tray_memo(&snap, &bot_id, theme)
            .expect("paused queue tray memo");
        assert!(paused != during_stream);

        // Marking an item as actively steering updates the memo.
        snap.composer_queue_steering.insert(scope_key.clone(), 1);
        let steering = super::direct_composer_queue_tray_memo(&snap, &bot_id, theme)
            .expect("steering queue tray memo");
        assert!(steering != paused);

        // Appending another queued item updates the memo.
        snap.composer_queue
            .get_mut(&scope_key)
            .expect("queue list")
            .push(BotComposerQueueItem {
                id: 2,
                text: "Follow-up".into(),
                attachments: Vec::new(),
                created_at_ms: 2_300,
            });
        let expanded = super::direct_composer_queue_tray_memo(&snap, &bot_id, theme)
            .expect("expanded queue tray memo");
        assert!(expanded != steering);

        // Clearing the queue hides the tray.
        snap.composer_queue.remove(&scope_key);
        assert!(super::direct_composer_queue_tray_memo(&snap, &bot_id, theme).is_none());
    }

    #[test]
    fn room_composer_queue_tray_memo_ignores_streaming_and_tracks_queue_changes() {
        use vibex_core::{BotId, BotRoomRecord, BotRoomReplyMode};

        use crate::{
            bridge::{BotComposerQueueItem, BotRoomStreamingReply, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        let room_id = "room-steer-1".to_string();
        let scope_key = BotSpaceSnapshot::room_scope_key(&room_id);
        let lead_bot = BotId::new();

        let mut snap = BotSpaceSnapshot::default();
        snap.rooms.push(BotRoomRecord {
            id: room_id.clone(),
            group_id: None,
            title: "Design Room".into(),
            member_bot_ids: vec![lead_bot.clone()],
            member_refs: Vec::new(),
            lead_bot_id: lead_bot.clone(),
            reply_mode: BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        });
        snap.composer_queue.insert(
            scope_key.clone(),
            vec![BotComposerQueueItem {
                id: 7,
                text: "Jump into the room".into(),
                attachments: Vec::new(),
                created_at_ms: 2_000,
            }],
        );

        let theme = SpaceTheme::from_snapshot(&snap);
        let initial = super::room_composer_queue_tray_memo(&snap, &room_id, &scope_key, theme)
            .expect("room queue tray memo");

        // Live room streaming replies and snapshot revisions must not invalidate the memo.
        snap.revision = 99;
        snap.room_streaming_replies.push(BotRoomStreamingReply {
            room_id: room_id.clone(),
            bot_id: lead_bot,
            sender_label: "Lead".into(),
            text: "Streaming room reply...".into(),
        });
        let during_stream =
            super::room_composer_queue_tray_memo(&snap, &room_id, &scope_key, theme)
                .expect("room queue tray memo during stream");
        assert!(
            initial == during_stream,
            "room streaming replies must not invalidate the room queue tray memo"
        );

        // Steering / pause / item changes must invalidate the memo.
        snap.composer_queue_paused.push(scope_key.clone());
        let paused = super::room_composer_queue_tray_memo(&snap, &room_id, &scope_key, theme)
            .expect("paused room queue tray memo");
        assert!(paused != during_stream);

        snap.composer_queue_steering.insert(scope_key.clone(), 7);
        let steering = super::room_composer_queue_tray_memo(&snap, &room_id, &scope_key, theme)
            .expect("steering room queue tray memo");
        assert!(steering != paused);

        snap.composer_queue.remove(&scope_key);
        assert!(super::room_composer_queue_tray_memo(&snap, &room_id, &scope_key, theme).is_none());
    }

    #[test]
    fn is_btw_command_handles_multibyte_cjk_and_valid_btw_prefixes() {
        // Multi-byte Chinese / emoji messages where byte index 4 lands inside a char must not panic.
        assert!(!super::is_btw_command(
            "我给你了 vibex 仓库中心的权限，你可以看下现有的 PR 与 issure 了"
        ));
        assert!(!super::is_btw_command("你可以帮我看下 PR 吗"));
        assert!(!super::is_btw_command("你好"));
        assert!(!super::is_btw_command("🚀启动任务"));

        // Short / non-matching ASCII inputs.
        assert!(!super::is_btw_command(""));
        assert!(!super::is_btw_command("hi"));
        assert!(!super::is_btw_command("/btw"));
        assert!(!super::is_btw_command("/btw2 foo"));

        // Valid `/btw` side-question commands (case-insensitive, ASCII & Unicode whitespace).
        assert!(super::is_btw_command("/btw 帮我看下 PR"));
        assert!(super::is_btw_command("/BTW status"));
        assert!(super::is_btw_command("/btw\u{3000}看看进展"));
        assert!(super::is_btw_command("/btw\n换一行提问"));
    }

    #[test]
    fn direct_chat_composer_submits_chinese_message_without_panicking() {
        use std::{cell::RefCell, sync::Arc};

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{IntoElement, JsEvent, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct FixedWidthTextEngine;

        impl TextEngine for FixedWidthTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 8.0),
                    height: Points(20.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot = BotRecord {
            id: BotId::new(),
            slug: "fangfang".into(),
            name: "方方".into(),
            description: "Repo Steward".into(),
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
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };
        let bot_id = bot.id.clone();
        let mut snap = BotSpaceSnapshot::default();
        snap.statuses.push(BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        });
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        type StageSetup = (BotId, BotSpaceSnapshot, Arc<BotSpaceBridge>);
        thread_local! {
            static STAGE_SETUP: RefCell<Option<StageSetup>> = const { RefCell::new(None) };
        }
        STAGE_SETUP.with(|slot| *slot.borrow_mut() = Some((bot_id.clone(), snap, bridge)));

        #[component]
        fn DirectStageChineseSubmit() -> impl IntoElement {
            let (bot_id, snap, bridge) = STAGE_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("stage setup populated");
            let snapshot = signal(snap);
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(false);
            let runtime_picker = BotRuntimePickerSignals::new();
            let inspector_open = signal(false);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    reply_quote,
                    signal(None),
                    quick_menu_open,
                    runtime_menu_open,
                    signal(false),
                    signal(false),
                    runtime_picker,
                    inspector_open,
                    inspector_tab,
                    avatar_clock,
                ))
        }

        let mut core = Core::new(
            FixedWidthTextEngine,
            Size {
                width: Points(720.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<DirectStageChineseSubmit>(|| ());
        core.mount_root(&root);

        let mut input_id: Option<NodeId> = None;
        for _ in 0..6 {
            let mut events = Vec::new();
            core.take_events(&mut events);
            for ev in events {
                if let JsEvent::LayoutListener {
                    host,
                    id,
                    listener,
                    frame,
                } = ev
                {
                    core.component_layout(host, id, &listener, frame);
                }
            }
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::Create {
                        id,
                        kind: ViewKind::Input,
                        ..
                    } = item
                    {
                        input_id = Some(id);
                    }
                }
            }
        }

        let id = input_id.expect("composer input mounted");
        let chinese_msg = "我给你了 vibex 仓库中心的权限，你可以看下现有的 PR 与 issure 了";
        core.component_event(
            id,
            EventKind::SubmitEditing,
            &EventPayload::Text {
                text: chinese_msg.to_string(),
                count: 1,
            },
        );

        let mut sent_text = None;
        while let Ok(cmd) = rx.try_recv() {
            if let BotSpaceCommand::SendDirectMessage {
                bot_id: cmd_bot_id,
                text,
                ..
            } = cmd
            {
                assert_eq!(cmd_bot_id, bot_id);
                sent_text = Some(text);
            }
        }
        assert_eq!(sent_text.as_deref(), Some(chinese_msg));
    }

    #[test]
    fn direct_chat_topics_dropdown_tracks_left_sidebar_visibility_and_auto_closes() {
        use std::{
            cell::RefCell,
            collections::{HashMap, HashSet},
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
        };

        use nsh_base::button;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, AgentSessionState, BotAutonomyPreset, BotAvatar,
            BotExecutionPolicy, BotExpressionState, BotHomeSessionSummary, BotId,
            BotLookAroundConfig, BotMemoryConfig, BotRecord, BotReplyStyle, BotStatusSnapshot,
            SessionToolSettings, VibexSessionId, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceSnapshot},
            icons,
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        thread_local! {
            static HISTORY_OPEN_FLAG: RefCell<Option<Arc<AtomicBool>>> =
                const { RefCell::new(None) };
        }

        #[component]
        fn DirectTopicsStage() -> impl IntoElement {
            let bot_id = BotId::new();
            let main_sid = VibexSessionId::new();
            let sub_sid = VibexSessionId::new();
            let bot = BotRecord {
                id: bot_id.clone(),
                slug: "bot-topics".into(),
                name: "TopicsBot".into(),
                description: "Helper".into(),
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
                home_session_id: Some(main_sid.clone()),
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            };
            let topics = vec![
                BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: main_sid.clone(),
                    is_home: true,
                    title: "Main".into(),
                    message_count: 2,
                    preview: Some("Hello".into()),
                    created_at_ms: 1_000,
                    updated_at_ms: 2_000,
                    state: AgentSessionState::Idle,
                    unread_count: 0,
                    pending_attention_count: 0,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: None,
                },
                BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: sub_sid,
                    is_home: false,
                    title: "Release checklist".into(),
                    message_count: 1,
                    preview: Some("Verify tests".into()),
                    created_at_ms: 1_500,
                    updated_at_ms: 2_500,
                    state: AgentSessionState::Idle,
                    unread_count: 0,
                    pending_attention_count: 0,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: None,
                },
            ];
            let mut snap = BotSpaceSnapshot {
                left_sidebar_visible: true,
                direct_home_sessions: topics.clone(),
                ..Default::default()
            };
            snap.bot_topics.insert(bot_id.clone(), topics);
            snap.selected_session_by_bot
                .insert(bot_id.clone(), main_sid);
            snap.statuses.push(BotStatusSnapshot {
                bot,
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            });
            snap.direct_timeline.push(make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "hello".into(),
                    ..Default::default()
                }),
            ));

            let snapshot = signal(snap.clone());
            let history_menu_open = signal(false);
            let open_flag = Arc::new(AtomicBool::new(false));
            HISTORY_OPEN_FLAG.with(|cell| {
                *cell.borrow_mut() = Some(open_flag.clone());
            });
            effect(move || {
                open_flag.store(history_menu_open.get(), Ordering::SeqCst);
            });
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(
                    button()
                        .on_press(move || {
                            snapshot.update(|s| {
                                s.left_sidebar_visible = !s.left_sidebar_visible;
                            });
                        })
                        .child(text("__toggle_sidebar__")),
                )
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    signal(String::new()),
                    signal(None),
                    signal(None),
                    signal(false),
                    signal(false),
                    history_menu_open,
                    signal(false),
                    BotRuntimePickerSignals::new(),
                    signal(false),
                    signal(0usize),
                    avatar_clock,
                ))
        }

        #[derive(Default)]
        struct MountedTree {
            root: Option<NodeId>,
            parents: HashMap<NodeId, NodeId>,
            texts: HashMap<NodeId, String>,
            canvases: HashMap<NodeId, Arc<nsh_core::canvas::Drawing>>,
            pressable: HashSet<NodeId>,
        }

        fn geometry_ops(drawing: &nsh_core::canvas::Drawing) -> Vec<nsh_core::canvas::CanvasOp> {
            drawing
                .ops
                .iter()
                .filter(|op| {
                    matches!(
                        op,
                        nsh_core::canvas::CanvasOp::Path(_)
                            | nsh_core::canvas::CanvasOp::Fill(_, _)
                            | nsh_core::canvas::CanvasOp::Stroke(_)
                    )
                })
                .cloned()
                .collect()
        }

        impl MountedTree {
            fn apply(&mut self, core: &mut Core<SimpleTextEngine>) {
                for _ in 0..8 {
                    let Some(batch) = core.commit() else {
                        break;
                    };
                    for item in batch.items {
                        match item {
                            MountItem::Insert { parent, child, .. } => {
                                if self.root.is_none() && !self.parents.contains_key(&parent) {
                                    self.root = Some(parent);
                                }
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } => {
                                self.parents.remove(&id);
                            }
                            MountItem::Delete { id } => {
                                self.parents.remove(&id);
                                self.texts.remove(&id);
                                self.canvases.remove(&id);
                                self.pressable.remove(&id);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.texts.insert(id, text.text.to_string());
                            }
                            MountItem::Canvas { id, drawing } => {
                                self.canvases.insert(id, drawing);
                            }
                            MountItem::Events { id, events } => {
                                if events.contains(EventKind::Press) {
                                    self.pressable.insert(id);
                                } else {
                                    self.pressable.remove(&id);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }

            fn is_mounted(&self, id: NodeId) -> bool {
                let Some(root) = self.root else {
                    return false;
                };
                self.is_descendant_of(id, root)
            }

            fn is_descendant_of(&self, id: NodeId, ancestor: NodeId) -> bool {
                let mut cur = id;
                for _ in 0..128 {
                    if cur == ancestor {
                        return true;
                    }
                    let Some(&parent) = self.parents.get(&cur) else {
                        return false;
                    };
                    cur = parent;
                }
                false
            }

            fn has_text(&self, needle: &str) -> bool {
                self.texts
                    .iter()
                    .any(|(&id, txt)| self.is_mounted(id) && txt == needle)
            }

            fn pressable_ancestor_of_text(&self, needle: &str) -> Option<NodeId> {
                let (&text_id, _) = self
                    .texts
                    .iter()
                    .find(|&(&id, txt)| self.is_mounted(id) && txt == needle)?;
                let mut cur = text_id;
                for _ in 0..32 {
                    if self.pressable.contains(&cur) {
                        return Some(cur);
                    }
                    cur = *self.parents.get(&cur)?;
                }
                None
            }

            fn has_canvas_matching_under(
                &self,
                ancestor: NodeId,
                expected: &[nsh_core::canvas::CanvasOp],
            ) -> bool {
                self.canvases.iter().any(|(&id, drawing)| {
                    self.is_mounted(id)
                        && self.is_descendant_of(id, ancestor)
                        && geometry_ops(drawing) == expected
                })
            }

            fn count_canvases_matching(&self, expected: &[nsh_core::canvas::CanvasOp]) -> usize {
                self.canvases
                    .iter()
                    .filter(|&(&id, drawing)| {
                        self.is_mounted(id) && geometry_ops(drawing) == expected
                    })
                    .count()
            }
        }

        fn icon_geometry(src: nsh_core::element::ImageSrc) -> Vec<nsh_core::canvas::CanvasOp> {
            thread_local! {
                static PROBE_SRC: RefCell<Option<nsh_core::element::ImageSrc>> =
                    const { RefCell::new(None) };
            }

            #[component]
            fn IconProbe() -> impl IntoElement {
                let src = PROBE_SRC.with(|cell| cell.borrow_mut().take().expect("probe icon src"));
                svg(src).w(px(13.0)).h(px(13.0))
            }

            PROBE_SRC.with(|cell| {
                *cell.borrow_mut() = Some(src);
            });
            let mut core = Core::new(
                SimpleTextEngine,
                Size {
                    width: Points(32.0),
                    height: Points(32.0),
                },
            );
            let root = Root::new::<IconProbe>(|| ());
            core.mount_root(&root);
            let mut tree = MountedTree::default();
            tree.apply(&mut core);
            tree.canvases
                .values()
                .next()
                .map(|d| geometry_ops(d))
                .expect("svg icon should mount a canvas drawing")
        }

        let message_circle_ops = icon_geometry(icons::message_circle());
        let clock_ops = icon_geometry(icons::clock());
        assert!(!message_circle_ops.is_empty());
        assert_ne!(message_circle_ops, clock_ops);

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(960.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<DirectTopicsStage>(|| ());
        core.mount_root(&root);
        let mut tree = MountedTree::default();
        tree.apply(&mut core);

        let history_open_flag = HISTORY_OPEN_FLAG.with(|cell| {
            cell.borrow_mut()
                .take()
                .expect("mounted stage exposes history_menu_open flag")
        });
        let toggle_sidebar_btn = tree
            .pressable_ancestor_of_text("__toggle_sidebar__")
            .expect("sidebar toggle test button mounted");

        // 1. Left sidebar expanded/docked: "+ New topic" stays visible,
        //    while the "Topics" dropdown button is hidden.
        assert!(tree.has_text("New topic"));
        assert!(!tree.has_text("Topics"));
        assert!(!tree.has_text("Release checklist"));
        assert!(!history_open_flag.load(Ordering::SeqCst));

        // 2. Collapse left sidebar: "Topics" dropdown appears with the
        //    message-bubble icon (not the legacy clock icon), while "+ New topic" remains.
        core.component_event(toggle_sidebar_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(tree.has_text("New topic"));
        assert!(tree.has_text("Topics"));
        assert!(!tree.has_text("Release checklist"));
        let topics_btn = tree
            .pressable_ancestor_of_text("Topics")
            .expect("Topics button should be pressable when sidebar is collapsed");
        assert!(
            tree.has_canvas_matching_under(topics_btn, &message_circle_ops),
            "Topics button should use message_circle icon"
        );
        assert!(
            !tree.has_canvas_matching_under(topics_btn, &clock_ops),
            "Topics button must not use legacy clock icon"
        );

        // 3. Click the actual "Topics" dropdown button while sidebar is collapsed.
        core.component_event(topics_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(history_open_flag.load(Ordering::SeqCst));
        assert!(tree.has_text("New topic"));
        assert!(tree.has_text("Release checklist"));
        assert!(
            tree.count_canvases_matching(&message_circle_ops) >= 3,
            "Topics button, popover header, and non-current topic row should use message_circle icon"
        );
        assert_eq!(
            tree.count_canvases_matching(&clock_ops),
            0,
            "Topics button and popover must not render legacy clock icon"
        );

        // 4. Expand left sidebar while the popover is open: popover auto-closes,
        //    "Topics" button hides, and "+ New topic" remains visible.
        core.component_event(toggle_sidebar_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(
            !history_open_flag.load(Ordering::SeqCst),
            "expanding the left sidebar must automatically close the Topics popover"
        );
        assert!(tree.has_text("New topic"));
        assert!(!tree.has_text("Topics"));
        assert!(!tree.has_text("Release checklist"));

        // 5. Collapse left sidebar again: "Topics" button reappears in closed state.
        core.component_event(toggle_sidebar_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(tree.has_text("New topic"));
        assert!(tree.has_text("Topics"));
        assert!(!history_open_flag.load(Ordering::SeqCst));
        assert!(!tree.has_text("Release checklist"));
    }

    #[test]
    fn direct_chat_context_reset_slash_pending_undo_static_divider_and_busy_guard() {
        use std::{
            cell::RefCell,
            collections::{HashMap, HashSet},
            sync::Arc,
        };

        use nsh_base::button;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, AgentSessionState, BOT_TIMELINE_EVENT_CORRELATION_PREFIX,
            BotAutonomyPreset, BotAvatar, BotExecutionPolicy, BotExpressionState,
            BotHomeSessionSummary, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, BotTimelineEventKind, BotTimelineEventPayload,
            SessionToolSettings, SystemNoticePayload, TimelineItem, TimelineItemId,
            TimelinePayload, UserMessagePayload, VibexSessionId, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot, BotSpaceViewTarget},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot_id = BotId::parse("bot_reset_ui").unwrap();
        let main_sid = VibexSessionId::parse("session_reset_main").unwrap();

        #[derive(Clone, Copy)]
        enum StageAction {
            ComposerSlash,
            PendingReset,
            SendFailed,
            CommittedReset,
            Running,
            NeedsInput,
        }

        thread_local! {
            static BRIDGE_HOLDER: RefCell<Option<Arc<BotSpaceBridge>>> = const { RefCell::new(None) };
            static BOT_ID_HOLDER: RefCell<Option<BotId>> = const { RefCell::new(None) };
            static MAIN_SID_HOLDER: RefCell<Option<VibexSessionId>> = const { RefCell::new(None) };
            static ACTION_HOLDER: RefCell<Option<StageAction>> = const { RefCell::new(None) };
        }

        let bot = BotRecord {
            id: bot_id.clone(),
            slug: "nova".into(),
            name: "Nova".into(),
            description: String::new(),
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
            home_session_id: Some(main_sid.clone()),
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };
        let topic = BotHomeSessionSummary {
            bot_id: bot_id.clone(),
            session_id: main_sid.clone(),
            is_home: true,
            title: "Main".into(),
            message_count: 1,
            preview: Some("Hello".into()),
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
            state: AgentSessionState::Idle,
            unread_count: 0,
            pending_attention_count: 0,
            archived_at_ms: None,
            pending_context_reset_at_ms: None,
        };
        let mut initial_snap = BotSpaceSnapshot {
            left_sidebar_visible: true,
            target: BotSpaceViewTarget::Bot(bot_id.clone()),
            direct_home_sessions: vec![topic.clone()],
            ..Default::default()
        };
        initial_snap.bot_topics.insert(bot_id.clone(), vec![topic]);
        initial_snap
            .selected_session_by_bot
            .insert(bot_id.clone(), main_sid.clone());
        initial_snap.statuses.push(BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        });
        initial_snap.direct_timeline.push(make_item(
            1,
            1_000,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Hello before reset".into(),
                ..Default::default()
            }),
        ));

        let (bridge, mut rx) = BotSpaceBridge::new(initial_snap);
        BRIDGE_HOLDER.with(|c| *c.borrow_mut() = Some(bridge.clone()));
        BOT_ID_HOLDER.with(|c| *c.borrow_mut() = Some(bot_id.clone()));
        MAIN_SID_HOLDER.with(|c| *c.borrow_mut() = Some(main_sid.clone()));

        #[component]
        fn ResetTestStage() -> impl IntoElement {
            let bridge = BRIDGE_HOLDER.with(|c| c.borrow().clone().unwrap());
            let bot_id = BOT_ID_HOLDER.with(|c| c.borrow().clone().unwrap());
            let main_sid = MAIN_SID_HOLDER.with(|c| c.borrow().clone().unwrap());
            let snapshot = signal(bridge.latest_snapshot());
            let composer_text = signal(String::new());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let avatar_clock = use_avatar_clock();

            let bid_act = bot_id.clone();
            let sid_act = main_sid.clone();
            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(
                    button()
                        .on_press(move || {
                            let Some(act) = ACTION_HOLDER.with(|c| c.borrow_mut().take()) else {
                                return;
                            };
                            match act {
                                StageAction::ComposerSlash => {
                                    composer_text.set("/res".to_string());
                                }
                                StageAction::PendingReset => {
                                    snapshot.update(|s| {
                                        for t in s.direct_home_sessions.iter_mut() {
                                            t.pending_context_reset_at_ms = Some(5_000);
                                        }
                                        if let Some(list) = s.bot_topics.get_mut(&bid_act) {
                                            for t in list.iter_mut() {
                                                t.pending_context_reset_at_ms = Some(5_000);
                                            }
                                        }
                                    });
                                }
                                StageAction::SendFailed => {
                                    snapshot.update(|s| {
                                        s.action_error =
                                            Some("Simulated pre-dispatch failure".into());
                                    });
                                }
                                StageAction::CommittedReset => {
                                    snapshot.update(|s| {
                                        s.action_error = None;
                                        for t in s.direct_home_sessions.iter_mut() {
                                            t.pending_context_reset_at_ms = None;
                                        }
                                        if let Some(list) = s.bot_topics.get_mut(&bid_act) {
                                            for t in list.iter_mut() {
                                                t.pending_context_reset_at_ms = None;
                                            }
                                        }
                                        let payload = BotTimelineEventPayload {
                                            kind: BotTimelineEventKind::ContextReset,
                                            bot_id: Some(bid_act.clone()),
                                            bot_name: Some("Nova".into()),
                                            task_id: None,
                                            title: None,
                                            detail: None,
                                            avatar: None,
                                        };
                                        s.direct_timeline.push(TimelineItem {
                                            id: TimelineItemId::new(),
                                            session_id: sid_act.clone(),
                                            sequence: 2,
                                            timestamp_ms: 6_000,
                                            source: vibex_core::TimelineSource::System,
                                            kind: vibex_core::TimelineItemKind::SystemNotice,
                                            correlation_id: None,
                                            provider_correlation_id: Some(format!(
                                                "{BOT_TIMELINE_EVENT_CORRELATION_PREFIX}context_reset:1"
                                            )),
                                            redaction_state:
                                                vibex_core::TimelineRedactionState::None,
                                            execution_attribution: None,
                                            payload_depth:
                                                vibex_core::TimelinePayloadDepth::Detail,
                                            payload: TimelinePayload::SystemNotice(
                                                SystemNoticePayload {
                                                    level: vibex_core::SystemNoticeLevel::Info,
                                                    message: serde_json::to_string(&payload)
                                                        .expect("encode payload"),
                                                },
                                            ),
                                        });
                                    });
                                }
                                StageAction::Running => {
                                    snapshot.update(|s| {
                                        s.direct_session_running = Some(true);
                                        for t in s.direct_home_sessions.iter_mut() {
                                            t.state = AgentSessionState::Running;
                                        }
                                        if let Some(list) = s.bot_topics.get_mut(&bid_act) {
                                            for t in list.iter_mut() {
                                                t.state = AgentSessionState::Running;
                                            }
                                        }
                                    });
                                    composer_text.set("/".to_string());
                                }
                                StageAction::NeedsInput => {
                                    snapshot.update(|s| {
                                        s.direct_session_running = Some(false);
                                        for t in s.direct_home_sessions.iter_mut() {
                                            t.state = AgentSessionState::NeedsInput;
                                        }
                                        if let Some(list) = s.bot_topics.get_mut(&bid_act) {
                                            for t in list.iter_mut() {
                                                t.state = AgentSessionState::NeedsInput;
                                            }
                                        }
                                    });
                                    composer_text.set("/".to_string());
                                }
                            }
                        })
                        .child(text("__apply_action__")),
                )
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    signal(None),
                    signal(None),
                    signal(false),
                    signal(false),
                    signal(false),
                    signal(false),
                    BotRuntimePickerSignals::new(),
                    signal(false),
                    signal(0usize),
                    avatar_clock,
                ))
        }

        #[derive(Default)]
        struct SimpleTree {
            root: Option<NodeId>,
            parents: HashMap<NodeId, NodeId>,
            texts: HashMap<NodeId, String>,
            pressable: HashSet<NodeId>,
            input_id: Option<NodeId>,
        }

        impl SimpleTree {
            fn apply(&mut self, core: &mut Core<SimpleTextEngine>) {
                for _ in 0..8 {
                    let Some(batch) = core.commit() else {
                        break;
                    };
                    for item in batch.items {
                        match item {
                            MountItem::Insert { parent, child, .. } => {
                                if self.root.is_none() && !self.parents.contains_key(&parent) {
                                    self.root = Some(parent);
                                }
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } => {
                                self.parents.remove(&id);
                            }
                            MountItem::Delete { id } => {
                                self.parents.remove(&id);
                                self.texts.remove(&id);
                                self.pressable.remove(&id);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.texts.insert(id, text.text.to_string());
                            }
                            MountItem::Create {
                                id,
                                kind: nsh_core::ViewKind::Input,
                                ..
                            } => {
                                self.input_id = Some(id);
                            }
                            MountItem::Events { id, events } => {
                                if events.contains(EventKind::Press) {
                                    self.pressable.insert(id);
                                } else {
                                    self.pressable.remove(&id);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }

            fn is_mounted(&self, id: NodeId) -> bool {
                let Some(root) = self.root else {
                    return false;
                };
                let mut cur = id;
                for _ in 0..128 {
                    if cur == root {
                        return true;
                    }
                    let Some(&p) = self.parents.get(&cur) else {
                        return false;
                    };
                    cur = p;
                }
                false
            }

            fn has_text(&self, needle: &str) -> bool {
                self.texts
                    .iter()
                    .any(|(&id, txt)| self.is_mounted(id) && txt == needle)
            }

            fn pressable_ancestor_of_text(&self, needle: &str) -> Option<NodeId> {
                let (&text_id, _) = self
                    .texts
                    .iter()
                    .find(|&(&id, txt)| self.is_mounted(id) && txt == needle)?;
                let mut cur = text_id;
                for _ in 0..32 {
                    if self.pressable.contains(&cur) {
                        return Some(cur);
                    }
                    cur = *self.parents.get(&cur)?;
                }
                None
            }
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(960.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<ResetTestStage>(|| ());
        core.mount_root(&root);
        let mut tree = SimpleTree::default();
        tree.apply(&mut core);

        let action_btn = tree
            .pressable_ancestor_of_text("__apply_action__")
            .expect("action button mounted");
        let input_id = tree.input_id.expect("composer input mounted");

        // 1. Typing "/res" while idle opens slash popover containing "/reset" and clicking it
        //    emits RequestDirectContextReset.
        ACTION_HOLDER.with(|c| *c.borrow_mut() = Some(StageAction::ComposerSlash));
        core.component_event(action_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(tree.has_text("/reset"));
        assert!(tree.has_text("Reset context"));
        let reset_row = tree
            .pressable_ancestor_of_text("/reset")
            .expect("/reset popover row should be pressable");
        core.component_event(reset_row, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        let mut saw_request = false;
        while let Ok(cmd) = rx.try_recv() {
            if let BotSpaceCommand::RequestDirectContextReset {
                bot_id: cmd_bid,
                session_id: cmd_sid,
            } = cmd
            {
                assert_eq!(cmd_bid, bot_id);
                assert_eq!(cmd_sid, main_sid);
                saw_request = true;
            }
        }
        assert!(
            saw_request,
            "clicking /reset in slash popover must emit RequestDirectContextReset"
        );

        // 2. Pending reset renders pending divider with Undo button; clicking Undo emits
        //    CancelDirectContextReset.
        ACTION_HOLDER.with(|c| *c.borrow_mut() = Some(StageAction::PendingReset));
        core.component_event(action_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(tree.has_text("Context will reset on next message"));
        let undo_btn = tree
            .pressable_ancestor_of_text("Undo")
            .expect("pending reset divider must show Undo button");
        core.component_event(undo_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        let mut saw_cancel = false;
        while let Ok(cmd) = rx.try_recv() {
            if let BotSpaceCommand::CancelDirectContextReset {
                bot_id: cmd_bid,
                session_id: cmd_sid,
            } = cmd
            {
                assert_eq!(cmd_bid, bot_id);
                assert_eq!(cmd_sid, main_sid);
                saw_cancel = true;
            }
        }
        assert!(
            saw_cancel,
            "clicking Undo on pending divider must emit CancelDirectContextReset"
        );

        // 2b. While the first post-reset message is optimistically in flight (can_undo == false
        //     -> on_undo == None), the pending divider must keep the pending label instead of
        //     flipping prematurely to "Context reset", and must hide Undo.
        core.component_event(
            input_id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "First message after reset".to_string(),
                count: 1,
            },
        );
        tree.apply(&mut core);
        core.component_event(
            input_id,
            EventKind::SubmitEditing,
            &EventPayload::Text {
                text: "First message after reset".to_string(),
                count: 1,
            },
        );
        tree.apply(&mut core);
        let mut saw_optimistic_send = false;
        while let Ok(cmd) = rx.try_recv() {
            if let BotSpaceCommand::SendDirectMessage { text, .. } = cmd
                && text == "First message after reset"
            {
                saw_optimistic_send = true;
            }
        }
        assert!(
            saw_optimistic_send,
            "submitting first post-reset message must emit SendDirectMessage"
        );
        assert!(
            tree.has_text("Context will reset on next message"),
            "pending divider must keep pending copy while optimistic send is in flight"
        );
        assert!(
            !tree.has_text("Context reset"),
            "pending divider must not flip to static 'Context reset' before dispatch commits"
        );
        assert!(
            !tree.has_text("Undo"),
            "Undo button must be hidden while optimistic send is in flight"
        );

        // 2c. If pre-dispatch fails, optimistic state clears while pending reset remains intact,
        //     keeping the same pending copy and restoring Undo without flashing.
        ACTION_HOLDER.with(|c| *c.borrow_mut() = Some(StageAction::SendFailed));
        core.component_event(action_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(tree.has_text("Context will reset on next message"));
        assert!(!tree.has_text("Context reset"));
        assert!(
            tree.pressable_ancestor_of_text("Undo").is_some(),
            "Undo button must reappear after pre-dispatch failure clears optimistic send"
        );

        // 3. Committed static ContextReset divider renders without Undo button.
        ACTION_HOLDER.with(|c| *c.borrow_mut() = Some(StageAction::CommittedReset));
        core.component_event(action_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(tree.has_text("Context reset"));
        assert!(
            !tree.has_text("Undo"),
            "static committed ContextReset divider must not show Undo button"
        );

        // 4. While Running: slash menu hides /reset and direct typed /reset emits ShowActionError
        //    telling the user to run /stop first.
        ACTION_HOLDER.with(|c| *c.borrow_mut() = Some(StageAction::Running));
        core.component_event(action_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(
            !tree.has_text("/reset"),
            "slash menu must hide /reset while generating"
        );
        assert!(tree.has_text("/stop"));
        core.component_event(
            input_id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "/reset".to_string(),
                count: 1,
            },
        );
        tree.apply(&mut core);
        core.component_event(
            input_id,
            EventKind::SubmitEditing,
            &EventPayload::Text {
                text: "/reset".to_string(),
                count: 1,
            },
        );
        tree.apply(&mut core);
        let mut saw_stop_hint = false;
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                BotSpaceCommand::ShowActionError { message } => {
                    assert!(
                        message.contains("/stop"),
                        "busy reset error must mention /stop, got: {message}"
                    );
                    saw_stop_hint = true;
                }
                BotSpaceCommand::RequestDirectContextReset { .. }
                | BotSpaceCommand::EnqueueComposerMessage { .. }
                | BotSpaceCommand::SendDirectMessage { .. } => {
                    panic!("typing /reset while running must not reset or send/enqueue");
                }
                _ => {}
            }
        }
        assert!(
            saw_stop_hint,
            "typing /reset while running must show /stop hint"
        );

        // 5. While NeedsInput: slash menu hides /reset and typed /reset also shows /stop hint.
        ACTION_HOLDER.with(|c| *c.borrow_mut() = Some(StageAction::NeedsInput));
        core.component_event(action_btn, EventKind::Press, &EventPayload::None);
        tree.apply(&mut core);
        assert!(
            !tree.has_text("/reset"),
            "slash menu must hide /reset during NeedsInput"
        );
        core.component_event(
            input_id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "/reset".to_string(),
                count: 1,
            },
        );
        tree.apply(&mut core);
        core.component_event(
            input_id,
            EventKind::SubmitEditing,
            &EventPayload::Text {
                text: "/reset".to_string(),
                count: 1,
            },
        );
        tree.apply(&mut core);
        let mut saw_needs_input_hint = false;
        while let Ok(cmd) = rx.try_recv() {
            if let BotSpaceCommand::ShowActionError { message } = cmd {
                assert!(message.contains("/stop"));
                saw_needs_input_hint = true;
            }
        }
        assert!(
            saw_needs_input_hint,
            "typing /reset during NeedsInput must show /stop hint"
        );
    }

    #[test]
    fn render_context_reset_divider_pending_without_undo_keeps_pending_label() {
        use std::{collections::HashMap, sync::Arc};

        use nsh_core::{
            AttributedText, Core, MountItem, NodeId, Points, Size, TextEngine, TextLayout,
            element::{IntoElement, Root, component},
        };

        use crate::{
            bridge::{BotSpaceLocale, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 8.0),
                    height: Points(20.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn PendingDividerWithoutUndo() -> impl IntoElement {
            let theme = SpaceTheme::from_snapshot(&BotSpaceSnapshot::default());
            super::render_context_reset_divider(true, None, BotSpaceLocale::En, theme)
        }

        #[component]
        fn CommittedDividerWithoutUndo() -> impl IntoElement {
            let theme = SpaceTheme::from_snapshot(&BotSpaceSnapshot::default());
            super::render_context_reset_divider(false, None, BotSpaceLocale::En, theme)
        }

        let collect_texts = |root: Root| -> Vec<String> {
            let mut core = Core::new(
                SimpleTextEngine,
                Size {
                    width: Points(640.0),
                    height: Points(120.0),
                },
            );
            core.mount_root(&root);
            let mut texts: HashMap<NodeId, String> = HashMap::new();
            for _ in 0..4 {
                let Some(batch) = core.commit() else {
                    break;
                };
                for item in batch.items {
                    match item {
                        MountItem::Text { id, text, .. } => {
                            texts.insert(id, text.text.to_string());
                        }
                        MountItem::Delete { id } => {
                            texts.remove(&id);
                        }
                        _ => {}
                    }
                }
            }
            texts.into_values().collect()
        };

        let pending_texts = collect_texts(Root::new::<PendingDividerWithoutUndo>(|| ()));
        assert!(
            pending_texts
                .iter()
                .any(|t| t == "Context will reset on next message"),
            "is_pending = true with on_undo = None must keep the pending copy, got: {pending_texts:?}"
        );
        assert!(
            !pending_texts.iter().any(|t| t == "Context reset"),
            "is_pending = true with on_undo = None must not render static 'Context reset', got: {pending_texts:?}"
        );
        assert!(
            !pending_texts.iter().any(|t| t == "Undo"),
            "on_undo = None must not render the Undo button, got: {pending_texts:?}"
        );

        let committed_texts = collect_texts(Root::new::<CommittedDividerWithoutUndo>(|| ()));
        assert!(
            committed_texts.iter().any(|t| t == "Context reset"),
            "is_pending = false with on_undo = None must render static 'Context reset', got: {committed_texts:?}"
        );
        assert!(
            !committed_texts
                .iter()
                .any(|t| t == "Context will reset on next message"),
            "is_pending = false must not render pending copy, got: {committed_texts:?}"
        );
        assert!(
            !committed_texts.iter().any(|t| t == "Undo"),
            "committed divider must not render Undo button, got: {committed_texts:?}"
        );
    }

    #[test]
    fn room_chat_hides_and_rejects_reset_slash_command() {
        use std::{cell::RefCell, collections::HashMap, sync::Arc};

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{BotId, BotRoomRecord, BotRoomReplyMode};

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot, BotSpaceViewTarget},
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let room_id = "room_reset_test".to_string();
        let lead_bot = BotId::parse("bot_room_lead").unwrap();
        let mut snap = BotSpaceSnapshot {
            target: BotSpaceViewTarget::Room(room_id.clone()),
            ..Default::default()
        };
        snap.rooms.push(BotRoomRecord {
            id: room_id.clone(),
            group_id: None,
            title: "Design Review".into(),
            lead_bot_id: lead_bot.clone(),
            last_addressed_bot_id: None,
            member_bot_ids: vec![lead_bot],
            member_refs: Vec::new(),
            reply_mode: BotRoomReplyMode::MentionsOnly,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        });

        let (bridge, mut rx) = BotSpaceBridge::new(snap);
        thread_local! {
            static ROOM_BRIDGE: RefCell<Option<Arc<BotSpaceBridge>>> = const { RefCell::new(None) };
        }
        ROOM_BRIDGE.with(|c| *c.borrow_mut() = Some(bridge));

        #[component]
        fn RoomResetTestStage() -> impl IntoElement {
            let bridge = ROOM_BRIDGE.with(|c| c.borrow().clone().unwrap());
            let snapshot = signal(bridge.latest_snapshot());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let avatar_clock = use_avatar_clock();
            super::render_room_chat_stage(
                "room_reset_test".to_string(),
                snapshot,
                theme_memo,
                bridge,
                signal("/res".to_string()),
                signal(None),
                signal(None),
                signal(false),
                signal(0usize),
                avatar_clock,
            )
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(960.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<RoomResetTestStage>(|| ());
        core.mount_root(&root);
        let mut input_id: Option<NodeId> = None;
        let mut texts = HashMap::<NodeId, String>::new();
        for _ in 0..8 {
            let Some(batch) = core.commit() else {
                break;
            };
            for item in batch.items {
                match item {
                    MountItem::Create {
                        id,
                        kind: nsh_core::ViewKind::Input,
                        ..
                    } => input_id = Some(id),
                    MountItem::Text { id, text, .. } => {
                        texts.insert(id, text.text.to_string());
                    }
                    _ => {}
                }
            }
        }
        assert!(
            !texts
                .values()
                .any(|t| t == "/reset" || t == "Reset context"),
            "group room slash popover must never show /reset"
        );

        let id = input_id.expect("room composer input mounted");
        core.component_event(
            id,
            EventKind::SubmitEditing,
            &EventPayload::Text {
                text: "/reset".to_string(),
                count: 1,
            },
        );
        let mut saw_error = false;
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                BotSpaceCommand::ShowActionError { message } => {
                    assert!(message.contains("/reset"));
                    saw_error = true;
                }
                BotSpaceCommand::SendRoomMessage { .. }
                | BotSpaceCommand::EnqueueComposerMessage { .. } => {
                    panic!("typing /reset in a group room must not send or enqueue a room message");
                }
                _ => {}
            }
        }
        assert!(
            saw_error,
            "typing /reset in a group room must emit ShowActionError"
        );
    }

    #[test]
    fn visible_direct_inline_offers_filters_dismissed_other_topic_and_superseded_offers() {
        use super::visible_direct_inline_offers;
        use vibex_core::BotOfferCard;

        let topic_a = VibexSessionId::new();
        let topic_b = VibexSessionId::new();
        let make_offer =
            |id: &str, kind: &str, accepted: bool, dismissed: bool, ts: i64, sid| BotOfferCard {
                offer_id: id.to_string(),
                kind: kind.to_string(),
                title: format!("Offer {id}"),
                description: "desc".to_string(),
                action_label: "Run".to_string(),
                payload: serde_json::json!({}),
                accepted,
                dismissed,
                created_at_ms: ts,
                session_id: sid,
            };

        let offers = vec![
            make_offer(
                "fresh",
                "forge_default_branch_ci_fix",
                false,
                false,
                2_000,
                Some(topic_a.clone()),
            ),
            make_offer(
                "dismissed",
                "forge_default_branch_ci_fix",
                false,
                true,
                2_000,
                Some(topic_a.clone()),
            ),
            make_offer(
                "accepted",
                "forge_default_branch_ci_fix",
                true,
                false,
                2_000,
                Some(topic_a.clone()),
            ),
            make_offer(
                "auth",
                "authorize_project",
                false,
                false,
                2_000,
                Some(topic_a.clone()),
            ),
            make_offer(
                "other_topic",
                "forge_default_branch_ci_fix",
                false,
                false,
                2_000,
                Some(topic_b),
            ),
            make_offer(
                "older_than_user_msg",
                "forge_default_branch_ci_fix",
                false,
                false,
                1_000,
                Some(topic_a.clone()),
            ),
        ];

        // Latest persisted user message is at 1500ms -> only `fresh` (2000ms) remains visible.
        let visible = visible_direct_inline_offers(&offers, Some(&topic_a), 1_500, 0);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].offer_id, "fresh");

        // After the user sends a new message at 2500ms, `fresh` is also retired from the chat tail.
        let after_send = visible_direct_inline_offers(&offers, Some(&topic_a), 1_500, 2_500);
        assert!(after_send.is_empty());
    }

    #[test]
    fn autoscroll_stays_pinned_through_deferred_shrink_clamp_and_regrow_race() {
        use super::{AutoScrollAction, AutoScrollState};

        let mut st = AutoScrollState::new();
        // Initial layout: viewport=500, content=1000 (overflow=500), currently at bottom.
        assert_eq!(
            st.on_geometry_or_scroll(500.0, 500.0, 1000.0),
            AutoScrollAction::None
        );
        assert!(st.pinned_to_bottom);

        // 1. Next-frame deferred clamp after content shrinks (e.g. typing indicator removed
        //    or phase reset): Frame N reports content=920 (overflow=420) while offset is still 500.
        assert_eq!(
            st.on_geometry_or_scroll(500.0, 500.0, 920.0),
            AutoScrollAction::None
        );
        //    Frame N+1: nsh-core clamps offset downward to 420 with unchanged geometry.
        assert_eq!(
            st.on_geometry_or_scroll(420.0, 500.0, 920.0),
            AutoScrollAction::None
        );
        assert!(
            st.pinned_to_bottom,
            "deferred platform clamp on content shrink must NOT unpin"
        );

        // 2. Shrink-then-regrow race during active streaming:
        //    Frame A: content dips to 860 (overflow=360) while offset is 420 -> clamp floor=360.
        assert_eq!(
            st.on_geometry_or_scroll(420.0, 500.0, 860.0),
            AutoScrollAction::None
        );
        //    Frame B: next streaming token arrives before clamp fires, regrowing content to 1080 (overflow=580).
        assert_eq!(
            st.on_geometry_or_scroll(420.0, 500.0, 1080.0),
            AutoScrollAction::ScrollToEnd { animated: false }
        );
        //    Frame C: delayed clamp from Frame A lands at 360 -> must stay pinned AND immediately recover!
        assert_eq!(
            st.on_geometry_or_scroll(360.0, 500.0, 1080.0),
            AutoScrollAction::ScrollToEnd { animated: false }
        );
        assert!(
            st.pinned_to_bottom,
            "delayed clamp after shrink-then-regrow race must recover back to bottom"
        );

        // Scroll settles at bottom 580.
        assert_eq!(
            st.on_geometry_or_scroll(580.0, 500.0, 1080.0),
            AutoScrollAction::None
        );

        // 3. Next-frame deferred clamp after viewport grows (e.g. composer dock shrinks).
        assert_eq!(
            st.on_geometry_or_scroll(580.0, 540.0, 1080.0),
            AutoScrollAction::None
        );
        assert_eq!(
            st.on_geometry_or_scroll(540.0, 540.0, 1080.0),
            AutoScrollAction::None
        );
        assert!(
            st.pinned_to_bottom,
            "deferred platform clamp on viewport growth must NOT unpin"
        );

        // 4. Genuine user upward scroll afterward MUST still unpin immediately.
        assert_eq!(
            st.on_geometry_or_scroll(400.0, 540.0, 1080.0),
            AutoScrollAction::None
        );
        assert!(
            !st.pinned_to_bottom,
            "genuine user upward scroll must immediately unpin"
        );
    }

    #[test]
    fn direct_offer_card_dismiss_button_works_mid_stream_and_retires_after_send() {
        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use std::cell::RefCell;
        use std::sync::Arc;
        use vibex_core::{
            AgentMessageDeltaPayload, AgentMessagePhase, AgentSessionSafety, BotAutonomyPreset,
            BotAvatar, BotExecutionPolicy, BotExpressionState, BotId, BotLookAroundConfig,
            BotMemoryConfig, BotOfferCard, BotRecord, BotReplyStyle, BotStatusSnapshot,
            SessionToolSettings, TimelineItemId, WorkspaceId,
        };

        #[derive(Default)]
        struct FixedWidthTextEngine;
        impl TextEngine for FixedWidthTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _max_width: Option<Points>) -> Size<Points> {
                Size {
                    width: Points((chars as f32) * 8.0),
                    height: Points(18.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot_id = BotId::new();
        let home_sid = VibexSessionId::new();
        let mut snap = BotSpaceSnapshot::default();
        snap.statuses.push(BotStatusSnapshot {
            bot: BotRecord {
                id: bot_id.clone(),
                slug: "steward".into(),
                name: "Steward".into(),
                description: String::new(),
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
                home_session_id: Some(home_sid.clone()),
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                created_at_ms: 100,
                updated_at_ms: 200,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Working,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        });
        let offer_id = "forge_default_branch_ci_fix:org/repo:run:101".to_string();
        snap.direct_offers.push(BotOfferCard {
            offer_id: offer_id.clone(),
            kind: "forge_default_branch_ci_fix".into(),
            title: "Investigate default-branch CI failure".into(),
            description: "Run #101 failed on main".into(),
            action_label: "Investigate & Open Fix PR".into(),
            payload: serde_json::json!({}),
            accepted: false,
            dismissed: false,
            created_at_ms: 2_000,
            session_id: Some(home_sid.clone()),
        });

        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());
        let pending_snap: Arc<std::sync::Mutex<Option<BotSpaceSnapshot>>> =
            Arc::new(std::sync::Mutex::new(None));

        type OfferStageSetup = (
            BotId,
            BotSpaceSnapshot,
            Arc<BotSpaceBridge>,
            Arc<std::sync::Mutex<Option<BotSpaceSnapshot>>>,
        );
        thread_local! {
            static OFFER_STAGE_SETUP: RefCell<Option<OfferStageSetup>> = const { RefCell::new(None) };
        }
        OFFER_STAGE_SETUP.with(|slot| {
            *slot.borrow_mut() = Some((bot_id.clone(), snap.clone(), bridge, pending_snap.clone()));
        });

        #[component]
        fn OfferStageHarness() -> impl IntoElement {
            let (bot_id, initial_snap, bridge, pending_snap) = OFFER_STAGE_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("offer stage setup populated");
            let snapshot = signal(initial_snap);
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(false);
            let runtime_picker = BotRuntimePickerSignals::new();
            let inspector_open = signal(false);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .on_press(move || {
                    if let Some(next) = pending_snap.lock().unwrap().take() {
                        snapshot.set(next);
                    }
                })
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    reply_quote,
                    signal(None),
                    quick_menu_open,
                    runtime_menu_open,
                    signal(false),
                    signal(false),
                    runtime_picker,
                    inspector_open,
                    inspector_tab,
                    avatar_clock,
                ))
        }

        let mut core = Core::new(
            FixedWidthTextEngine,
            Size {
                width: Points(720.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<OfferStageHarness>(|| ());
        core.mount_root(&root);

        let mut mounted_views: Vec<NodeId> = Vec::new();
        for _ in 0..4 {
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    } = item
                    {
                        mounted_views.push(id);
                    }
                }
            }
        }
        let trigger_id = mounted_views[0];

        // Push a streaming delta while the offer card is visible — the offer card's
        // close button must remain mounted (not torn down) and still emit DismissOffer!
        let mut streaming_snap = snap;
        streaming_snap.revision = 5;
        streaming_snap.direct_timeline.push(TimelineItem {
            id: TimelineItemId::new(),
            session_id: home_sid.clone(),
            sequence: 1,
            timestamp_ms: 2_100,
            source: TimelineSource::Agent,
            kind: TimelineItemKind::AgentMessageDelta,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Summary,
            payload: TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "Working on something else...".into(),
                chunk_index: 0,
                phase: Some(AgentMessagePhase::FinalAnswer),
            }),
        });
        *pending_snap.lock().unwrap() = Some(streaming_snap);
        core.component_event(trigger_id, EventKind::Press, &EventPayload::None);
        let _ = core.commit();

        let mut dismissed_cmd = None;
        for id in mounted_views.into_iter().skip(1) {
            core.component_event(id, EventKind::Press, &EventPayload::None);
            while let Ok(cmd) = rx.try_recv() {
                if let BotSpaceCommand::DismissOffer {
                    bot_id: cmd_bot,
                    offer_id: cmd_offer,
                } = cmd
                {
                    dismissed_cmd = Some((cmd_bot, cmd_offer));
                }
            }
            if dismissed_cmd.is_some() {
                break;
            }
        }
        assert_eq!(
            dismissed_cmd,
            Some((bot_id, offer_id)),
            "clicking the offer card close button mid-stream must emit BotSpaceCommand::DismissOffer"
        );
    }

    #[test]
    fn direct_stream_memo_isolates_unrelated_bot_topic_and_tool_activity_updates() {
        use vibex_core::{
            AgentDelegationId, AgentMessagePayload, AgentSessionSafety, AgentSessionState,
            BotAutonomyPreset, BotAvatar, BotExecutionPolicy, BotExpressionState,
            BotHomeSessionSummary, BotId, BotLookAroundConfig, BotMemoryConfig, BotNeedsYouEntry,
            BotRecord, BotReplyStyle, BotStatusSnapshot, BotWorkerSummary, SessionToolSettings,
            TimelinePayload, ToolCallPayload, ToolCallStatus, UserMessagePayload, VibexSessionId,
            WorkspaceId,
        };

        use crate::{
            bridge::{BotComposerQueueItem, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        fn make_bot_record(id: BotId, name: &str, home_sid: VibexSessionId) -> BotRecord {
            BotRecord {
                id,
                slug: name.to_lowercase(),
                name: name.to_string(),
                description: format!("{name} helper"),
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
                home_session_id: Some(home_sid),
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            }
        }

        fn make_status(bot: BotRecord) -> BotStatusSnapshot {
            BotStatusSnapshot {
                bot,
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            }
        }

        let bot_a = BotId::new();
        let bot_b = BotId::new();
        let sid_a_main = VibexSessionId::new();
        let sid_a_side = VibexSessionId::new();
        let sid_b_main = VibexSessionId::new();

        let mut snap = BotSpaceSnapshot::default();
        snap.statuses.push(make_status(make_bot_record(
            bot_a.clone(),
            "Alpha",
            sid_a_main.clone(),
        )));
        snap.statuses.push(make_status(make_bot_record(
            bot_b.clone(),
            "Beta",
            sid_b_main.clone(),
        )));
        snap.selected_session_by_bot
            .insert(bot_a.clone(), sid_a_main.clone());
        snap.bot_topics.insert(
            bot_a.clone(),
            vec![
                BotHomeSessionSummary {
                    bot_id: bot_a.clone(),
                    session_id: sid_a_main.clone(),
                    is_home: true,
                    title: "Main".into(),
                    message_count: 2,
                    preview: Some("Done".into()),
                    created_at_ms: 1_000,
                    updated_at_ms: 2_000,
                    state: AgentSessionState::Idle,
                    unread_count: 0,
                    pending_attention_count: 0,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: None,
                },
                BotHomeSessionSummary {
                    bot_id: bot_a.clone(),
                    session_id: sid_a_side.clone(),
                    is_home: false,
                    title: "Side thread".into(),
                    message_count: 1,
                    preview: Some("WIP".into()),
                    created_at_ms: 1_200,
                    updated_at_ms: 2_100,
                    state: AgentSessionState::Idle,
                    unread_count: 0,
                    pending_attention_count: 0,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: None,
                },
            ],
        );
        snap.direct_timeline.push(make_item(
            1,
            1_000,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Summarize status".into(),
                ..Default::default()
            }),
        ));
        snap.direct_timeline.push(make_item(
            2,
            1_500,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "All checks green.".into(),
                is_final: true,
            }),
        ));

        let pending = super::PendingOutgoingState::default();
        let theme = SpaceTheme::from_snapshot(&snap);
        let baseline =
            super::direct_stream_memo(&snap, &bot_a, &pending, theme).expect("direct stream memo");

        // 1. Unrelated Bot updates (expression, unread, workers, needs_you, description) must
        //    NOT invalidate the active Bot's stream memo.
        snap.revision += 1;
        snap.statuses[1].expression = BotExpressionState::Working;
        snap.statuses[1].unread_count = 7;
        snap.statuses[1].bot.description = "Updated unrelated description".into();
        snap.statuses[1].active_workers.push(BotWorkerSummary {
            delegation_id: AgentDelegationId::new(),
            bot_id: bot_b.clone(),
            parent_session_id: None,
            item_id: None,
            item_number: None,
            child_session_id: Some(VibexSessionId::new()),
            project_id: None,
            workspace_id: None,
            title: "Background job on Beta".into(),
            status: "running".into(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: 2_200,
        });
        snap.statuses[1].needs_you.push(BotNeedsYouEntry {
            id: "ny-beta".into(),
            bot_id: bot_b.clone(),
            bot_name: "Beta".into(),
            item_id: None,
            item_number: None,
            session_id: sid_b_main,
            worker_session_id: None,
            title: "Needs approval on Beta".into(),
            detail: "Unrelated".into(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: None,
            source_instance_id: None,
            source_instance_label: None,
            unread: true,
            created_at_ms: 2_250,
        });

        // 2. Sibling topic metadata updates, active Bot expression changes (when non-empty),
        //    composer queue changes, and filtered-out ToolCall timeline items must NOT invalidate
        //    the stream memo either.
        snap.bot_topics.get_mut(&bot_a).expect("topics")[1].unread_count = 3;
        snap.bot_topics.get_mut(&bot_a).expect("topics")[1].preview =
            Some("New sibling reply".into());
        snap.statuses[0].expression = BotExpressionState::Working;
        snap.composer_queue.insert(
            BotSpaceSnapshot::bot_session_scope_key(&bot_a, &sid_a_main),
            vec![BotComposerQueueItem {
                id: 11,
                text: "Queued follow-up".into(),
                attachments: Vec::new(),
                created_at_ms: 2_300,
            }],
        );
        snap.direct_timeline.push(make_item(
            3,
            2_400,
            TimelinePayload::ToolCall(ToolCallPayload {
                tool_call_id: "tc-hidden-in-stream".into(),
                tool_name: "read_file".into(),
                status: ToolCallStatus::Started,
                summary: "Reading config".into(),
                input_summary: None,
                output_summary: None,
                raw_extension: None,
            }),
        ));

        let after_unrelated = super::direct_stream_memo(&snap, &bot_a, &pending, theme)
            .expect("direct stream memo after unrelated mutations");
        assert!(
            baseline == after_unrelated,
            "unrelated Bot, sibling topic, queue, expression, and tool-call updates must not invalidate DirectStreamMemo"
        );

        // 3. Appending a visible assistant message MUST invalidate the stream memo.
        snap.direct_timeline.push(make_item(
            4,
            2_600,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "Follow-up answer.".into(),
                is_final: true,
            }),
        ));
        let after_reply = super::direct_stream_memo(&snap, &bot_a, &pending, theme)
            .expect("direct stream memo after reply");
        assert!(after_reply != after_unrelated);

        // 4. Adding a needs_you entry on the active Bot updates the isolated
        //    DirectNeedsYouMemo without rebuilding historical messages in DirectStreamMemo.
        let needs_you_before =
            super::direct_needs_you_memo(&snap, &bot_a, theme).expect("needs_you memo before");
        snap.statuses[0].needs_you.push(BotNeedsYouEntry {
            id: "ny-alpha".into(),
            bot_id: bot_a.clone(),
            bot_name: "Alpha".into(),
            item_id: None,
            item_number: None,
            session_id: sid_a_main,
            worker_session_id: None,
            title: "Approve push".into(),
            detail: "Waiting for confirmation".into(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: Some("req-1".into()),
            source_instance_id: None,
            source_instance_label: None,
            unread: true,
            created_at_ms: 2_700,
        });
        let after_needs_you = super::direct_stream_memo(&snap, &bot_a, &pending, theme)
            .expect("direct stream memo after needs_you");
        assert!(
            after_needs_you == after_reply,
            "adding needs_you on idle chat must not rebuild DirectStreamMemo"
        );
        let needs_you_after =
            super::direct_needs_you_memo(&snap, &bot_a, theme).expect("needs_you memo after");
        assert!(needs_you_after != needs_you_before);

        // 5. Switching active topic MUST invalidate the stream memo.
        snap.selected_session_by_bot
            .insert(bot_a.clone(), sid_a_side);
        let after_topic_switch = super::direct_stream_memo(&snap, &bot_a, &pending, theme)
            .expect("direct stream memo after topic switch");
        assert!(after_topic_switch != after_needs_you);
    }

    #[test]
    fn direct_composer_top_and_activity_pill_memos_isolate_and_track_updates() {
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, PlanPayload, PlanStepPayload, PlanStepStatus,
            SessionToolSettings, TimelinePayload, ToolCallPayload, ToolCallStatus,
            UserMessagePayload, VibexSessionId, WorkspaceId,
        };

        use crate::{
            bridge::{BotComposerQueueItem, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        let bot_a = BotId::new();
        let bot_b = BotId::new();
        let sid_a = VibexSessionId::new();
        let sid_b = VibexSessionId::new();
        let scope_a = BotSpaceSnapshot::bot_session_scope_key(&bot_a, &sid_a);

        let make_status = |id: BotId, name: &str, sid: VibexSessionId| BotStatusSnapshot {
            bot: BotRecord {
                id,
                slug: name.to_lowercase(),
                name: name.into(),
                description: String::new(),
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
                home_session_id: Some(sid),
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };

        let mut snap = BotSpaceSnapshot::default();
        snap.statuses
            .push(make_status(bot_a.clone(), "Alpha", sid_a.clone()));
        snap.statuses
            .push(make_status(bot_b.clone(), "Beta", sid_b));
        snap.selected_session_by_bot.insert(bot_a.clone(), sid_a);
        snap.direct_timeline.push(make_item(
            1,
            1_000,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Run build".into(),
                ..Default::default()
            }),
        ));

        let theme = SpaceTheme::from_snapshot(&snap);
        assert!(super::direct_composer_top_memo(&snap, &bot_a, None, theme).is_none());
        assert!(super::direct_activity_pill_memo(&snap, &bot_a, theme).is_none());

        // Starting a tool call updates ONLY the independent activity pill memo,
        // leaving `direct_composer_top_memo` untouched.
        snap.direct_session_running = Some(true);
        snap.direct_timeline.push(make_item(
            2,
            1_200,
            TimelinePayload::ToolCall(ToolCallPayload {
                tool_call_id: "tc-1".into(),
                tool_name: "cargo_test".into(),
                status: ToolCallStatus::Started,
                summary: "Running cargo test".into(),
                input_summary: None,
                output_summary: None,
                raw_extension: None,
            }),
        ));
        assert!(super::direct_composer_top_memo(&snap, &bot_a, None, theme).is_none());
        let pill_running = super::direct_activity_pill_memo(&snap, &bot_a, theme)
            .expect("activity pill should appear while running tool");

        // Unrelated Bot churn and composer queue edits must NOT invalidate the activity pill.
        snap.revision += 1;
        snap.statuses[1].expression = BotExpressionState::Working;
        snap.statuses[1].unread_count = 4;
        snap.composer_queue.insert(
            scope_a,
            vec![BotComposerQueueItem {
                id: 1,
                text: "Queued next".into(),
                attachments: Vec::new(),
                created_at_ms: 1_300,
            }],
        );
        let pill_after_unrelated = super::direct_activity_pill_memo(&snap, &bot_a, theme)
            .expect("activity pill stays equal");
        assert!(pill_running == pill_after_unrelated);

        // Adding a plan updates `direct_composer_top_memo` without touching the activity pill.
        snap.direct_timeline.push(make_item(
            3,
            1_400,
            TimelinePayload::Plan(PlanPayload {
                title: "Verify release".into(),
                steps: vec![PlanStepPayload {
                    title: "Run tests".into(),
                    status: PlanStepStatus::Running,
                }],
            }),
        ));
        let top_with_plan = super::direct_composer_top_memo(&snap, &bot_a, None, theme)
            .expect("plan should appear in composer_top");
        let pill_after_plan = super::direct_activity_pill_memo(&snap, &bot_a, theme)
            .expect("activity pill unaffected by plan");
        assert!(pill_after_unrelated == pill_after_plan);

        // Dismissing the plan clears `direct_composer_top_memo`.
        let plan_key = top_with_plan
            .active_plan
            .as_ref()
            .expect("active plan")
            .plan_key
            .clone();
        assert!(super::direct_composer_top_memo(&snap, &bot_a, Some(&plan_key), theme).is_none());

        // Completing the tool call updates the activity pill memo.
        snap.direct_timeline.push(make_item(
            4,
            1_600,
            TimelinePayload::ToolCall(ToolCallPayload {
                tool_call_id: "tc-1".into(),
                tool_name: "cargo_test".into(),
                status: ToolCallStatus::Completed,
                summary: "Running cargo test".into(),
                input_summary: None,
                output_summary: None,
                raw_extension: None,
            }),
        ));
        snap.direct_session_running = Some(false);
        let pill_completed = super::direct_activity_pill_memo(&snap, &bot_a, theme)
            .expect("completed activity pill");
        assert!(pill_completed != pill_after_plan);
    }

    #[test]
    fn room_stream_and_composer_top_memos_isolate_unrelated_updates() {
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotRoomMessage, BotRoomRecord, BotRoomReplyMode, BotRoomSenderKind,
            BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            bridge::{BotComposerQueueItem, BotRoomStreamingReply, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        let member_bot = BotId::new();
        let member_bot_2 = BotId::new();
        let outsider_bot = BotId::new();
        let room_id = "room-iso-1".to_string();
        let scope_key = BotSpaceSnapshot::room_scope_key(&room_id);

        let make_status = |id: BotId, name: &str| BotStatusSnapshot {
            bot: BotRecord {
                id,
                slug: name.to_lowercase(),
                name: name.into(),
                description: String::new(),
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
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };

        let mut snap = BotSpaceSnapshot::default();
        snap.statuses
            .push(make_status(member_bot.clone(), "LeadBot"));
        snap.statuses
            .push(make_status(member_bot_2.clone(), "ReviewBot"));
        snap.statuses
            .push(make_status(outsider_bot.clone(), "OutsiderBot"));
        snap.rooms.push(BotRoomRecord {
            id: room_id.clone(),
            group_id: None,
            title: "Design Room".into(),
            member_bot_ids: vec![member_bot.clone(), member_bot_2],
            member_refs: Vec::new(),
            lead_bot_id: member_bot.clone(),
            reply_mode: BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        });
        snap.room_messages.push(BotRoomMessage {
            id: "rm-1".into(),
            room_id: room_id.clone(),
            sender_kind: BotRoomSenderKind::User,
            sender_bot_id: None,
            sender_instance_id: None,
            sender_label: "You".into(),
            text: "Hello room".into(),
            routed_bot_ids: vec![member_bot.clone()],
            created_at_ms: 1_100,
        });

        let pending = super::PendingOutgoingState::default();
        let theme = SpaceTheme::from_snapshot(&snap);
        let stream_base =
            super::room_stream_memo(&snap, &room_id, &pending, theme).expect("room stream memo");
        let top_base = super::room_composer_top_memo(&snap, &room_id, "", theme)
            .expect("room composer_top memo");

        // Unrelated outsider Bot updates and composer queue edits must NOT invalidate either memo.
        snap.revision += 1;
        snap.statuses[2].expression = BotExpressionState::Working;
        snap.statuses[2].unread_count = 9;
        snap.composer_queue.insert(
            scope_key,
            vec![BotComposerQueueItem {
                id: 5,
                text: "Queued room message".into(),
                attachments: Vec::new(),
                created_at_ms: 1_200,
            }],
        );
        let stream_after_unrelated = super::room_stream_memo(&snap, &room_id, &pending, theme)
            .expect("room stream memo after unrelated");
        let top_after_unrelated = super::room_composer_top_memo(&snap, &room_id, "", theme)
            .expect("room composer_top memo after unrelated");
        assert!(stream_base == stream_after_unrelated);
        assert!(top_base == top_after_unrelated);

        // Room streaming reply MUST invalidate `room_stream_memo` without touching `room_composer_top_memo`.
        snap.room_streaming_replies.push(BotRoomStreamingReply {
            room_id: room_id.clone(),
            bot_id: member_bot.clone(),
            sender_label: "LeadBot".into(),
            text: "Thinking about it...".into(),
        });
        let stream_after_reply = super::room_stream_memo(&snap, &room_id, &pending, theme)
            .expect("room stream memo after streaming reply");
        assert!(stream_after_reply != stream_after_unrelated);

        // Mentioning a non-default member in draft MUST invalidate `room_composer_top_memo`.
        let top_after_mention =
            super::room_composer_top_memo(&snap, &room_id, "@ReviewBot hi", theme)
                .expect("room composer_top memo after mention");
        assert!(top_after_mention != top_after_unrelated);
    }

    #[test]
    fn direct_chat_unrelated_bot_update_does_not_rebuild_stream_or_queue_tray() {
        use std::{
            collections::{HashMap, HashSet},
            sync::Arc,
        };

        use nsh_base::button;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentMessagePayload, AgentSessionSafety, BotAutonomyPreset, BotAvatar,
            BotExecutionPolicy, BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig,
            BotRecord, BotReplyStyle, BotStatusSnapshot, SessionToolSettings, TimelinePayload,
            ToolCallPayload, ToolCallStatus, UserMessagePayload, VibexSessionId, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotComposerQueueItem, BotSpaceBridge, BotSpaceSnapshot, BotSpaceViewTarget},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn IsolationStage() -> impl IntoElement {
            let bot_a = BotId::new();
            let bot_b = BotId::new();
            let sid_a = VibexSessionId::new();
            let sid_b = VibexSessionId::new();
            let scope_a = BotSpaceSnapshot::bot_session_scope_key(&bot_a, &sid_a);

            let make_status = |id: BotId, name: &str, sid: VibexSessionId| BotStatusSnapshot {
                bot: BotRecord {
                    id,
                    slug: name.to_lowercase(),
                    name: name.into(),
                    description: String::new(),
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
                    home_session_id: Some(sid),
                    accepted_offers: Vec::new(),
                    memory_config: BotMemoryConfig::default(),
                    look_around: BotLookAroundConfig::default(),
                    created_at_ms: 1_000,
                    updated_at_ms: 1_000,
                    archived_at_ms: None,
                },
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            };

            let mut snap = BotSpaceSnapshot {
                target: BotSpaceViewTarget::Bot(bot_a.clone()),
                direct_session_running: Some(true),
                ..Default::default()
            };
            snap.statuses
                .push(make_status(bot_a.clone(), "Alpha", sid_a.clone()));
            snap.statuses
                .push(make_status(bot_b.clone(), "Beta", sid_b));
            snap.selected_session_by_bot.insert(bot_a.clone(), sid_a);
            snap.direct_timeline.push(make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Check status".into(),
                    ..Default::default()
                }),
            ));
            snap.direct_timeline.push(make_item(
                2,
                1_500,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "STABLE_STREAM_REPLY_SENTINEL".into(),
                    is_final: true,
                }),
            ));
            snap.composer_queue.insert(
                scope_a,
                vec![BotComposerQueueItem {
                    id: 77,
                    text: "STABLE_QUEUE_ITEM_SENTINEL".into(),
                    attachments: Vec::new(),
                    created_at_ms: 1_800,
                }],
            );

            let snapshot = signal(snap.clone());
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(
                    button()
                        .on_press(move || {
                            snapshot.update(|s| {
                                s.revision += 1;
                                s.statuses[1].expression = BotExpressionState::Working;
                                s.statuses[1].unread_count += 1;
                                s.statuses[1].bot.description =
                                    format!("Other bot tick {}", s.revision);
                            });
                        })
                        .child(text("__mutate_other_bot__")),
                )
                .child(
                    button()
                        .on_press(move || {
                            snapshot.update(|s| {
                                s.revision += 1;
                                s.direct_session_running = Some(true);
                                s.direct_timeline.push(make_item(
                                    3,
                                    2_000,
                                    TimelinePayload::ToolCall(ToolCallPayload {
                                        tool_call_id: "tc-pill-only".into(),
                                        tool_name: "read_file".into(),
                                        status: ToolCallStatus::Started,
                                        summary: "Inspecting workspace".into(),
                                        input_summary: None,
                                        output_summary: None,
                                        raw_extension: None,
                                    }),
                                ));
                            });
                        })
                        .child(text("__append_tool_activity__")),
                )
                .child(super::render_direct_chat_stage(
                    bot_a,
                    snapshot,
                    theme_memo,
                    bridge,
                    signal(String::new()),
                    signal(None),
                    signal(None),
                    signal(false),
                    signal(false),
                    signal(false),
                    signal(false),
                    BotRuntimePickerSignals::new(),
                    signal(false),
                    signal(0usize),
                    avatar_clock,
                ))
        }

        #[derive(Default)]
        struct NodeTracker {
            root: Option<NodeId>,
            parents: HashMap<NodeId, NodeId>,
            texts: HashMap<NodeId, String>,
            pressable: HashSet<NodeId>,
            deleted_in_last_apply: HashSet<NodeId>,
        }

        impl NodeTracker {
            fn apply(&mut self, core: &mut Core<SimpleTextEngine>) {
                self.deleted_in_last_apply.clear();
                for _ in 0..8 {
                    let Some(batch) = core.commit() else {
                        break;
                    };
                    for item in batch.items {
                        match item {
                            MountItem::Insert { parent, child, .. } => {
                                if self.root.is_none() && !self.parents.contains_key(&parent) {
                                    self.root = Some(parent);
                                }
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } => {
                                self.parents.remove(&id);
                            }
                            MountItem::Delete { id } => {
                                self.deleted_in_last_apply.insert(id);
                                self.parents.remove(&id);
                                self.texts.remove(&id);
                                self.pressable.remove(&id);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.texts.insert(id, text.text.to_string());
                            }
                            MountItem::Events { id, events } => {
                                if events.contains(EventKind::Press) {
                                    self.pressable.insert(id);
                                } else {
                                    self.pressable.remove(&id);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }

            fn is_mounted(&self, id: NodeId) -> bool {
                let Some(root) = self.root else {
                    return false;
                };
                let mut cur = id;
                for _ in 0..128 {
                    if cur == root {
                        return true;
                    }
                    let Some(&parent) = self.parents.get(&cur) else {
                        return false;
                    };
                    cur = parent;
                }
                false
            }

            fn text_node(&self, needle: &str) -> Option<NodeId> {
                self.texts
                    .iter()
                    .find(|&(&id, txt)| self.is_mounted(id) && txt.contains(needle))
                    .map(|(&id, _)| id)
            }

            fn pressable_ancestor_of_text(&self, needle: &str) -> Option<NodeId> {
                let mut cur = self.text_node(needle)?;
                for _ in 0..32 {
                    if self.pressable.contains(&cur) {
                        return Some(cur);
                    }
                    cur = *self.parents.get(&cur)?;
                }
                None
            }
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(960.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<IsolationStage>(|| ());
        core.mount_root(&root);
        let mut tracker = NodeTracker::default();
        tracker.apply(&mut core);

        let stream_node = tracker
            .text_node("STABLE_STREAM_REPLY_SENTINEL")
            .expect("assistant reply text mounted");
        let queue_node = tracker
            .text_node("STABLE_QUEUE_ITEM_SENTINEL")
            .expect("queued message text mounted");
        let mutate_other_btn = tracker
            .pressable_ancestor_of_text("__mutate_other_bot__")
            .expect("other bot button");
        let append_tool_btn = tracker
            .pressable_ancestor_of_text("__append_tool_activity__")
            .expect("tool activity button");

        // 1. Mutating an unrelated Bot must NOT delete or rebuild the active stream or queue tray.
        core.component_event(mutate_other_btn, EventKind::Press, &EventPayload::None);
        tracker.apply(&mut core);
        assert!(
            !tracker.deleted_in_last_apply.contains(&stream_node)
                && tracker.is_mounted(stream_node),
            "unrelated Bot update must not rebuild the active message stream"
        );
        assert!(
            !tracker.deleted_in_last_apply.contains(&queue_node) && tracker.is_mounted(queue_node),
            "unrelated Bot update must not rebuild the queued message tray"
        );
        assert_eq!(
            tracker.text_node("STABLE_STREAM_REPLY_SENTINEL"),
            Some(stream_node)
        );
        assert_eq!(
            tracker.text_node("STABLE_QUEUE_ITEM_SENTINEL"),
            Some(queue_node)
        );

        // 2. Appending a current-turn tool activity mounts the floating activity pill
        //    WITHOUT rebuilding the existing message stream or the queue tray.
        core.component_event(append_tool_btn, EventKind::Press, &EventPayload::None);
        tracker.apply(&mut core);
        assert!(
            tracker.text_node("Reading files…").is_some(),
            "floating activity pill should mount for current-turn tool activity"
        );
        assert!(
            !tracker.deleted_in_last_apply.contains(&stream_node)
                && tracker.is_mounted(stream_node),
            "tool activity pill update must not rebuild the active message stream"
        );
        assert!(
            !tracker.deleted_in_last_apply.contains(&queue_node) && tracker.is_mounted(queue_node),
            "tool activity pill update must not rebuild the queued message tray"
        );
    }

    #[test]
    fn direct_chat_floating_activity_pill_never_shrinks_scroll_viewport() {
        use std::{
            cell::RefCell,
            collections::{HashMap, HashSet},
            sync::Arc,
        };

        use nsh_base::button;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{IntoElement, JsEvent, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentMessagePayload, AgentSessionSafety, BotAutonomyPreset, BotAvatar,
            BotExecutionPolicy, BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig,
            BotRecord, BotReplyStyle, BotStatusSnapshot, SessionToolSettings, TimelinePayload,
            ToolCallPayload, ToolCallStatus, UserMessagePayload, VibexSessionId, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{
                BotComposerQueueItem, BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot,
                BotSpaceViewTarget,
            },
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot_id = BotId::new();
        let sid = VibexSessionId::new();
        let scope_key = BotSpaceSnapshot::bot_session_scope_key(&bot_id, &sid);
        let mut snap = BotSpaceSnapshot {
            target: BotSpaceViewTarget::Bot(bot_id.clone()),
            ..Default::default()
        };
        snap.statuses.push(BotStatusSnapshot {
            bot: BotRecord {
                id: bot_id.clone(),
                slug: "pill-bot".into(),
                name: "PillBot".into(),
                description: String::new(),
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
                home_session_id: Some(sid.clone()),
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        });
        snap.selected_session_by_bot.insert(bot_id.clone(), sid);
        snap.direct_timeline.push(make_item(
            1,
            1_000,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Start task".into(),
                ..Default::default()
            }),
        ));
        snap.direct_timeline.push(make_item(
            2,
            1_200,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "MAIN_STREAM_SENTINEL".into(),
                is_final: true,
            }),
        ));
        snap.composer_queue.insert(
            scope_key.clone(),
            vec![BotComposerQueueItem {
                id: 501,
                text: "QUEUED_STEER_MESSAGE".into(),
                attachments: Vec::new(),
                created_at_ms: 1_300,
            }],
        );
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        type PillStageSetup = (BotId, BotSpaceSnapshot, Arc<BotSpaceBridge>);
        thread_local! {
            static PILL_STAGE_SETUP: RefCell<Option<PillStageSetup>> = const { RefCell::new(None) };
        }
        PILL_STAGE_SETUP.with(|slot| *slot.borrow_mut() = Some((bot_id.clone(), snap, bridge)));

        #[component]
        fn FloatingPillStage() -> impl IntoElement {
            let (bot_id, snap, bridge) = PILL_STAGE_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("pill stage setup");
            let snapshot = signal(snap);
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(
                    button()
                        .on_press(move || {
                            snapshot.update(|s| {
                                s.revision += 1;
                                s.direct_session_running = Some(true);
                                s.statuses[0].expression = BotExpressionState::Working;
                            });
                        })
                        .child(text("__start_thinking__")),
                )
                .child(
                    button()
                        .on_press(move || {
                            snapshot.update(|s| {
                                s.revision += 1;
                                s.direct_timeline.push(make_item(
                                    3,
                                    1_500,
                                    TimelinePayload::ToolCall(ToolCallPayload {
                                        tool_call_id: "tc-float-1".into(),
                                        tool_name: "read_file".into(),
                                        status: ToolCallStatus::Started,
                                        summary: "Reading Cargo.toml".into(),
                                        input_summary: None,
                                        output_summary: None,
                                        raw_extension: None,
                                    }),
                                ));
                            });
                        })
                        .child(text("__add_tool_pill__")),
                )
                .child(
                    button()
                        .on_press(move || {
                            snapshot.update(|s| {
                                s.revision += 1;
                                s.direct_session_running = Some(false);
                                s.statuses[0].expression = BotExpressionState::Idle;
                                s.direct_timeline.push(make_item(
                                    4,
                                    1_800,
                                    TimelinePayload::UserMessage(UserMessagePayload {
                                        text: "Next clean turn".into(),
                                        ..Default::default()
                                    }),
                                ));
                            });
                        })
                        .child(text("__clear_pill__")),
                )
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    signal(String::new()),
                    signal(None),
                    signal(None),
                    signal(false),
                    signal(false),
                    signal(false),
                    signal(false),
                    BotRuntimePickerSignals::new(),
                    signal(false),
                    signal(0usize),
                    avatar_clock,
                ))
        }

        #[derive(Default)]
        struct LayoutTree {
            root: Option<NodeId>,
            parents: HashMap<NodeId, NodeId>,
            children: HashMap<NodeId, Vec<NodeId>>,
            kinds: HashMap<NodeId, ViewKind>,
            frame_heights: HashMap<NodeId, f32>,
            texts: HashMap<NodeId, String>,
            pressable: HashSet<NodeId>,
        }

        impl LayoutTree {
            fn pump(&mut self, core: &mut Core<SimpleTextEngine>) {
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
                            MountItem::Create { id, kind } => {
                                self.kinds.insert(id, kind);
                            }
                            MountItem::Insert { parent, child, .. } => {
                                if self.root.is_none() && !self.parents.contains_key(&parent) {
                                    self.root = Some(parent);
                                }
                                if let Some(prev_parent) = self.parents.insert(child, parent)
                                    && let Some(siblings) = self.children.get_mut(&prev_parent)
                                {
                                    siblings.retain(|&id| id != child);
                                }
                                let siblings = self.children.entry(parent).or_default();
                                if !siblings.contains(&child) {
                                    siblings.push(child);
                                }
                            }
                            MountItem::Remove { id } => {
                                if let Some(parent) = self.parents.remove(&id)
                                    && let Some(siblings) = self.children.get_mut(&parent)
                                {
                                    siblings.retain(|&child| child != id);
                                }
                            }
                            MountItem::Delete { id } => {
                                if let Some(parent) = self.parents.remove(&id)
                                    && let Some(siblings) = self.children.get_mut(&parent)
                                {
                                    siblings.retain(|&child| child != id);
                                }
                                self.children.remove(&id);
                                self.kinds.remove(&id);
                                self.frame_heights.remove(&id);
                                self.texts.remove(&id);
                                self.pressable.remove(&id);
                            }
                            MountItem::Frame { id, frame } => {
                                self.frame_heights.insert(id, frame.size.height.0);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.texts.insert(id, text.text.to_string());
                            }
                            MountItem::Events { id, events } => {
                                if events.contains(EventKind::Press) {
                                    self.pressable.insert(id);
                                } else {
                                    self.pressable.remove(&id);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }

            fn is_mounted(&self, id: NodeId) -> bool {
                let Some(root) = self.root else {
                    return false;
                };
                let mut cur = id;
                for _ in 0..128 {
                    if cur == root {
                        return true;
                    }
                    let Some(&parent) = self.parents.get(&cur) else {
                        return false;
                    };
                    cur = parent;
                }
                false
            }

            fn text_node(&self, needle: &str) -> Option<NodeId> {
                self.texts
                    .iter()
                    .find(|&(&id, txt)| self.is_mounted(id) && txt.contains(needle))
                    .map(|(&id, _)| id)
            }

            fn pressable_ancestor_of_text(&self, needle: &str) -> Option<NodeId> {
                let mut cur = self.text_node(needle)?;
                for _ in 0..32 {
                    if self.pressable.contains(&cur) {
                        return Some(cur);
                    }
                    cur = *self.parents.get(&cur)?;
                }
                None
            }

            fn first_pressable_in_subtree(&self, id: NodeId) -> Option<NodeId> {
                if self.pressable.contains(&id) {
                    return Some(id);
                }
                if let Some(children) = self.children.get(&id) {
                    for &child in children {
                        if let Some(found) = self.first_pressable_in_subtree(child) {
                            return Some(found);
                        }
                    }
                }
                None
            }

            fn scroll_ancestor_of_text(&self, needle: &str) -> Option<NodeId> {
                let mut cur = self.text_node(needle)?;
                for _ in 0..64 {
                    if self.kinds.get(&cur) == Some(&ViewKind::Scroll) {
                        return Some(cur);
                    }
                    cur = *self.parents.get(&cur)?;
                }
                None
            }
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(960.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<FloatingPillStage>(|| ());
        core.mount_root(&root);
        let mut tree = LayoutTree::default();
        tree.pump(&mut core);

        let main_scroll = tree
            .scroll_ancestor_of_text("MAIN_STREAM_SENTINEL")
            .expect("main conversation scroll container");
        let baseline_scroll_h = *tree
            .frame_heights
            .get(&main_scroll)
            .expect("baseline scroll height");
        assert!(baseline_scroll_h > 200.0);

        let queue_item_node = tree
            .text_node("QUEUED_STEER_MESSAGE")
            .expect("queue tray item mounted");
        let start_thinking_btn = tree
            .pressable_ancestor_of_text("__start_thinking__")
            .expect("start thinking button");
        let add_tool_btn = tree
            .pressable_ancestor_of_text("__add_tool_pill__")
            .expect("add tool button");
        let clear_pill_btn = tree
            .pressable_ancestor_of_text("__clear_pill__")
            .expect("clear pill button");

        // 1. Show thinking pill: main scroll viewport height must NOT shrink.
        core.component_event(start_thinking_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(tree.text_node("Thinking").is_some());
        let h_thinking = tree.frame_heights[&main_scroll];
        assert!(
            (h_thinking - baseline_scroll_h).abs() < 0.5,
            "showing thinking pill must not shrink scroll height: baseline={baseline_scroll_h}, thinking={h_thinking}"
        );

        // 2. Show tool activity pill: main scroll viewport height must NOT shrink,
        //    and queue tray item stays mounted undisturbed.
        core.component_event(add_tool_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        let pill_btn = tree
            .pressable_ancestor_of_text("Reading files…")
            .expect("interactive activity pill button mounted");
        let h_tool_pill = tree.frame_heights[&main_scroll];
        assert!(
            (h_tool_pill - baseline_scroll_h).abs() < 0.5,
            "showing tool activity pill must not shrink scroll height: baseline={baseline_scroll_h}, pill={h_tool_pill}"
        );
        assert_eq!(
            tree.text_node("QUEUED_STEER_MESSAGE"),
            Some(queue_item_node)
        );

        // 3. Expand activity drawer by pressing the pill: drawer opens above composer,
        //    and main scroll viewport height MUST remain invariant.
        core.component_event(pill_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(
            tree.text_node("Recent activity").is_some(),
            "pressing activity pill must open Recent activity drawer"
        );
        assert!(
            tree.text_node("Reading Cargo.toml").is_some(),
            "expanded activity drawer must show tool call detail"
        );
        let h_drawer_open = tree.frame_heights[&main_scroll];
        assert!(
            (h_drawer_open - baseline_scroll_h).abs() < 0.5,
            "expanding activity drawer must not shrink scroll height: baseline={baseline_scroll_h}, open={h_drawer_open}"
        );

        // 4. Collapse activity drawer by pressing the pill again: drawer closes cleanly,
        //    and main scroll viewport height MUST remain invariant.
        let pill_btn_after_open = tree
            .pressable_ancestor_of_text("0/1")
            .expect("activity pill still pressable while open");
        core.component_event(pill_btn_after_open, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(
            tree.text_node("Recent activity").is_none(),
            "pressing activity pill again must collapse Recent activity drawer"
        );
        let h_drawer_closed = tree.frame_heights[&main_scroll];
        assert!(
            (h_drawer_closed - baseline_scroll_h).abs() < 0.5,
            "collapsing activity drawer must not alter scroll height: baseline={baseline_scroll_h}, closed={h_drawer_closed}"
        );

        // 5. Queue tray Send now button remains fully interactive alongside the floating pill.
        let queue_row = *tree
            .parents
            .get(&queue_item_node)
            .expect("queue item text should have parent row");
        let send_now_btn = tree
            .first_pressable_in_subtree(queue_row)
            .expect("Send now icon button remains mounted and pressable");
        core.component_event(send_now_btn, EventKind::Press, &EventPayload::None);
        let mut saw_send_now = false;
        while let Ok(cmd) = rx.try_recv() {
            if let BotSpaceCommand::SendQueuedMessageNow {
                scope_key: cmd_scope,
                queue_id,
            } = cmd
                && cmd_scope == scope_key
                && queue_id == 501
            {
                saw_send_now = true;
            }
        }
        assert!(
            saw_send_now,
            "Send now queue action must continue to dispatch cleanly alongside floating activity pill"
        );

        // 6. Hiding the activity pill on the next clean turn keeps scroll height invariant.
        core.component_event(clear_pill_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(tree.text_node("Reading files…").is_none());
        let h_hidden = tree.frame_heights[&main_scroll];
        assert!(
            (h_hidden - baseline_scroll_h).abs() < 0.5,
            "hiding activity pill must not alter scroll height: baseline={baseline_scroll_h}, hidden={h_hidden}"
        );
    }

    #[test]
    fn direct_chat_activity_drawer_closes_on_overlays_and_escape() {
        use std::{
            cell::RefCell,
            collections::{HashMap, HashSet},
            sync::Arc,
        };

        use nsh_base::button;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue, Points,
            Size, TextEngine, TextLayout, ViewKind,
            element::{IntoElement, JsEvent, Root, component},
            keymap::{KeyMatch, Keymap, Keystroke},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, TimelinePayload,
            ToolCallPayload, ToolCallStatus, UserMessagePayload, VibexSessionId, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot, BotSpaceViewTarget},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let make_bot_status =
            |id: BotId, slug: &str, name: &str, home_sid: VibexSessionId| BotStatusSnapshot {
                bot: BotRecord {
                    id,
                    slug: slug.into(),
                    name: name.into(),
                    description: String::new(),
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
                    home_session_id: Some(home_sid),
                    accepted_offers: Vec::new(),
                    memory_config: BotMemoryConfig::default(),
                    look_around: BotLookAroundConfig::default(),
                    created_at_ms: 1_000,
                    updated_at_ms: 1_000,
                    archived_at_ms: None,
                },
                expression: BotExpressionState::Working,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            };

        let bot_a = BotId::new();
        let bot_b = BotId::new();
        let sid_a = VibexSessionId::new();
        let sid_b = VibexSessionId::new();
        let mut snap = BotSpaceSnapshot {
            target: BotSpaceViewTarget::Bot(bot_a.clone()),
            direct_session_running: Some(true),
            ..Default::default()
        };
        snap.statuses.push(make_bot_status(
            bot_a.clone(),
            "drawer-bot",
            "DrawerBot",
            sid_a.clone(),
        ));
        snap.statuses
            .push(make_bot_status(bot_b, "helper-bot", "HelperBot", sid_b));
        snap.selected_session_by_bot.insert(bot_a.clone(), sid_a);
        snap.direct_timeline.push(make_item(
            1,
            1_000,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Check workspace".into(),
                ..Default::default()
            }),
        ));
        snap.direct_timeline.push(make_item(
            2,
            1_200,
            TimelinePayload::ToolCall(ToolCallPayload {
                tool_call_id: "tc-drawer-1".into(),
                tool_name: "read_file".into(),
                status: ToolCallStatus::Started,
                summary: "Reading Cargo.toml".into(),
                input_summary: None,
                output_summary: None,
                raw_extension: None,
            }),
        ));
        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());

        type DrawerOverlaySetup = (BotId, BotSpaceSnapshot, Arc<BotSpaceBridge>);
        thread_local! {
            static DRAWER_OVERLAY_SETUP: RefCell<Option<DrawerOverlaySetup>> =
                const { RefCell::new(None) };
        }
        DRAWER_OVERLAY_SETUP.with(|slot| *slot.borrow_mut() = Some((bot_a.clone(), snap, bridge)));

        #[component]
        fn DrawerOverlayStage() -> impl IntoElement {
            let (bot_id, snap, bridge) = DRAWER_OVERLAY_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("drawer overlay setup");
            let snapshot = signal(snap);
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(false);
            let renaming_topic = signal(false);
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(text(move || {
                    if runtime_menu_open.get() {
                        "__rt_menu_open__"
                    } else {
                        "__rt_menu_closed__"
                    }
                }))
                .child(text(move || {
                    if quick_menu_open.get() {
                        "__quick_menu_open__"
                    } else {
                        "__quick_menu_closed__"
                    }
                }))
                .child(
                    button()
                        .on_press(move || runtime_menu_open.set(true))
                        .child(text("__open_runtime_menu__")),
                )
                .child(
                    button()
                        .on_press(move || runtime_menu_open.set(false))
                        .child(text("__close_runtime_menu__")),
                )
                .child(
                    button()
                        .on_press(move || quick_menu_open.set(true))
                        .child(text("__open_quick_menu__")),
                )
                .child(
                    button()
                        .on_press(move || quick_menu_open.set(false))
                        .child(text("__close_quick_menu__")),
                )
                .child(
                    button()
                        .on_press(move || renaming_topic.set(true))
                        .child(text("__start_rename__")),
                )
                .child(
                    button()
                        .on_press(move || renaming_topic.set(false))
                        .child(text("__end_rename__")),
                )
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    signal(String::new()),
                    signal(None),
                    signal(None),
                    quick_menu_open,
                    runtime_menu_open,
                    signal(false),
                    renaming_topic,
                    BotRuntimePickerSignals::new(),
                    signal(false),
                    signal(0usize),
                    avatar_clock,
                ))
        }

        #[derive(Default)]
        struct OverlayTree {
            root: Option<NodeId>,
            parents: HashMap<NodeId, NodeId>,
            kinds: HashMap<NodeId, ViewKind>,
            texts: HashMap<NodeId, String>,
            pressable: HashSet<NodeId>,
            keymap: Option<Arc<Keymap>>,
        }

        impl OverlayTree {
            fn pump(&mut self, core: &mut Core<SimpleTextEngine>) {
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
                            MountItem::Create { id, kind } => {
                                self.kinds.insert(id, kind);
                            }
                            MountItem::Insert { parent, child, .. } => {
                                if self.root.is_none() && !self.parents.contains_key(&parent) {
                                    self.root = Some(parent);
                                }
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } => {
                                self.parents.remove(&id);
                            }
                            MountItem::Delete { id } => {
                                self.parents.remove(&id);
                                self.kinds.remove(&id);
                                self.texts.remove(&id);
                                self.pressable.remove(&id);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.texts.insert(id, text.text.to_string());
                            }
                            MountItem::Events { id, events } => {
                                if events.contains(EventKind::Press) {
                                    self.pressable.insert(id);
                                } else {
                                    self.pressable.remove(&id);
                                }
                            }
                            MountItem::Keymap(table) => {
                                self.keymap = Some(table);
                            }
                            _ => {}
                        }
                    }
                }
            }

            fn is_mounted(&self, id: NodeId) -> bool {
                let Some(root) = self.root else {
                    return false;
                };
                let mut cur = id;
                for _ in 0..128 {
                    if cur == root {
                        return true;
                    }
                    let Some(&parent) = self.parents.get(&cur) else {
                        return false;
                    };
                    cur = parent;
                }
                false
            }

            fn text_node(&self, needle: &str) -> Option<NodeId> {
                self.texts
                    .iter()
                    .find(|&(&id, txt)| self.is_mounted(id) && txt.contains(needle))
                    .map(|(&id, _)| id)
            }

            fn pressable_ancestor_of_text(&self, needle: &str) -> Option<NodeId> {
                let mut cur = self.text_node(needle)?;
                for _ in 0..32 {
                    if self.pressable.contains(&cur) {
                        return Some(cur);
                    }
                    cur = *self.parents.get(&cur)?;
                }
                None
            }

            fn input_node(&self) -> Option<NodeId> {
                self.kinds
                    .iter()
                    .find(|&(&id, kind)| *kind == ViewKind::Input && self.is_mounted(id))
                    .map(|(&id, _)| id)
            }
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(960.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<DrawerOverlayStage>(|| ());
        core.mount_root(&root);
        let mut tree = OverlayTree::default();
        tree.pump(&mut core);

        let root_id = tree.root.expect("mounted root id");
        let input_id = tree.input_node().expect("composer input mounted");
        let open_rt_btn = tree
            .pressable_ancestor_of_text("__open_runtime_menu__")
            .expect("open runtime menu button");
        let close_rt_btn = tree
            .pressable_ancestor_of_text("__close_runtime_menu__")
            .expect("close runtime menu button");
        let open_quick_btn = tree
            .pressable_ancestor_of_text("__open_quick_menu__")
            .expect("open quick menu button");
        let close_quick_btn = tree
            .pressable_ancestor_of_text("__close_quick_menu__")
            .expect("close quick menu button");
        let start_rename_btn = tree
            .pressable_ancestor_of_text("__start_rename__")
            .expect("start rename button");
        let end_rename_btn = tree
            .pressable_ancestor_of_text("__end_rename__")
            .expect("end rename button");

        let open_activity_drawer = |core: &mut Core<SimpleTextEngine>, tree: &mut OverlayTree| {
            let pill_btn = tree
                .pressable_ancestor_of_text("Reading files…")
                .expect("activity pill button mounted");
            core.component_event(pill_btn, EventKind::Press, &EventPayload::None);
            tree.pump(core);
            assert!(
                tree.text_node("Recent activity").is_some(),
                "pressing activity pill must open Recent activity drawer"
            );
        };

        // 1. Bidirectional exclusion with `runtime_menu_open`.
        open_activity_drawer(&mut core, &mut tree);
        core.component_event(open_rt_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(
            tree.text_node("Recent activity").is_none(),
            "opening runtime menu must close Recent activity drawer"
        );
        assert!(tree.text_node("__rt_menu_open__").is_some());
        open_activity_drawer(&mut core, &mut tree);
        assert!(
            tree.text_node("__rt_menu_closed__").is_some(),
            "opening Recent activity drawer must close runtime menu"
        );
        core.component_event(close_rt_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);

        // 2. Bidirectional exclusion with `quick_menu_open`.
        core.component_event(open_quick_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(
            tree.text_node("Recent activity").is_none(),
            "opening quick menu must close Recent activity drawer"
        );
        assert!(tree.text_node("__quick_menu_open__").is_some());
        open_activity_drawer(&mut core, &mut tree);
        assert!(
            tree.text_node("__quick_menu_closed__").is_some(),
            "opening Recent activity drawer must close quick menu"
        );
        core.component_event(close_quick_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);

        // 3. Bidirectional exclusion with `/` slash and `@` mention composer popovers.
        for (idx, (trigger, popover_marker)) in [("/", "Bot commands"), ("@", "HelperBot")]
            .into_iter()
            .enumerate()
        {
            if tree.text_node("Recent activity").is_none() {
                open_activity_drawer(&mut core, &mut tree);
            }
            core.component_event(
                input_id,
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: trigger.into(),
                    count: (idx as u32) * 2 + 1,
                },
            );
            tree.pump(&mut core);
            assert!(
                tree.text_node(popover_marker).is_some(),
                "`{trigger}` composer popover should mount"
            );
            assert!(
                tree.text_node("Recent activity").is_none(),
                "opening `{trigger}` composer popover must close Recent activity drawer"
            );
            open_activity_drawer(&mut core, &mut tree);
            assert!(
                tree.text_node(popover_marker).is_none(),
                "opening Recent activity drawer must dismiss `{trigger}` composer popover"
            );
            core.component_event(
                input_id,
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: String::new(),
                    count: (idx as u32) * 2 + 2,
                },
            );
            tree.pump(&mut core);
        }

        // 4a. Higher-priority overlay/inline-edit takes precedence over activity drawer Escape.
        let escape_stroke = Keystroke::parse_with("escape", false).expect("escape keystroke");
        if tree.text_node("Recent activity").is_none() {
            open_activity_drawer(&mut core, &mut tree);
        }
        core.component_event(start_rename_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert_eq!(
            tree.keymap
                .as_ref()
                .expect("active keymap")
                .find(escape_stroke, false, false),
            KeyMatch::None,
            "activity drawer must not register Escape binding while higher-priority inline rename is active"
        );
        core.component_event(end_rename_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);

        // 4b. Pressing Escape via the active keymap binding closes the activity drawer
        //     once no higher-priority overlay is open.
        let KeyMatch::Fire(escape_cmd_id) =
            tree.keymap
                .as_ref()
                .expect("active keymap")
                .find(escape_stroke, false, false)
        else {
            panic!("Escape keybinding must be registered while Recent activity drawer is open");
        };
        core.component_event(
            root_id,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(escape_cmd_id as f64)),
        );
        tree.pump(&mut core);
        assert!(
            tree.text_node("Recent activity").is_none(),
            "global Escape binding must close Recent activity drawer"
        );

        // 4c. Pressing Escape while focused in the composer input closes the drawer
        //     without stopping the running bot turn.
        open_activity_drawer(&mut core, &mut tree);
        core.component_event(
            input_id,
            EventKind::KeyPress,
            &EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]),
        );
        tree.pump(&mut core);
        assert!(
            tree.text_node("Recent activity").is_none(),
            "composer Escape key press must close Recent activity drawer"
        );
        while let Ok(cmd) = rx.try_recv() {
            assert!(
                !matches!(cmd, BotSpaceCommand::StopDirectBot { .. }),
                "closing activity drawer via Escape must not stop the active bot turn"
            );
        }
    }

    #[test]
    fn direct_chat_composer_renders_inline_attachment_pill_overlay_without_top_strip() {
        use std::{
            cell::RefCell,
            collections::{HashMap, HashSet},
            sync::Arc,
        };

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{IntoElement, JsEvent, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, MessageAttachment, SessionToolSettings,
            VibexSessionId, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot, BotSpaceViewTarget},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        struct InlineTestTextEngine;
        impl TextEngine for InlineTestTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot_id = BotId::new();
        let home_sid = VibexSessionId::new();
        let mut initial_snap = BotSpaceSnapshot {
            target: BotSpaceViewTarget::Bot(bot_id.clone()),
            ..Default::default()
        };
        initial_snap.statuses.push(BotStatusSnapshot {
            bot: BotRecord {
                id: bot_id.clone(),
                slug: "inline-test".into(),
                name: "Inline Bot".into(),
                description: String::new(),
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
                home_session_id: Some(home_sid.clone()),
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        });
        initial_snap
            .selected_session_by_bot
            .insert(bot_id.clone(), home_sid);

        let scope_key = initial_snap.direct_scope_key_for(&bot_id);
        let img = MessageAttachment {
            label: "粘贴的图片.png".into(),
            uri: Some("file:///tmp/bot-inline-test.png".into()),
            mime_type: Some("image/png".into()),
            inline_text_offset: None,
        };
        initial_snap
            .composer_attachments
            .insert(scope_key.clone(), vec![img]);

        let (bridge, mut rx) = BotSpaceBridge::new(initial_snap.clone());

        type InlineStageSetup = (BotId, BotSpaceSnapshot, Arc<BotSpaceBridge>);
        thread_local! {
            static INLINE_STAGE_SETUP: RefCell<Option<InlineStageSetup>> =
                const { RefCell::new(None) };
        }
        INLINE_STAGE_SETUP
            .with(|slot| *slot.borrow_mut() = Some((bot_id.clone(), initial_snap, bridge)));

        #[component]
        fn StageWithAttachment() -> impl IntoElement {
            let (bot_id, snap, bridge) = INLINE_STAGE_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("inline stage setup");
            let snapshot = signal(snap);
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let avatar_clock = use_avatar_clock();
            let composer_text = signal("这是图片".to_string());
            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    composer_text,
                    signal(None),
                    signal(None),
                    signal(false),
                    signal(false),
                    signal(false),
                    signal(false),
                    BotRuntimePickerSignals::new(),
                    signal(false),
                    signal(0usize),
                    avatar_clock,
                ))
        }

        let mut core = Core::new(
            InlineTestTextEngine,
            Size {
                width: Points(760.0),
                height: Points(640.0),
            },
        );
        let root = Root::new::<StageWithAttachment>(|| ());
        core.mount_root(&root);

        let mut input_id: Option<NodeId> = None;
        let mut input_value = String::new();
        let mut input_frame: Option<Bounds<Points>> = None;
        let mut texts: HashMap<NodeId, String> = HashMap::new();
        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut pressable: HashSet<NodeId> = HashSet::new();

        for _ in 0..8 {
            let mut events = Vec::new();
            core.take_events(&mut events);
            let had_events = !events.is_empty();
            for ev in events {
                match ev {
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        core.component_layout(host, id, &listener, frame);
                    }
                    JsEvent::Event(id, kind, payload) => {
                        core.component_event(id, kind, &payload);
                    }
                    _ => {}
                }
            }
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => {
                            if let Some(existing) = input_id {
                                assert_eq!(
                                    id, existing,
                                    "composer input must remain mounted when staging attachments"
                                );
                            }
                            input_id = Some(id);
                        }
                        MountItem::InputValue { id, text, .. } if Some(id) == input_id => {
                            input_value = text;
                        }
                        MountItem::Frame { id, frame } if Some(id) == input_id => {
                            input_frame = Some(frame);
                        }
                        MountItem::Insert { parent, child, .. } => {
                            parents.insert(child, parent);
                        }
                        MountItem::Delete { id } => {
                            parents.remove(&id);
                            texts.remove(&id);
                            pressable.remove(&id);
                        }
                        MountItem::Text { id, text, .. } => {
                            texts.insert(id, text.text.to_string());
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
            } else if !had_events {
                break;
            }
        }

        let input_frame = input_frame.expect("composer input should lay out");
        assert!(
            input_frame.size.height.0 >= super::BOT_COMPOSER_FULL_INPUT_MIN_HEIGHT - 0.5,
            "staged attachment must switch composer to Full mode, got height {}",
            input_frame.size.height.0
        );
        assert!(
            input_value.contains("vbx_") && input_value.contains("这是图片"),
            "input buffer should hold non-breaking vbx_ marker alongside user text, got `{input_value}`"
        );
        assert!(
            !input_value.contains("[粘贴的图片.png]"),
            "input buffer must not expose raw `[粘贴的图片.png]` text, got `{input_value}`"
        );

        // Exactly ONE clean inline chip label (`粘贴的图片.png`) must be rendered (no duplicate top strip!).
        let label_nodes: Vec<NodeId> = texts
            .iter()
            .filter_map(|(&id, text)| (text == "粘贴的图片.png").then_some(id))
            .collect();
        assert_eq!(
            label_nodes.len(),
            1,
            "expected exactly one inline attachment pill label (no separate top strip), found {label_nodes:?}; input_frame={input_frame:?}; input_value={input_value:?}"
        );

        // Clicking the inline pill button must dispatch `PreviewComposerAttachment`.
        let mut cursor = Some(label_nodes[0]);
        let mut pill_btn = None;
        while let Some(id) = cursor {
            if pressable.contains(&id) {
                pill_btn = Some(id);
                break;
            }
            cursor = parents.get(&id).copied();
        }
        let pill_btn = pill_btn.expect("inline attachment pill must be clickable");
        core.component_event(pill_btn, EventKind::Press, &EventPayload::None);
        let _ = core.commit();

        let mut previewed = false;
        while let Ok(cmd) = rx.try_recv() {
            if matches!(
                cmd,
                BotSpaceCommand::PreviewComposerAttachment {
                    scope_key: ref sk,
                    index: 0,
                } if sk == &scope_key
            ) {
                previewed = true;
            }
        }
        assert!(
            previewed,
            "clicking inline attachment pill must dispatch PreviewComposerAttachment"
        );
    }

    #[test]
    fn direct_chat_predicted_input_dismisses_on_escape_only_not_backspace() {
        use std::{cell::RefCell, sync::Arc};

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue, Points,
            Size, TextEngine, TextLayout, ViewKind,
            element::{IntoElement, JsEvent, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotPredictedInput, BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot = BotRecord {
            id: BotId::new(),
            slug: "bot-predict-dismiss".into(),
            name: "PredictBot".into(),
            description: "Test Bot".into(),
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
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };
        let bot_id = bot.id.clone();
        let mut snap = BotSpaceSnapshot::default();
        snap.statuses.push(BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        });
        snap.direct_predicted_input = Some(BotPredictedInput {
            item_id: "pred-bot-1".into(),
            text: "Run clippy on vibex-bot-ui".into(),
        });

        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());
        type PredictedDismissSetup = (BotId, BotSpaceSnapshot, Arc<BotSpaceBridge>);
        thread_local! {
            static PREDICTED_DISMISS_SETUP: RefCell<Option<PredictedDismissSetup>> =
                const { RefCell::new(None) };
        }
        PREDICTED_DISMISS_SETUP.with(|slot| *slot.borrow_mut() = Some((bot_id, snap, bridge)));

        #[component]
        fn PredictedDismissStage() -> impl IntoElement {
            let (bot_id, snap, bridge) = PREDICTED_DISMISS_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("predicted dismiss setup");
            let snapshot = signal(snap);
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let avatar_clock = use_avatar_clock();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    signal(String::new()),
                    signal(None),
                    signal(None),
                    signal(false),
                    signal(false),
                    signal(false),
                    signal(false),
                    BotRuntimePickerSignals::new(),
                    signal(false),
                    signal(0usize),
                    avatar_clock,
                ))
        }

        let pump = |core: &mut Core<SimpleTextEngine>, input_id: &mut Option<NodeId>| {
            for _ in 0..8 {
                let mut events = Vec::new();
                core.take_events(&mut events);
                let had_events = !events.is_empty();
                for ev in events {
                    match ev {
                        JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } => core.component_layout(host, id, &listener, frame),
                        JsEvent::Event(id, kind, payload) => {
                            core.component_event(id, kind, &payload);
                        }
                        _ => {}
                    }
                }
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        if let MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } = item
                        {
                            *input_id = Some(id);
                        }
                    }
                } else if !had_events {
                    break;
                }
            }
        };

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(720.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<PredictedDismissStage>(|| ());
        core.mount_root(&root);
        let mut input_id = None;
        pump(&mut core, &mut input_id);
        let input_id = input_id.expect("composer input mounted");

        // Drain any initial mount commands unrelated to dismissal.
        while rx.try_recv().is_ok() {}

        // 1. Backspace in an empty composer must not dismiss predicted input.
        core.component_event(
            input_id,
            EventKind::KeyPress,
            &EventPayload::Map(vec![("key", PayloadValue::Str("Backspace".into()))]),
        );
        pump(&mut core, &mut Some(input_id));
        while let Ok(cmd) = rx.try_recv() {
            assert!(
                !matches!(cmd, BotSpaceCommand::DismissPredictedInput(_)),
                "Backspace on empty composer must not dismiss predicted input"
            );
        }

        // 2. Typing a character and deleting it down to empty (where on_change clears text
        //    before on_key_press("Backspace") fires) must not dismiss predicted input.
        core.component_event(
            input_id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "x".into(),
                count: 1,
            },
        );
        pump(&mut core, &mut Some(input_id));
        core.component_event(
            input_id,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: String::new(),
                count: 2,
            },
        );
        core.component_event(
            input_id,
            EventKind::KeyPress,
            &EventPayload::Map(vec![("key", PayloadValue::Str("Backspace".into()))]),
        );
        pump(&mut core, &mut Some(input_id));
        while let Ok(cmd) = rx.try_recv() {
            assert!(
                !matches!(cmd, BotSpaceCommand::DismissPredictedInput(_)),
                "deleting the last character with Backspace must not dismiss predicted input"
            );
        }

        // 3. Escape during active IME composition must not dismiss predicted input.
        core.component_event(
            input_id,
            EventKind::CompositionChange,
            &EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(true)),
                ("text", PayloadValue::Str("ni".into())),
            ]),
        );
        pump(&mut core, &mut Some(input_id));
        core.component_event(
            input_id,
            EventKind::KeyPress,
            &EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]),
        );
        pump(&mut core, &mut Some(input_id));
        while let Ok(cmd) = rx.try_recv() {
            assert!(
                !matches!(cmd, BotSpaceCommand::DismissPredictedInput(_)),
                "Escape while composing must not dismiss predicted input"
            );
        }

        // 4. Ending IME composition and pressing Escape in an empty composer dismisses it.
        core.component_event(
            input_id,
            EventKind::CompositionChange,
            &EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(false)),
                ("text", PayloadValue::Str(String::new())),
            ]),
        );
        pump(&mut core, &mut Some(input_id));
        core.component_event(
            input_id,
            EventKind::KeyPress,
            &EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]),
        );
        pump(&mut core, &mut Some(input_id));
        let mut dismissed_ids = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            if let BotSpaceCommand::DismissPredictedInput(id) = cmd {
                dismissed_ids.push(id);
            }
        }
        assert_eq!(
            dismissed_ids,
            vec!["pred-bot-1".to_string()],
            "Escape in an empty uncomposed composer must dismiss predicted input"
        );
    }

    #[test]
    fn direct_topic_isolates_active_workers_activity_pill_links_and_avatar_state() {
        use vibex_core::{
            AgentDelegationId, AgentSessionSafety, BotAutonomyPreset, BotAvatar,
            BotExecutionPolicy, BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig,
            BotRecord, BotReplyStyle, BotStatusSnapshot, BotWait, BotWaitId, BotWaitKind,
            BotWaitStatus, BotWorkerSummary, SessionToolSettings, VibexSessionId, WorkspaceId,
        };
        use vibex_ui::bot_avatar::AvatarMotionState;

        use crate::{bridge::BotSpaceSnapshot, theme::SpaceTheme};

        let bot_id = BotId::new();
        let home_sid = VibexSessionId::new();
        let topic_a_sid = VibexSessionId::new();
        let topic_b_sid = VibexSessionId::new();
        let worker_a_child_sid = VibexSessionId::new();
        let legacy_worker_child_sid = VibexSessionId::new();

        let bot = BotRecord {
            id: bot_id.clone(),
            slug: "alpha".into(),
            name: "Alpha".into(),
            description: "Helper".into(),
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
            home_session_id: Some(home_sid.clone()),
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };

        let worker_a = BotWorkerSummary {
            delegation_id: AgentDelegationId::new(),
            bot_id: bot_id.clone(),
            parent_session_id: Some(topic_a_sid.clone()),
            item_id: None,
            item_number: None,
            child_session_id: Some(worker_a_child_sid.clone()),
            project_id: None,
            workspace_id: None,
            title: "Topic A Worker".into(),
            status: "running".into(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: 2_000,
        };

        let status = BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Working,
            active_workers: vec![worker_a],
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };

        let mut snap = BotSpaceSnapshot {
            statuses: vec![status],
            direct_session_running: Some(false),
            ..Default::default()
        };
        let theme = SpaceTheme::for_mode(true);

        // 1. In Topic A, Topic A's worker appears in the activity pill, worker links,
        //    and puts the direct avatar into Working state.
        snap.selected_session_by_bot
            .insert(bot_id.clone(), topic_a_sid.clone());
        let pill_a = super::direct_activity_pill_memo(&snap, &bot_id, theme)
            .expect("Topic A should show its active worker pill");
        assert_eq!(pill_a.activity.running_count, 1);
        assert_eq!(pill_a.activity.items.len(), 1);
        let banners_a =
            super::direct_banners_memo(&snap, &bot_id, false, theme).expect("Topic A banners memo");
        assert_eq!(
            banners_a.active_worker_links,
            vec![(worker_a_child_sid.clone(), "Topic A Worker".to_string())]
        );
        let (motion_a, _, _) = super::derive_direct_avatar_behavior_with_session_state(
            &snap.statuses[0],
            &[],
            false,
            false,
            false,
            false,
            false,
            false,
            Some(&topic_a_sid),
            Some(false),
            &[],
        );
        assert_eq!(motion_a, AvatarMotionState::Working);

        // 2. In Main chat and Topic B, Topic A's worker must NOT leak into the activity pill,
        //    worker links, or avatar Working state.
        for other_sid in [&home_sid, &topic_b_sid] {
            snap.selected_session_by_bot
                .insert(bot_id.clone(), other_sid.clone());
            assert!(
                super::direct_activity_pill_memo(&snap, &bot_id, theme).is_none(),
                "worker from Topic A must not appear in other topic activity pill"
            );
            let banners_other = super::direct_banners_memo(&snap, &bot_id, false, theme)
                .expect("other topic banners memo");
            assert!(
                banners_other.active_worker_links.is_empty(),
                "worker from Topic A must not appear in other topic worker links"
            );
            let (motion_other, _, _) = super::derive_direct_avatar_behavior_with_session_state(
                &snap.statuses[0],
                &[],
                false,
                false,
                false,
                false,
                false,
                false,
                Some(other_sid),
                Some(false),
                &[],
            );
            assert_eq!(motion_other, AvatarMotionState::Idle);
        }

        // 3. A legacy worker without `parent_session_id` falls back to visible for compatibility.
        snap.statuses[0].active_workers.push(BotWorkerSummary {
            delegation_id: AgentDelegationId::new(),
            bot_id: bot_id.clone(),
            parent_session_id: None,
            item_id: None,
            item_number: None,
            child_session_id: Some(legacy_worker_child_sid.clone()),
            project_id: None,
            workspace_id: None,
            title: "Legacy Worker".into(),
            status: "running".into(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: 2_500,
        });
        snap.selected_session_by_bot
            .insert(bot_id.clone(), topic_b_sid.clone());
        let pill_b_legacy = super::direct_activity_pill_memo(&snap, &bot_id, theme)
            .expect("legacy worker without parent_session_id should remain visible");
        assert_eq!(pill_b_legacy.activity.running_count, 1);
        let banners_b_legacy =
            super::direct_banners_memo(&snap, &bot_id, false, theme).expect("Topic B banners memo");
        assert_eq!(
            banners_b_legacy.active_worker_links,
            vec![(legacy_worker_child_sid, "Legacy Worker".to_string())]
        );

        // 4. Pending waits on Topic A must not leak Waiting avatar state into Topic B.
        snap.statuses[0].active_workers.clear();
        snap.statuses[0].expression = BotExpressionState::Waiting;
        snap.statuses[0].pending_waits.push(BotWait {
            id: BotWaitId::new(),
            bot_id: bot_id.clone(),
            session_id: topic_a_sid.clone(),
            item_id: None,
            kind: BotWaitKind::CheckBack,
            trigger: serde_json::Value::Null,
            prompt: "Check back on Topic A".into(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms: 5_000,
            status: BotWaitStatus::Pending,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        });
        let (wait_a, _, _) = super::derive_direct_avatar_behavior_with_session_state(
            &snap.statuses[0],
            &[],
            false,
            false,
            false,
            false,
            false,
            false,
            Some(&topic_a_sid),
            Some(false),
            &[],
        );
        assert_eq!(wait_a, AvatarMotionState::Waiting);
        let (wait_b, _, _) = super::derive_direct_avatar_behavior_with_session_state(
            &snap.statuses[0],
            &[],
            false,
            false,
            false,
            false,
            false,
            false,
            Some(&topic_b_sid),
            Some(false),
            &[],
        );
        assert_eq!(wait_b, AvatarMotionState::Idle);
    }

    #[test]
    fn stream_memos_isolate_mentions_workers_and_needs_you_and_track_refs() {
        use vibex_core::{
            AgentDelegationId, AgentId, AgentMessagePayload, AgentSessionSafety, AgentSessionState,
            BotAutonomyPreset, BotAvatar, BotAvatarColor, BotExecutionPolicy, BotExpressionState,
            BotId, BotLookAroundConfig, BotMemoryConfig, BotNeedsYouEntry, BotRecord,
            BotReplyStyle, BotRoomMessage, BotRoomRecord, BotRoomReplyMode, BotRoomSenderKind,
            BotStatusSnapshot, BotWorkerSummary, RuntimeAgentSummary, SessionRuntimeOptionCatalog,
            SessionToolSettings, TimelinePayload, UserMessagePayload, VibexSessionId, WorkspaceId,
        };
        use vibex_ui::inline_token::InlineTokenKind;

        use crate::{
            bridge::{BotMentionSessionChoice, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        fn make_bot_status(
            id: BotId,
            name: &str,
            color: BotAvatarColor,
            home_sid: VibexSessionId,
        ) -> BotStatusSnapshot {
            BotStatusSnapshot {
                bot: BotRecord {
                    id,
                    slug: name.to_lowercase(),
                    name: name.to_string(),
                    description: String::new(),
                    template_id: None,
                    avatar: BotAvatar {
                        tile_color: color,
                        ..Default::default()
                    },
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
                    home_session_id: Some(home_sid),
                    accepted_offers: Vec::new(),
                    memory_config: BotMemoryConfig::default(),
                    look_around: BotLookAroundConfig::default(),
                    created_at_ms: 1_000,
                    updated_at_ms: 1_000,
                    archived_at_ms: None,
                },
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            }
        }

        let bot_main = BotId::parse("bot_main").unwrap();
        let bot_ref = BotId::parse("bot_reviewer").unwrap();
        let bot_other = BotId::parse("bot_other").unwrap();
        let sid_main = VibexSessionId::parse("session_main").unwrap();
        let sid_side = VibexSessionId::parse("session_side").unwrap();
        let sid_ref = VibexSessionId::parse("session_ref_doc").unwrap();
        let sid_worker_1 = VibexSessionId::parse("session_worker_1").unwrap();
        let sid_worker_2 = VibexSessionId::parse("session_worker_2").unwrap();
        let sid_worker_3 = VibexSessionId::parse("session_worker_3").unwrap();
        let sid_ref_bot = VibexSessionId::parse("session_bot_ref").unwrap();
        let sid_other_bot = VibexSessionId::parse("session_bot_other").unwrap();
        let claude_id = AgentId::parse("claude").unwrap();
        let codex_id = AgentId::parse("codex").unwrap();

        let mut snap = BotSpaceSnapshot {
            statuses: vec![
                make_bot_status(
                    bot_main.clone(),
                    "Alpha",
                    BotAvatarColor::Sky,
                    sid_main.clone(),
                ),
                make_bot_status(
                    bot_ref.clone(),
                    "Reviewer",
                    BotAvatarColor::Emerald,
                    sid_ref_bot,
                ),
                make_bot_status(
                    bot_other.clone(),
                    "UnrelatedBot",
                    BotAvatarColor::Coral,
                    sid_other_bot,
                ),
            ],
            ..Default::default()
        };
        snap.selected_session_by_bot
            .insert(bot_main.clone(), sid_main.clone());
        snap.direct_session_running = Some(true);
        snap.mention_sessions = vec![
            BotMentionSessionChoice {
                id: sid_worker_1.clone(),
                title: "Worker One".into(),
                project_name: "vibex".into(),
                state: AgentSessionState::Running,
                updated_at_ms: 5_000,
            },
            BotMentionSessionChoice {
                id: sid_ref.clone(),
                title: "Release Checklist".into(),
                project_name: "vibex".into(),
                state: AgentSessionState::Idle,
                updated_at_ms: 4_000,
            },
            BotMentionSessionChoice {
                id: sid_worker_2.clone(),
                title: "Worker Two".into(),
                project_name: "vibex".into(),
                state: AgentSessionState::Running,
                updated_at_ms: 3_000,
            },
        ];
        snap.runtime_catalog = Some(SessionRuntimeOptionCatalog {
            revision: 1,
            agents: vec![
                RuntimeAgentSummary {
                    agent_id: claude_id.clone(),
                    label: "Claude Code".into(),
                },
                RuntimeAgentSummary {
                    agent_id: codex_id.clone(),
                    label: "Codex".into(),
                },
            ],
            auth_sources: Vec::new(),
            options: Vec::new(),
        });

        let msg_with_tokens = "Check vibex://session/session_ref_doc with @Reviewer and @Codex";
        snap.direct_timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: msg_with_tokens.into(),
                    ..Default::default()
                }),
            ),
            make_item(
                2,
                1_500,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "Working on it.".into(),
                    is_final: true,
                }),
            ),
        ];

        snap.rooms.push(BotRoomRecord {
            id: "room_1".into(),
            group_id: None,
            title: "Eng Room".into(),
            member_bot_ids: vec![bot_main.clone(), bot_ref.clone()],
            member_refs: Vec::new(),
            lead_bot_id: bot_main.clone(),
            reply_mode: BotRoomReplyMode::default(),
            last_addressed_bot_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        });
        snap.room_messages.push(BotRoomMessage {
            id: "rm_1".into(),
            room_id: "room_1".into(),
            sender_kind: BotRoomSenderKind::User,
            sender_bot_id: None,
            sender_instance_id: None,
            sender_label: "You".into(),
            text: msg_with_tokens.into(),
            routed_bot_ids: vec![bot_main.clone()],
            created_at_ms: 1_200,
        });

        let pending = super::PendingOutgoingState::default();
        let theme = SpaceTheme::from_snapshot(&snap);
        let direct_base =
            super::direct_stream_memo(&snap, &bot_main, &pending, theme).expect("direct memo");
        let banners_base =
            super::direct_banners_memo(&snap, &bot_main, false, theme).expect("banners memo");
        let needs_you_base =
            super::direct_needs_you_memo(&snap, &bot_main, theme).expect("needs_you memo");
        let room_base =
            super::room_stream_memo(&snap, "room_1", &pending, theme).expect("room memo");

        // Verify referenced tokens were captured accurately.
        assert!(direct_base.known_entities.iter().any(|e| {
            e.kind == InlineTokenKind::Session
                && e.target == "vibex://session/session_ref_doc"
                && e.name == "Release Checklist"
        }));
        assert!(
            direct_base
                .known_entities
                .iter()
                .any(|e| e.kind == InlineTokenKind::Bot && e.target == "vibex://bot/bot_reviewer")
        );
        assert!(
            direct_base
                .known_entities
                .iter()
                .any(|e| e.kind == InlineTokenKind::Agent && e.target == "vibex://agent/codex")
        );
        assert_eq!(direct_base.known_entities, room_base.known_entities);
        assert_eq!(direct_base.bot_visuals, room_base.bot_visuals);

        // 1. Reordering, adding, removing, and renaming unreferenced mention_sessions,
        //    plus editing unreferenced Bot & Agent metadata must NOT invalidate either stream memo.
        snap.mention_sessions.swap(0, 2);
        snap.mention_sessions[0].title = "Worker Two Updated".into();
        snap.mention_sessions[0].updated_at_ms = 6_000;
        snap.mention_sessions.remove(2); // remove unreferenced worker_1
        snap.mention_sessions.push(BotMentionSessionChoice {
            id: sid_worker_3,
            title: "Working on it.".into(), // matches message prose, not referenced by vibex:// URI
            project_name: "vibex".into(),
            state: AgentSessionState::Running,
            updated_at_ms: 7_000,
        });
        snap.statuses[2].bot.name = "UnrelatedBotRenamed".into();
        snap.statuses[2].bot.avatar.tile_color = BotAvatarColor::Amber;
        snap.runtime_catalog.as_mut().unwrap().agents[0].label = "Claude Code v2".into();

        let direct_after_mentions =
            super::direct_stream_memo(&snap, &bot_main, &pending, theme).expect("direct memo");
        let room_after_mentions =
            super::room_stream_memo(&snap, "room_1", &pending, theme).expect("room memo");
        assert!(
            direct_after_mentions == direct_base,
            "unreferenced mention_sessions churn must not invalidate DirectStreamMemo"
        );
        assert!(
            room_after_mentions == room_base,
            "unreferenced mention_sessions churn must not invalidate RoomStreamMemo"
        );

        // 2. Starting, renaming, and finishing active_workers updates DirectBannersMemo
        //    without invalidating DirectStreamMemo.
        let worker_deleg_1 = AgentDelegationId::new();
        snap.statuses[0].active_workers.push(BotWorkerSummary {
            delegation_id: worker_deleg_1,
            bot_id: bot_main.clone(),
            parent_session_id: None,
            item_id: None,
            item_number: None,
            child_session_id: Some(sid_worker_1.clone()),
            project_id: None,
            workspace_id: None,
            title: "Build crate".into(),
            status: "running".into(),
            needs_attention: false,
            human_controlled: false,
            updated_at_ms: 8_000,
        });
        let direct_after_worker_start =
            super::direct_stream_memo(&snap, &bot_main, &pending, theme).expect("direct memo");
        let banners_after_worker_start =
            super::direct_banners_memo(&snap, &bot_main, false, theme).expect("banners memo");
        assert!(direct_after_worker_start == direct_base);
        assert!(banners_after_worker_start != banners_base);

        snap.statuses[0].active_workers[0].title = "Build & test crate".into();
        let direct_after_worker_rename =
            super::direct_stream_memo(&snap, &bot_main, &pending, theme).expect("direct memo");
        let banners_after_worker_rename =
            super::direct_banners_memo(&snap, &bot_main, false, theme).expect("banners memo");
        assert!(direct_after_worker_rename == direct_base);
        assert!(banners_after_worker_rename != banners_after_worker_start);

        snap.statuses[0].active_workers.clear();
        let direct_after_worker_finish =
            super::direct_stream_memo(&snap, &bot_main, &pending, theme).expect("direct memo");
        let banners_after_worker_finish =
            super::direct_banners_memo(&snap, &bot_main, false, theme).expect("banners memo");
        assert!(direct_after_worker_finish == direct_base);
        assert!(banners_after_worker_finish == banners_base);

        // 3. Cross-topic and worker-scoped needs_you updates (even while direct session
        //    is running!) update DirectNeedsYouMemo without invalidating DirectStreamMemo.
        snap.statuses[0].needs_you.push(BotNeedsYouEntry {
            id: "ny-worker".into(),
            bot_id: bot_main.clone(),
            bot_name: "Alpha".into(),
            item_id: None,
            item_number: None,
            session_id: sid_main.clone(),
            worker_session_id: Some(sid_worker_1),
            title: "Worker wants shell access".into(),
            detail: "cargo test".into(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: Some("req-worker-1".into()),
            source_instance_id: None,
            source_instance_label: None,
            unread: true,
            created_at_ms: 8_500,
        });
        snap.statuses[0].needs_you.push(BotNeedsYouEntry {
            id: "ny-other-topic".into(),
            bot_id: bot_main.clone(),
            bot_name: "Alpha".into(),
            item_id: None,
            item_number: None,
            session_id: sid_side,
            worker_session_id: None,
            title: "Side topic check".into(),
            detail: "Please review".into(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: Some("req-side-1".into()),
            source_instance_id: None,
            source_instance_label: None,
            unread: true,
            created_at_ms: 8_600,
        });
        let direct_after_needs_you =
            super::direct_stream_memo(&snap, &bot_main, &pending, theme).expect("direct memo");
        let needs_you_after =
            super::direct_needs_you_memo(&snap, &bot_main, theme).expect("needs_you memo");
        assert!(
            direct_after_needs_you == direct_base,
            "worker and cross-topic needs_you updates must not invalidate DirectStreamMemo"
        );
        assert!(needs_you_after != needs_you_base);
        assert_eq!(needs_you_after.needs_you.len(), 2);

        // 4. Updating a referenced session title, referenced Bot, or referenced Agent
        //    MUST invalidate and refresh both DirectStreamMemo and RoomStreamMemo.
        snap.mention_sessions
            .iter_mut()
            .find(|s| s.id == sid_ref)
            .unwrap()
            .title = "Release Checklist v2".into();
        let direct_after_ref_rename =
            super::direct_stream_memo(&snap, &bot_main, &pending, theme).expect("direct memo");
        let room_after_ref_rename =
            super::room_stream_memo(&snap, "room_1", &pending, theme).expect("room memo");
        assert!(direct_after_ref_rename != direct_base);
        assert!(room_after_ref_rename != room_base);
        assert!(direct_after_ref_rename.known_entities.iter().any(|e| {
            e.kind == InlineTokenKind::Session
                && e.target == "vibex://session/session_ref_doc"
                && e.name == "Release Checklist v2"
        }));

        snap.statuses[1].bot.avatar.tile_color = BotAvatarColor::Rose;
        let direct_after_bot_edit =
            super::direct_stream_memo(&snap, &bot_main, &pending, theme).expect("direct memo");
        let room_after_bot_edit =
            super::room_stream_memo(&snap, "room_1", &pending, theme).expect("room memo");
        assert!(direct_after_bot_edit != direct_after_ref_rename);
        assert!(room_after_bot_edit != room_after_ref_rename);
    }

    #[test]
    fn autoscroll_stays_stable_when_top_banner_or_needs_you_changes_height() {
        use super::{AutoScrollAction, AutoScrollState};

        let mut st = AutoScrollState::new();
        // Mount at bottom: viewport=500, content=1200 (overflow=700).
        assert_eq!(
            st.on_geometry_or_scroll(700.0, 500.0, 1200.0),
            AutoScrollAction::None
        );
        assert!(st.pinned_to_bottom);

        // 1. Pinned user: top worker banner appears (+40px) -> smoothly tracks bottom.
        assert_eq!(
            st.on_geometry_or_scroll(700.0, 500.0, 1240.0),
            AutoScrollAction::ScrollToEnd { animated: false }
        );
        assert_eq!(
            st.on_geometry_or_scroll(740.0, 500.0, 1240.0),
            AutoScrollAction::None
        );
        assert!(st.pinned_to_bottom);

        // 2. Pinned user: top worker banner disappears (-40px) with deferred clamp -> stays pinned.
        assert_eq!(
            st.on_geometry_or_scroll(740.0, 500.0, 1200.0),
            AutoScrollAction::None
        );
        assert_eq!(
            st.on_geometry_or_scroll(700.0, 500.0, 1200.0),
            AutoScrollAction::None
        );
        assert!(st.pinned_to_bottom);

        // 3. Unpinned user reading slightly above bottom (offset=660, overflow=700):
        //    must stay unpinned when a banner/needs_you card shrinks content and clamps offset,
        //    even if a stationary scroll event arrives afterwards near the new bottom.
        assert_eq!(
            st.on_geometry_or_scroll(660.0, 500.0, 1200.0),
            AutoScrollAction::None
        );
        assert!(!st.pinned_to_bottom);

        // Banner/card shrinks by 50px -> overflow drops to 650, platform clamps offset 660 -> 650.
        assert_eq!(
            st.on_geometry_or_scroll(660.0, 500.0, 1150.0),
            AutoScrollAction::None
        );
        assert_eq!(
            st.on_geometry_or_scroll(650.0, 500.0, 1150.0),
            AutoScrollAction::None
        );
        assert!(!st.pinned_to_bottom);

        // Stationary follow-up event at offset=650 must NOT spuriously re-pin.
        assert_eq!(
            st.on_geometry_or_scroll(650.0, 500.0, 1150.0),
            AutoScrollAction::None
        );
        assert!(
            !st.pinned_to_bottom,
            "stationary scroll event after banner/card shrink must not re-pin an unpinned user"
        );

        // Next banner growth (+40px) while unpinned must NOT snap user to bottom.
        assert_eq!(
            st.on_geometry_or_scroll(650.0, 500.0, 1190.0),
            AutoScrollAction::None
        );
        assert!(!st.pinned_to_bottom);
    }

    #[test]
    fn direct_chat_preserves_bubble_node_ids_across_worker_and_mention_session_churn() {
        use std::{
            cell::RefCell,
            collections::{HashMap, HashSet},
            sync::Arc,
        };

        use nsh_base::button;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{IntoElement, JsEvent, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentDelegationId, AgentMessagePayload, AgentSessionSafety, AgentSessionState,
            BotAutonomyPreset, BotAvatar, BotExecutionPolicy, BotExpressionState, BotId,
            BotLookAroundConfig, BotMemoryConfig, BotNeedsYouEntry, BotRecord, BotReplyStyle,
            BotStatusSnapshot, BotWorkerSummary, SessionToolSettings, TimelinePayload,
            UserMessagePayload, VibexSessionId, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{
                BotMentionSessionChoice, BotSpaceBridge, BotSpaceSnapshot, BotSpaceViewTarget,
            },
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot_id = BotId::parse("bot_stable").unwrap();
        let sid_main = VibexSessionId::parse("session_stable_main").unwrap();
        let sid_side = VibexSessionId::parse("session_stable_side").unwrap();
        let sid_ref = VibexSessionId::parse("session_stable_ref").unwrap();
        let sid_w1 = VibexSessionId::parse("session_worker_alpha").unwrap();
        let sid_w2 = VibexSessionId::parse("session_worker_beta").unwrap();
        let sid_w3 = VibexSessionId::parse("session_worker_gamma").unwrap();

        let mut snap = BotSpaceSnapshot {
            target: BotSpaceViewTarget::Bot(bot_id.clone()),
            ..Default::default()
        };
        snap.statuses.push(BotStatusSnapshot {
            bot: BotRecord {
                id: bot_id.clone(),
                slug: "stable-bot".into(),
                name: "StableBot".into(),
                description: String::new(),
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
                home_session_id: Some(sid_main.clone()),
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        });
        snap.selected_session_by_bot
            .insert(bot_id.clone(), sid_main.clone());
        snap.mention_sessions = vec![
            BotMentionSessionChoice {
                id: sid_w1.clone(),
                title: "Worker Alpha".into(),
                project_name: "vibex".into(),
                state: AgentSessionState::Running,
                updated_at_ms: 5_000,
            },
            BotMentionSessionChoice {
                id: sid_ref.clone(),
                title: "RefSessionV1".into(),
                project_name: "vibex".into(),
                state: AgentSessionState::Idle,
                updated_at_ms: 4_000,
            },
            BotMentionSessionChoice {
                id: sid_w2.clone(),
                title: "Worker Beta".into(),
                project_name: "vibex".into(),
                state: AgentSessionState::Running,
                updated_at_ms: 3_000,
            },
        ];
        snap.direct_timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "USER_HISTORY_SENTINEL inspect vibex://session/session_stable_ref".into(),
                    ..Default::default()
                }),
            ),
            make_item(
                2,
                1_200,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "BOT_HISTORY_SENTINEL all set".into(),
                    is_final: true,
                }),
            ),
        ];

        let (bridge, _rx) = BotSpaceBridge::new(snap.clone());

        type StabilitySetup = (
            BotId,
            VibexSessionId,
            VibexSessionId,
            VibexSessionId,
            VibexSessionId,
            VibexSessionId,
            VibexSessionId,
            BotSpaceSnapshot,
            Arc<BotSpaceBridge>,
        );
        thread_local! {
            static STABILITY_SETUP: RefCell<Option<StabilitySetup>> = const { RefCell::new(None) };
        }
        STABILITY_SETUP.with(|slot| {
            *slot.borrow_mut() = Some((
                bot_id.clone(),
                sid_main,
                sid_side,
                sid_ref,
                sid_w1,
                sid_w2,
                sid_w3,
                snap,
                bridge,
            ));
        });

        #[component]
        fn StreamStabilityStage() -> impl IntoElement {
            let (bot_id, sid_main, sid_side, sid_ref, sid_w1, sid_w2, sid_w3, snap, bridge) =
                STABILITY_SETUP
                    .with(|slot| slot.borrow_mut().take())
                    .expect("stability setup");
            let snapshot = signal(snap);
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let avatar_clock = use_avatar_clock();

            let sid_w3_btn = sid_w3.clone();
            let bot_id_w = bot_id.clone();
            let sid_w1_w = sid_w1.clone();
            let sid_w2_w = sid_w2.clone();
            let bot_id_ny = bot_id.clone();
            let sid_main_ny = sid_main.clone();
            let sid_side_ny = sid_side.clone();
            let sid_w1_ny = sid_w1.clone();
            let sid_ref_rename = sid_ref.clone();

            view()
                .size_full()
                .flex_row()
                .overflow_hidden()
                .child(
                    view()
                        .w(px(120.0))
                        .flex_shrink_0()
                        .child(
                            button()
                                .on_press(move || {
                                    snapshot.update(|s| {
                                        s.revision += 1;
                                        s.mention_sessions.swap(0, 2);
                                        s.mention_sessions[0].title = "Worker Beta Ticked".into();
                                        s.mention_sessions[0].updated_at_ms += 100;
                                        s.mention_sessions.push(BotMentionSessionChoice {
                                            id: sid_w3_btn.clone(),
                                            title: "Worker Gamma".into(),
                                            project_name: "vibex".into(),
                                            state: AgentSessionState::Running,
                                            updated_at_ms: 9_000,
                                        });
                                    });
                                })
                                .child(text("__churn_mentions__")),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    snapshot.update(|s| {
                                        s.revision += 1;
                                        s.statuses[0].active_workers = vec![
                                            BotWorkerSummary {
                                                delegation_id: AgentDelegationId::new(),
                                                bot_id: bot_id_w.clone(),
                                                parent_session_id: None,
                                                item_id: None,
                                                item_number: None,
                                                child_session_id: Some(sid_w1_w.clone()),
                                                project_id: None,
                                                workspace_id: None,
                                                title: "WORKER_PILL_V1".into(),
                                                status: "running".into(),
                                                needs_attention: false,
                                                human_controlled: false,
                                                updated_at_ms: 6_000,
                                            },
                                            BotWorkerSummary {
                                                delegation_id: AgentDelegationId::new(),
                                                bot_id: bot_id_w.clone(),
                                                parent_session_id: None,
                                                item_id: None,
                                                item_number: None,
                                                child_session_id: Some(sid_w2_w.clone()),
                                                project_id: None,
                                                workspace_id: None,
                                                title: "WORKER_PILL_TWO".into(),
                                                status: "running".into(),
                                                needs_attention: false,
                                                human_controlled: false,
                                                updated_at_ms: 6_100,
                                            },
                                        ];
                                    });
                                })
                                .child(text("__start_workers__")),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    snapshot.update(|s| {
                                        s.revision += 1;
                                        if let Some(first) =
                                            s.statuses[0].active_workers.first_mut()
                                        {
                                            first.title = "WORKER_PILL_V2".into();
                                        }
                                    });
                                })
                                .child(text("__rename_worker__")),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    snapshot.update(|s| {
                                        s.revision += 1;
                                        s.statuses[0].active_workers.clear();
                                    });
                                })
                                .child(text("__finish_workers__")),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    snapshot.update(|s| {
                                        s.revision += 1;
                                        s.statuses[0].needs_you = vec![
                                            BotNeedsYouEntry {
                                                id: "ny-worker-mounted".into(),
                                                bot_id: bot_id_ny.clone(),
                                                bot_name: "StableBot".into(),
                                                item_id: None,
                                                item_number: None,
                                                session_id: sid_main_ny.clone(),
                                                worker_session_id: Some(sid_w1_ny.clone()),
                                                title: "Approve worker tool".into(),
                                                detail: "Run tests in worktree".into(),
                                                question_detail: None,
                                                linked_pr_url: None,
                                                options: Vec::new(),
                                                approval_request_id: Some("req-mounted-1".into()),
                                                source_instance_id: None,
                                                source_instance_label: None,
                                                unread: true,
                                                created_at_ms: 7_000,
                                            },
                                            BotNeedsYouEntry {
                                                id: "ny-side-mounted".into(),
                                                bot_id: bot_id_ny.clone(),
                                                bot_name: "StableBot".into(),
                                                item_id: None,
                                                item_number: None,
                                                session_id: sid_side_ny.clone(),
                                                worker_session_id: None,
                                                title: "CROSS_TOPIC_NEEDS_YOU".into(),
                                                detail: "Waiting in another topic".into(),
                                                question_detail: None,
                                                linked_pr_url: None,
                                                options: Vec::new(),
                                                approval_request_id: None,
                                                source_instance_id: None,
                                                source_instance_label: None,
                                                unread: true,
                                                created_at_ms: 7_100,
                                            },
                                        ];
                                    });
                                })
                                .child(text("__add_needs_you__")),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    snapshot.update(|s| {
                                        s.revision += 1;
                                        s.statuses[0].needs_you.clear();
                                    });
                                })
                                .child(text("__clear_needs_you__")),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    snapshot.update(|s| {
                                        s.revision += 1;
                                        if let Some(entry) = s
                                            .mention_sessions
                                            .iter_mut()
                                            .find(|m| m.id == sid_ref_rename)
                                        {
                                            entry.title = "RefSessionV2".into();
                                        }
                                    });
                                })
                                .child(text("__rename_ref_session__")),
                        ),
                )
                .child(super::render_direct_chat_stage(
                    bot_id,
                    snapshot,
                    theme_memo,
                    bridge,
                    signal(String::new()),
                    signal(None),
                    signal(None),
                    signal(false),
                    signal(false),
                    signal(false),
                    signal(false),
                    BotRuntimePickerSignals::new(),
                    signal(false),
                    signal(0usize),
                    avatar_clock,
                ))
        }

        #[derive(Default)]
        struct MountedTree {
            root: Option<NodeId>,
            parents: HashMap<NodeId, NodeId>,
            children: HashMap<NodeId, Vec<NodeId>>,
            kinds: HashMap<NodeId, ViewKind>,
            frame_heights: HashMap<NodeId, f32>,
            texts: HashMap<NodeId, String>,
            pressable: HashSet<NodeId>,
        }

        impl MountedTree {
            fn pump(&mut self, core: &mut Core<SimpleTextEngine>) {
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
                            MountItem::Create { id, kind } => {
                                self.kinds.insert(id, kind);
                            }
                            MountItem::Insert { parent, child, .. } => {
                                if (self.root.is_none() && !self.parents.contains_key(&parent))
                                    || self.root == Some(child)
                                {
                                    self.root = Some(parent);
                                }
                                if let Some(prev_parent) = self.parents.insert(child, parent)
                                    && let Some(siblings) = self.children.get_mut(&prev_parent)
                                {
                                    siblings.retain(|&id| id != child);
                                }
                                let siblings = self.children.entry(parent).or_default();
                                if !siblings.contains(&child) {
                                    siblings.push(child);
                                }
                            }
                            MountItem::Remove { id } => {
                                if let Some(parent) = self.parents.remove(&id)
                                    && let Some(siblings) = self.children.get_mut(&parent)
                                {
                                    siblings.retain(|&child| child != id);
                                }
                            }
                            MountItem::Delete { id } => {
                                if let Some(parent) = self.parents.remove(&id)
                                    && let Some(siblings) = self.children.get_mut(&parent)
                                {
                                    siblings.retain(|&child| child != id);
                                }
                                self.children.remove(&id);
                                self.kinds.remove(&id);
                                self.frame_heights.remove(&id);
                                self.texts.remove(&id);
                                self.pressable.remove(&id);
                            }
                            MountItem::Frame { id, frame } => {
                                self.frame_heights.insert(id, frame.size.height.0);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.texts.insert(id, text.text.to_string());
                            }
                            MountItem::Events { id, events } => {
                                if events.contains(EventKind::Press) {
                                    self.pressable.insert(id);
                                } else {
                                    self.pressable.remove(&id);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }

            fn is_mounted(&self, id: NodeId) -> bool {
                let Some(root) = self.root else {
                    return false;
                };
                let mut cur = id;
                for _ in 0..128 {
                    if cur == root {
                        return true;
                    }
                    let Some(&parent) = self.parents.get(&cur) else {
                        return false;
                    };
                    cur = parent;
                }
                false
            }

            fn text_node(&self, needle: &str) -> Option<NodeId> {
                self.texts
                    .iter()
                    .find(|&(&id, txt)| self.is_mounted(id) && txt.contains(needle))
                    .map(|(&id, _)| id)
            }

            fn pressable_ancestor_of_text(&self, needle: &str) -> Option<NodeId> {
                let mut cur = self.text_node(needle)?;
                for _ in 0..32 {
                    if self.pressable.contains(&cur) {
                        return Some(cur);
                    }
                    cur = *self.parents.get(&cur)?;
                }
                None
            }

            fn scroll_ancestor_of_text(&self, needle: &str) -> Option<NodeId> {
                let mut cur = self.text_node(needle)?;
                for _ in 0..64 {
                    if self.kinds.get(&cur) == Some(&ViewKind::Scroll) {
                        return Some(cur);
                    }
                    cur = *self.parents.get(&cur)?;
                }
                None
            }

            fn ancestor_chain_to_scroll(&self, start: NodeId, scroll_id: NodeId) -> Vec<NodeId> {
                let mut chain = vec![start];
                let mut cur = start;
                for _ in 0..64 {
                    if cur == scroll_id {
                        break;
                    }
                    let Some(&parent) = self.parents.get(&cur) else {
                        break;
                    };
                    chain.push(parent);
                    cur = parent;
                }
                chain
            }
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(960.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<StreamStabilityStage>(|| ());
        core.mount_root(&root);
        let mut tree = MountedTree::default();
        tree.pump(&mut core);

        let main_scroll = tree
            .scroll_ancestor_of_text("BOT_HISTORY_SENTINEL")
            .expect("main scroll container");
        let baseline_scroll_h = *tree
            .frame_heights
            .get(&main_scroll)
            .expect("baseline scroll height");
        let user_node = tree
            .text_node("USER_HISTORY_SENTINEL")
            .expect("user message bubble mounted");
        let bot_node = tree
            .text_node("BOT_HISTORY_SENTINEL")
            .expect("bot message bubble mounted");
        let ref_token_v1 = tree
            .text_node("RefSessionV1")
            .expect("referenced session token mounted");
        let baseline_user_chain = tree.ancestor_chain_to_scroll(user_node, main_scroll);
        let baseline_bot_chain = tree.ancestor_chain_to_scroll(bot_node, main_scroll);
        let baseline_ref_chain = tree.ancestor_chain_to_scroll(ref_token_v1, main_scroll);

        let assert_bubbles_preserved = |tree: &MountedTree, phase: &str| {
            assert_eq!(
                tree.text_node("USER_HISTORY_SENTINEL"),
                Some(user_node),
                "user bubble text NodeId changed during {phase}"
            );
            assert_eq!(
                tree.text_node("BOT_HISTORY_SENTINEL"),
                Some(bot_node),
                "bot bubble text NodeId changed during {phase}"
            );
            assert_eq!(
                tree.text_node("RefSessionV1"),
                Some(ref_token_v1),
                "referenced session token NodeId changed during {phase}"
            );
            assert_eq!(
                tree.ancestor_chain_to_scroll(user_node, main_scroll),
                baseline_user_chain,
                "user bubble ancestor chain (including selectable view) changed during {phase}"
            );
            assert_eq!(
                tree.ancestor_chain_to_scroll(bot_node, main_scroll),
                baseline_bot_chain,
                "bot bubble ancestor chain (including selectable view) changed during {phase}"
            );
            assert_eq!(
                tree.ancestor_chain_to_scroll(ref_token_v1, main_scroll),
                baseline_ref_chain,
                "referenced session token ancestor chain changed during {phase}"
            );
            let current_h = *tree.frame_heights.get(&main_scroll).expect("scroll height");
            assert!(
                (current_h - baseline_scroll_h).abs() < 0.5,
                "scroll viewport height shifted during {phase}: {baseline_scroll_h} -> {current_h}"
            );
        };

        let churn_mentions_btn = tree
            .pressable_ancestor_of_text("__churn_mentions__")
            .expect("churn mentions button");
        let start_workers_btn = tree
            .pressable_ancestor_of_text("__start_workers__")
            .expect("start workers button");
        let rename_worker_btn = tree
            .pressable_ancestor_of_text("__rename_worker__")
            .expect("rename worker button");
        let finish_workers_btn = tree
            .pressable_ancestor_of_text("__finish_workers__")
            .expect("finish workers button");
        let add_needs_you_btn = tree
            .pressable_ancestor_of_text("__add_needs_you__")
            .expect("add needs_you button");
        let clear_needs_you_btn = tree
            .pressable_ancestor_of_text("__clear_needs_you__")
            .expect("clear needs_you button");
        let rename_ref_session_btn = tree
            .pressable_ancestor_of_text("__rename_ref_session__")
            .expect("rename ref session button");

        // 1. Alternating mention_sessions order + adding/renaming unreferenced worker sessions.
        core.component_event(churn_mentions_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert_bubbles_preserved(&tree, "mention_sessions churn");

        // 2. Starting background workers mounts the isolated worker banner without rebuilding bubbles.
        core.component_event(start_workers_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(tree.text_node("WORKER_PILL_V1").is_some());
        assert!(tree.text_node("WORKER_PILL_TWO").is_some());
        assert_bubbles_preserved(&tree, "active_workers start");

        // 3. Renaming an active worker updates the banner without rebuilding bubbles.
        core.component_event(rename_worker_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(tree.text_node("WORKER_PILL_V2").is_some());
        assert!(tree.text_node("WORKER_PILL_V1").is_none());
        assert_bubbles_preserved(&tree, "active_workers rename");

        // 4. Finishing all workers removes the banner without rebuilding bubbles.
        core.component_event(finish_workers_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(tree.text_node("WORKER_PILL_V2").is_none());
        assert_bubbles_preserved(&tree, "active_workers finish");

        // 5. Adding worker + cross-topic needs_you cards and toggling tool details preserves bubbles.
        core.component_event(add_needs_you_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(tree.text_node("CROSS_TOPIC_NEEDS_YOU").is_some());
        assert_bubbles_preserved(&tree, "needs_you appear");

        if let Some(details_btn) = tree.pressable_ancestor_of_text("Tool details") {
            core.component_event(details_btn, EventKind::Press, &EventPayload::None);
            tree.pump(&mut core);
            assert_bubbles_preserved(&tree, "needs_you toggle tool details");
        }

        core.component_event(clear_needs_you_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(tree.text_node("CROSS_TOPIC_NEEDS_YOU").is_none());
        assert_bubbles_preserved(&tree, "needs_you clear");

        // 6. Renaming the *referenced* session MUST refresh its inline token label.
        core.component_event(
            rename_ref_session_btn,
            EventKind::Press,
            &EventPayload::None,
        );
        tree.pump(&mut core);
        assert!(
            tree.text_node("RefSessionV2").is_some(),
            "renaming a referenced session must update its rendered inline token"
        );
    }

    #[test]
    fn live_copilot_summary_helpers_format_duration_and_avoid_trailing_ellipses() {
        use super::{
            BotLiveCoPilotMode, BotSpaceLocale, bot_live_codes, format_live_summary_duration,
            live_summary_end_reason_label, live_summary_mode_label,
        };
        assert_eq!(format_live_summary_duration(0), "0s");
        assert_eq!(format_live_summary_duration(42_500), "42s");
        assert_eq!(format_live_summary_duration(120_000), "2m");
        assert_eq!(format_live_summary_duration(135_000), "2m 15s");
        assert_eq!(format_live_summary_duration(3_840_000), "1h 04m");

        for locale in [
            BotSpaceLocale::En,
            BotSpaceLocale::ZhCn,
            BotSpaceLocale::ZhTw,
        ] {
            for mode in [
                BotLiveCoPilotMode::Guide,
                BotLiveCoPilotMode::CoOp,
                BotLiveCoPilotMode::Demonstrate,
            ] {
                let label = live_summary_mode_label(mode, locale);
                assert!(!label.ends_with('…') && !label.ends_with("..."));
            }
            for reason in [
                bot_live_codes::IDLE_TIMEOUT,
                "handover",
                bot_live_codes::HARD_STOPPED,
            ] {
                let badge = live_summary_end_reason_label(reason, locale).unwrap();
                assert!(!badge.ends_with('…') && !badge.ends_with("..."));
            }
            assert!(live_summary_end_reason_label("owner_closed", locale).is_none());
        }
    }

    #[test]
    fn activity_pill_has_no_trailing_phantom_gap_when_headline_truncates() {
        use std::{collections::HashMap, sync::Arc};

        use nsh_core::{
            AttributedText, Bounds, Core, MountItem, NodeId, Points, Size, TextEngine, TextLayout,
            ViewKind,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{BotAvatar, BotExpressionState, BotId};

        use super::{
            BotSpaceLocale, BotToolActivityRow, BotToolActivityState, TurnToolActivitySummary,
            render_bot_tool_activity_bar,
        };
        use crate::{
            avatar::use_avatar_clock,
            theme::{SpaceTheme, bot_palette},
        };

        #[derive(Default)]
        struct MonoTextEngine;

        impl TextEngine for MonoTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points(18.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(18.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn PillStage() -> impl IntoElement {
            let bot_id = BotId::parse("bot_pill").unwrap();
            let avatar = BotAvatar::default();
            let theme = SpaceTheme::from_snapshot(&crate::bridge::BotSpaceSnapshot::default());
            let pal = bot_palette(avatar.tile_color, theme.dark);
            let clock = use_avatar_clock();
            let activity = TurnToolActivitySummary {
                turn_key: 1,
                items: vec![
                    BotToolActivityRow {
                        key: "worker:1".into(),
                        label: "后台 Agent 处理中：Fix 3 Bot UI bugs: sidebar close, card layout, composer height, and trailing width".into(),
                        detail: None,
                        state: BotToolActivityState::Running,
                    },
                    BotToolActivityRow {
                        key: "tool:2".into(),
                        label: "Checked status".into(),
                        detail: None,
                        state: BotToolActivityState::Completed,
                    },
                ],
                running_count: 1,
                failed_count: 0,
            };
            let drawer = signal(false);
            view().size_full().child(render_bot_tool_activity_bar(
                &bot_id,
                &avatar,
                BotExpressionState::Working,
                &activity,
                true,
                pal,
                theme,
                BotSpaceLocale::ZhCn,
                px(760.0).into(),
                drawer,
                || {},
                clock,
            ))
        }

        let mut core = Core::new(
            MonoTextEngine,
            Size {
                width: Points(960.0),
                height: Points(400.0),
            },
        );
        let root = Root::new::<PillStage>(|| ());
        core.mount_root(&root);
        let mut frames: HashMap<NodeId, Bounds<Points>> = HashMap::new();
        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut children: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        let mut kinds: HashMap<NodeId, ViewKind> = HashMap::new();
        let mut texts: HashMap<NodeId, String> = HashMap::new();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::Create { id, kind } => {
                        kinds.insert(id, kind);
                    }
                    MountItem::Insert { parent, child, .. } => {
                        parents.insert(child, parent);
                        children.entry(parent).or_default().push(child);
                    }
                    MountItem::Frame { id, frame } => {
                        frames.insert(id, frame);
                    }
                    MountItem::Text { id, text, .. } => {
                        texts.insert(id, text.text.to_string());
                    }
                    _ => {}
                }
            }
        }

        let badge_text = texts
            .iter()
            .find(|(_, txt)| txt.as_str() == "1/2")
            .map(|(&id, _)| id)
            .expect("count badge mounted");
        let badge_box = *parents.get(&badge_text).expect("badge container");
        let pill_id = *parents.get(&badge_box).expect("pill button");
        let pill_frame = *frames.get(&pill_id).expect("pill frame");
        let pill_children = children.get(&pill_id).expect("pill children");
        let chevron_id = *pill_children.last().expect("trailing chevron");
        let chevron_frame = *frames.get(&chevron_id).expect("chevron frame");
        let chevron_right = chevron_frame.origin.x.0 + chevron_frame.size.width.0;
        let trailing_space = pill_frame.size.width.0 - chevron_right;
        assert!(
            trailing_space <= 16.0,
            "activity pill has phantom trailing gap ({trailing_space:.1}px): pill_w={}, chevron_right={chevron_right}",
            pill_frame.size.width.0,
        );
    }

    #[test]
    fn needs_you_tray_separates_approvals_collapses_multi_items_and_dispatches_option_replies() {
        use std::{
            cell::RefCell,
            collections::{HashMap, HashSet},
            sync::Arc,
        };

        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{IntoElement, JsEvent, Root, component},
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotItemId, BotItemStatus, BotLookAroundConfig,
            BotMemoryConfig, BotNeedsYouEntry, BotRecord, BotReplyStyle, BotStatusSnapshot,
            SessionToolSettings, VibexSessionId, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot, BotSpaceViewTarget},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct SimpleTextEngine;
        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let w = (chars as f32 * 8.0).min(max_width.map_or(f32::INFINITY, |m| m.0));
                Size {
                    width: Points(w),
                    height: Points(18.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let bot_id = BotId::parse("bot_tray").unwrap();
        let sid_main = VibexSessionId::parse("session_tray_main").unwrap();
        let item_32 = BotItemId::new();
        let item_30 = BotItemId::new();

        let mut snap = BotSpaceSnapshot {
            target: BotSpaceViewTarget::Bot(bot_id.clone()),
            ..Default::default()
        };
        snap.statuses.push(BotStatusSnapshot {
            bot: BotRecord {
                id: bot_id.clone(),
                slug: "fang".into(),
                name: "Fang".into(),
                description: String::new(),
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
                home_session_id: Some(sid_main.clone()),
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            },
            expression: BotExpressionState::NeedsYou,
            active_workers: Vec::new(),
            managed_sessions: Vec::new(),
            needs_you: vec![
                BotNeedsYouEntry {
                    id: "perm:req-push".into(),
                    bot_id: bot_id.clone(),
                    bot_name: "Fang".into(),
                    item_id: None,
                    item_number: None,
                    session_id: sid_main.clone(),
                    worker_session_id: None,
                    title: "Run git push".into(),
                    detail: "Approval required".into(),
                    question_detail: None,
                    linked_pr_url: None,
                    options: Vec::new(),
                    approval_request_id: Some("req-push".into()),
                    source_instance_id: None,
                    source_instance_label: None,
                    unread: false,
                    created_at_ms: 3_000,
                },
                BotNeedsYouEntry {
                    id: format!("item:{}", item_32.as_str()),
                    bot_id: bot_id.clone(),
                    bot_name: "Fang".into(),
                    item_id: Some(item_32.clone()),
                    item_number: Some(32),
                    session_id: sid_main.clone(),
                    worker_session_id: None,
                    title: "#32 Issue #46 roadmap".into(),
                    detail: "Pick Plan A or Plan B".into(),
                    question_detail: None,
                    linked_pr_url: None,
                    options: vec!["Plan A".into(), "Plan B".into()],
                    approval_request_id: None,
                    source_instance_id: None,
                    source_instance_label: None,
                    unread: false,
                    created_at_ms: 2_000,
                },
                BotNeedsYouEntry {
                    id: format!("item:{}", item_30.as_str()),
                    bot_id: bot_id.clone(),
                    bot_name: "Fang".into(),
                    item_id: Some(item_30.clone()),
                    item_number: Some(30),
                    session_id: sid_main.clone(),
                    worker_session_id: None,
                    title: "#30 Issue #101 rebase".into(),
                    detail: "Should I dispatch the worker?".into(),
                    question_detail: None,
                    linked_pr_url: None,
                    options: Vec::new(),
                    approval_request_id: None,
                    source_instance_id: None,
                    source_instance_label: None,
                    unread: false,
                    created_at_ms: 1_500,
                },
            ],
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
        });
        snap.selected_session_by_bot
            .insert(bot_id.clone(), sid_main.clone());

        let (bridge, mut rx) = BotSpaceBridge::new(snap.clone());
        thread_local! {
            static TRAY_SETUP: RefCell<Option<(BotId, BotSpaceSnapshot, Arc<BotSpaceBridge>)>> =
                const { RefCell::new(None) };
        }
        TRAY_SETUP.with(|slot| *slot.borrow_mut() = Some((bot_id.clone(), snap, bridge)));

        #[component]
        fn TrayStage() -> impl IntoElement {
            let (bot_id, snap, bridge) = TRAY_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("tray setup");
            let snapshot = signal(snap);
            let theme_memo = computed(move || snapshot.with(SpaceTheme::from_snapshot));
            let avatar_clock = use_avatar_clock();
            super::render_direct_chat_stage(
                bot_id,
                snapshot,
                theme_memo,
                bridge,
                signal(String::new()),
                signal(None),
                signal(None),
                signal(false),
                signal(false),
                signal(false),
                signal(false),
                BotRuntimePickerSignals::new(),
                signal(false),
                signal(0usize),
                avatar_clock,
            )
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(960.0),
                height: Points(680.0),
            },
        );
        let root = Root::new::<TrayStage>(|| ());
        core.mount_root(&root);

        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut texts: HashMap<NodeId, String> = HashMap::new();
        let mut pressable: HashSet<NodeId> = HashSet::new();
        let mut mounted: HashSet<NodeId> = HashSet::new();
        let pump = |core: &mut Core<SimpleTextEngine>,
                    parents: &mut HashMap<NodeId, NodeId>,
                    texts: &mut HashMap<NodeId, String>,
                    pressable: &mut HashSet<NodeId>,
                    mounted: &mut HashSet<NodeId>| {
            for _ in 0..6 {
                let mut evs = Vec::new();
                core.take_events(&mut evs);
                for ev in evs {
                    if let JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } = ev
                    {
                        core.component_layout(host, id, &listener, frame);
                    }
                }
                let Some(batch) = core.commit() else {
                    break;
                };
                for item in batch.items {
                    match item {
                        MountItem::Create { id, .. } => {
                            mounted.insert(id);
                        }
                        MountItem::Insert { parent, child, .. } => {
                            parents.insert(child, parent);
                            mounted.insert(child);
                        }
                        MountItem::Remove { id } | MountItem::Delete { id } => {
                            parents.remove(&id);
                            mounted.remove(&id);
                            texts.remove(&id);
                            pressable.remove(&id);
                        }
                        MountItem::Text { id, text, .. } => {
                            texts.insert(id, text.text.to_string());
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
        };
        let find_pressable = |needle: &str,
                              parents: &HashMap<NodeId, NodeId>,
                              texts: &HashMap<NodeId, String>,
                              pressable: &HashSet<NodeId>,
                              mounted: &HashSet<NodeId>|
         -> Option<NodeId> {
            let mut cur = texts
                .iter()
                .find(|&(&id, txt)| mounted.contains(&id) && txt.as_str() == needle)
                .map(|(&id, _)| id)?;
            for _ in 0..24 {
                if pressable.contains(&cur) {
                    return Some(cur);
                }
                cur = *parents.get(&cur)?;
            }
            None
        };

        pump(
            &mut core,
            &mut parents,
            &mut texts,
            &mut pressable,
            &mut mounted,
        );

        // Approval card is immediately visible and labeled "Approval needed".
        assert!(texts.values().any(|t| t == "Approval needed"));
        // Multiple work items start collapsed into the compact dock summary bar.
        assert!(
            texts
                .values()
                .any(|t| t.contains("2 items need your input"))
        );
        assert!(
            !texts.values().any(|t| t == "Plan A"),
            "multi-item work tray should start collapsed"
        );
        // Legacy "Mark read" button is gone.
        assert!(!texts.values().any(|t| t == "Mark read"));

        // Expand the work-item dock and click quick option "Plan A".
        let expand_btn = find_pressable("Expand", &parents, &texts, &pressable, &mounted)
            .expect("expand button");
        core.component_event(expand_btn, EventKind::Press, &EventPayload::None);
        pump(
            &mut core,
            &mut parents,
            &mut texts,
            &mut pressable,
            &mut mounted,
        );

        assert!(texts.values().any(|t| t == "Needs input"));
        let plan_a_btn = find_pressable("Plan A", &parents, &texts, &pressable, &mounted)
            .expect("Plan A option button");
        core.component_event(plan_a_btn, EventKind::Press, &EventPayload::None);

        let cmd = rx.try_recv().expect("option click emits ReplyNeedsYouItem");
        assert!(matches!(
            cmd,
            BotSpaceCommand::ReplyNeedsYouItem {
                item_id,
                reply_text,
                ..
            } if item_id == item_32 && reply_text == "Plan A"
        ));

        // Clicking Done on #30 emits UpdateItemStatus(Done) instead of misleading DismissNeedsYou.
        let done_btn =
            find_pressable("Done", &parents, &texts, &pressable, &mounted).expect("Done button");
        core.component_event(done_btn, EventKind::Press, &EventPayload::None);
        let cmd2 = rx.try_recv().expect("Done emits UpdateItemStatus");
        assert!(matches!(
            cmd2,
            BotSpaceCommand::UpdateItemStatus {
                status: BotItemStatus::Done,
                ..
            }
        ));
    }
}
