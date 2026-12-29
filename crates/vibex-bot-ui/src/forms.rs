//! Humanized conversational form cards, interactive `UiSurface` cards, and
//! friendly activity/permission copy helpers for Vibex Bot direct chats.

use std::collections::HashMap;
use std::sync::Arc;

use nsh_base::{MarkdownOptions, button, input, text_view};
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{
    BotId, ElicitationAnswerValue, ElicitationField, ElicitationFieldKind, ElicitationRequest,
    ElicitationRequestStatus, ElicitationResolution, ElicitationResolutionAction, UiButtonKind,
    UiGap, UiNode, UiNodeKind, UiSemanticTone, UiStackDirection, UiSurfaceMode, UiSurfacePayload,
    UiSurfaceStatus, VibexSessionId, unix_timestamp_ms,
};
use vibex_ui::agent::ElicitationFormDraft;
use vibex_ui::ui_surface::{
    ResolvedUiSurface, UiSurfaceFormState, compute_table_column_weights, display_text_width,
    format_table_row_copy_text,
};

use crate::{
    bridge::{
        BOT_HTML_CANVAS_COMPONENT, BotSpaceAppearance, BotSpaceBridge, BotSpaceCommand,
        BotSpaceLocale, BotUiSurfaceInlineState, BotUiSurfaceSnapshotState,
    },
    controls::{badge_pill, gradient_button, icon_btn, pill_button},
    icons,
    theme::{BotPalette, SpaceTheme, with_alpha},
};

/// Translates raw tool/MCP identifiers into warm, human-readable status text
/// suitable for a personal assistant chat. Returns `None` for silent UI-only
/// helpers (such as input-prediction placeholders) that should never surface as
/// visible tool chatter.
#[cfg(test)]
pub(crate) fn humanize_tool_activity(
    tool_name: &str,
    summary: &str,
    running: bool,
    locale: BotSpaceLocale,
) -> Option<String> {
    vibex_ui::bot::humanize_bot_tool_activity(tool_name, summary, running, locale.shared())
}

/// Converts raw tool approval titles/details (such as `Agent-delegation_vibex_react`
/// / `Approval required (CustomTool)`) into warm, conversational confirmation copy
/// plus an optional compact technical identifier for curious users.
pub(crate) fn humanize_permission_card(
    bot_name: &str,
    raw_title: &str,
    raw_detail: &str,
    locale: BotSpaceLocale,
) -> (String, String, Option<String>) {
    let title_trimmed = raw_title.trim();
    let detail_trimmed = raw_detail.trim();
    let lower = title_trimmed.to_ascii_lowercase();
    let is_generic_approval_detail =
        detail_trimmed.is_empty() || detail_trimmed.starts_with("Approval required (");

    let (friendly_title, friendly_body, tech_ref) = if lower.contains("vibex_react") {
        (
            locale
                .tr(
                    "React to your message?",
                    "想给你的消息贴个表情",
                    "想給你的訊息貼個表情",
                )
                .to_string(),
            locale.tr_fmt(
                "{bot} would like to attach an emoji reaction to your message.",
                "{bot} 想为你的消息添加一个表情回应，允许后以后可以更自然地互动。",
                "{bot} 想為你的訊息新增一個表情回應，允許後以後可以更自然地互動。",
                &[("bot", bot_name.to_string())],
            ),
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("set_session_title") {
        (
            locale
                .tr(
                    "Update conversation title?",
                    "想整理一下当前对话标题",
                    "想整理一下目前對話標題",
                )
                .to_string(),
            locale.tr_fmt(
                "{bot} wants to update the title for this chat so it's easier to find later.",
                "{bot} 想帮你把这段对话的标题更新得更清晰，方便以后回看。",
                "{bot} 想幫你把這段對話的標題更新得更清晰，方便以後回看。",
                &[("bot", bot_name.to_string())],
            ),
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("vibex_delegate") || lower.contains("delegate_to_agent") {
        (
            locale
                .tr(
                    "Start a background coding Agent?",
                    "想派发一位后台工程 Agent 来干活",
                    "想派發一位後台工程 Agent 來處理",
                )
                .to_string(),
            if is_generic_approval_detail {
                locale.tr_fmt(
                    "{bot} wants to spin up an isolated worker Agent to handle this task without touching your current checkout.",
                    "{bot} 想在独立工作区派发一个后台工程 Agent 来处理这项任务，不会直接改动你当前的分支。",
                    "{bot} 想在獨立工作區派發一個後台工程 Agent 來處理這項任務，不會直接更動你目前的分支。",
                    &[("bot", bot_name.to_string())],
                )
            } else {
                detail_trimmed.to_string()
            },
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("vibex_render_ui")
        || lower.contains("vibex_update_ui")
        || lower.contains("vibex_render_html")
    {
        (
            locale
                .tr(
                    "Show an interactive card?",
                    "想发一张交互卡片给你确认",
                    "想傳一張互動卡片給你確認",
                )
                .to_string(),
            locale.tr_fmt(
                "{bot} wants to present a structured card so you can review or pick options directly.",
                "{bot} 想在对话里发一张交互卡片，方便你直接点选或查看结果。",
                "{bot} 想在對話裡傳一張互動卡片，方便你直接點選或檢視結果。",
                &[("bot", bot_name.to_string())],
            ),
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("bot_update_avatar") {
        (
            locale
                .tr(
                    "Update 3D avatar?",
                    "想换一个新的 3D 形象",
                    "想換一個新的 3D 形象",
                )
                .to_string(),
            locale.tr_fmt(
                "{bot} wants to apply the updated 3D look right now.",
                "{bot} 想马上把新的 3D 造型和配色换上。",
                "{bot} 想馬上把新的 3D 造型與配色換上。",
                &[("bot", bot_name.to_string())],
            ),
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("bot_memory") {
        (
            locale
                .tr(
                    "Update long-term memory?",
                    "想记下或更新一条长期记忆",
                    "想記下或更新一條長期記憶",
                )
                .to_string(),
            if is_generic_approval_detail {
                locale.tr_fmt(
                    "{bot} wants to save a preference or note to its durable memory.",
                    "{bot} 想把刚才的约定或偏好写进长期记忆，下次继续记住。",
                    "{bot} 想把剛才的約定或偏好寫進長期記憶，下次繼續記住。",
                    &[("bot", bot_name.to_string())],
                )
            } else {
                detail_trimmed.to_string()
            },
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("bot_item_list") {
        (
            locale
                .tr(
                    "List work items?",
                    "想查看工作事项列表",
                    "想檢視工作事項清單",
                )
                .to_string(),
            if is_generic_approval_detail {
                locale.tr_fmt(
                    "{bot} wants to inspect the current work items.",
                    "{bot} 想查看当前的工作事项列表。",
                    "{bot} 想檢視目前的工作事項清單。",
                    &[("bot", bot_name.to_string())],
                )
            } else {
                detail_trimmed.to_string()
            },
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("bot_item_get") {
        (
            locale
                .tr(
                    "Inspect a work item?",
                    "想查看工作事项详情",
                    "想檢視工作事項詳情",
                )
                .to_string(),
            if is_generic_approval_detail {
                locale.tr_fmt(
                    "{bot} wants to inspect the latest details of a work item.",
                    "{bot} 想查看一条工作事项的最新详情。",
                    "{bot} 想檢視一條工作事項的最新詳情。",
                    &[("bot", bot_name.to_string())],
                )
            } else {
                detail_trimmed.to_string()
            },
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("bot_routine_list") {
        (
            locale
                .tr(
                    "List scheduled routines?",
                    "想查看定时任务列表",
                    "想檢視定時任務清單",
                )
                .to_string(),
            if is_generic_approval_detail {
                locale.tr_fmt(
                    "{bot} wants to inspect the current scheduled routines.",
                    "{bot} 想查看当前已安排的定时任务列表。",
                    "{bot} 想檢視目前安排的定時任務清單。",
                    &[("bot", bot_name.to_string())],
                )
            } else {
                detail_trimmed.to_string()
            },
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("bot_routine_update") {
        (
            locale
                .tr(
                    "Update a scheduled routine?",
                    "想修改一个定时任务",
                    "想修改一個定時任務",
                )
                .to_string(),
            if is_generic_approval_detail {
                locale.tr_fmt(
                    "{bot} wants to update the schedule, status, or details of an existing routine.",
                    "{bot} 想调整已有定时任务的计划、启停状态或内容。",
                    "{bot} 想調整既有定時任務的排程、啟停狀態或內容。",
                    &[("bot", bot_name.to_string())],
                )
            } else {
                detail_trimmed.to_string()
            },
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("bot_routine_delete") {
        (
            locale
                .tr(
                    "Delete a scheduled routine?",
                    "想删除一个定时任务",
                    "想刪除一個定時任務",
                )
                .to_string(),
            if is_generic_approval_detail {
                locale.tr_fmt(
                    "{bot} wants to remove an existing scheduled routine.",
                    "{bot} 想删除一条已有的定时任务。",
                    "{bot} 想刪除一條既有的定時任務。",
                    &[("bot", bot_name.to_string())],
                )
            } else {
                detail_trimmed.to_string()
            },
            Some(title_trimmed.to_string()),
        )
    } else if lower.contains("bot_routine") || lower.contains("bot_check_back") {
        (
            locale
                .tr(
                    "Schedule a routine?",
                    "想帮你安排一个定时任务",
                    "想幫你安排一個定時任務",
                )
                .to_string(),
            if is_generic_approval_detail {
                locale.tr_fmt(
                    "{bot} wants to schedule an automated follow-up or recurring check-in.",
                    "{bot} 想为你创建一个定时回访或周期例行任务。",
                    "{bot} 想為你建立一個定時回訪或週期例行任務。",
                    &[("bot", bot_name.to_string())],
                )
            } else {
                detail_trimmed.to_string()
            },
            Some(title_trimmed.to_string()),
        )
    } else if lower.starts_with("agent-delegation_")
        || lower.starts_with("mcp_")
        || lower.contains("vibex_")
        || is_generic_approval_detail
    {
        let label = clean_tool_label(title_trimmed, "");
        (
            locale.tr_fmt(
                "Run {label}?",
                "需要你确认一下：{label}",
                "需要你確認一下：{label}",
                &[("label", label)],
            ),
            if is_generic_approval_detail {
                locale.tr_fmt(
                    "{bot} needs your okay before continuing this action.",
                    "{bot} 准备继续执行这一步操作，点一下允许就会接着往下办。",
                    "{bot} 準備繼續執行這一步操作，點一下允許就會接著往下辦。",
                    &[("bot", bot_name.to_string())],
                )
            } else {
                detail_trimmed.to_string()
            },
            Some(title_trimmed.to_string()),
        )
    } else {
        (title_trimmed.to_string(), detail_trimmed.to_string(), None)
    };

    (friendly_title, friendly_body, tech_ref)
}

fn clean_tool_label(raw_name: &str, summary: &str) -> String {
    vibex_ui::bot::clean_bot_tool_label(raw_name, summary)
}

/// Renders a conversational Bot question/form card for an `ElicitationRequest`
/// (both interactive pending mode and compact resolved receipt mode).
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_elicitation_card(
    request: &ElicitationRequest,
    resolution: Option<&ElicitationResolution>,
    bot_id: BotId,
    bot_name: &str,
    pal: BotPalette,
    theme: SpaceTheme,
    locale: BotSpaceLocale,
    max_w: Length,
    bridge: Arc<BotSpaceBridge>,
    drafts: Signal<HashMap<String, ElicitationFormDraft>>,
    errors: Signal<HashMap<String, String>>,
) -> AnyElement {
    let req_key = request.id.as_str().to_string();
    let resolved_action = resolution.map(|r| r.action).or(match request.status {
        ElicitationRequestStatus::Pending => None,
        ElicitationRequestStatus::Accepted => Some(ElicitationResolutionAction::Accept),
        ElicitationRequestStatus::Declined => Some(ElicitationResolutionAction::Decline),
        ElicitationRequestStatus::Cancelled => Some(ElicitationResolutionAction::Cancel),
    });

    if let Some(action) = resolved_action {
        let summary = format_elicitation_receipt(request, resolution, action, locale);
        let (badge_label, badge_bg, badge_fg) = match action {
            ElicitationResolutionAction::Accept => (
                locale.tr("Answered", "已回复", "已回覆"),
                with_alpha(theme.success, 0.14),
                theme.success,
            ),
            ElicitationResolutionAction::Decline | ElicitationResolutionAction::Cancel => (
                locale.tr("Skipped", "已跳过", "已跳過"),
                theme.surface_subtle,
                theme.fg_muted,
            ),
        };
        return view()
            .key(format!("bot-elicit-done-{req_key}"))
            .w_full()
            .min_w(px(0.0))
            .pt(px(10.0))
            .flex_row()
            .justify_start()
            .child(
                view()
                    .flex_shrink(1.0)
                    .w_full()
                    .min_w(px(0.0))
                    .max_w(max_w)
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(16.0))
                    .bg(theme.surface_subtle)
                    .border(px(1.0))
                    .border_color(theme.border_subtle)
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
                                svg(icons::check())
                                    .size(px(13.0))
                                    .flex_shrink_0()
                                    .text_color(badge_fg),
                            )
                            .child(
                                text(summary)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(12.5))
                                    .text_color(theme.fg_secondary)
                                    .truncate(),
                            ),
                    )
                    .child(badge_pill(badge_label, badge_bg, badge_fg)),
            )
            .into_element();
    }

    // Active pending conversational form card.
    // Keep the card shell and text inputs stably mounted across typing by reading
    // per-field draft values and validation errors only inside fine-grained
    // reactive closures / inner `dynamic` slots.
    let default_draft = ElicitationFormDraft::from_request(request);

    let card_title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            locale.tr_fmt(
                "Quick question from {bot}",
                "{bot} 想和你确认几个小细节",
                "{bot} 想和你確認幾個小細節",
                &[("bot", bot_name.to_string())],
            )
        });

    let mut card = view()
        .key(format!("bot-elicit-card-{req_key}"))
        .flex_shrink(1.0)
        .w_full()
        .min_w(px(0.0))
        .max_w(max_w)
        .p(px(16.0))
        .rounded(px(18.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(with_alpha(pal.accent, 0.32))
        .gap(px(12.0))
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
                        .gap(px(7.0))
                        .child(
                            svg(icons::message_circle())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(pal.accent),
                        )
                        .child(
                            text(card_title)
                                .flex_1()
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        ),
                )
                .child(badge_pill(
                    locale.tr("Waiting for you", "等你回复", "等你回覆"),
                    pal.soft_tint,
                    pal.accent,
                )),
        );

    let msg_text = request.message.trim();
    if !msg_text.is_empty() {
        card = card.child(
            text(msg_text.to_string())
                .w_full()
                .text_size(px(13.0))
                .line_height(px(19.0))
                .text_color(theme.fg_secondary),
        );
    }
    if let Some(desc) = request
        .description
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty() && *d != msg_text)
    {
        card = card.child(
            text(desc.to_string())
                .w_full()
                .text_size(px(12.0))
                .line_height(px(17.5))
                .text_color(theme.fg_muted),
        );
    }

    for field in &request.fields {
        card = card.child(render_elicitation_field(
            request,
            field,
            &default_draft,
            pal,
            theme,
            locale,
            drafts,
            errors,
        ));
    }

    {
        let rk_err = req_key.clone();
        let err_memo = computed(move || errors.with(|map| map.get(&rk_err).cloned()));
        card = card.child(dynamic(move || {
            let Some(err_text) = err_memo.get() else {
                return view().into_element();
            };
            view()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(10.0))
                .bg(with_alpha(theme.danger, 0.10))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    svg(icons::alert_triangle())
                        .size(px(12.0))
                        .text_color(theme.danger),
                )
                .child(
                    text(err_text)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(theme.danger),
                )
                .into_element()
        }));
    }

    // Friendly action buttons
    let req_decline = request.clone();
    let bid_decline = bot_id.clone();
    let bridge_decline = bridge.clone();
    let key_decline = req_key.clone();

    let req_accept = request.clone();
    let bid_accept = bot_id;
    let bridge_accept = bridge;
    let key_accept = req_key;

    let send_label = locale.tr_fmt(
        "Reply to {bot}",
        "回复 {bot}",
        "回覆 {bot}",
        &[("bot", bot_name.to_string())],
    );

    card = card.child(
        view()
            .w_full()
            .pt(px(4.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(pill_button(
                locale.tr("Skip for now", "先跳过", "先跳過"),
                None,
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                Some(theme.border_subtle),
                move || {
                    let draft = drafts
                        .with_untracked(|m| m.get(&key_decline).cloned())
                        .unwrap_or_else(|| ElicitationFormDraft::from_request(&req_decline));
                    match draft.resolve_request(
                        &req_decline,
                        ElicitationResolutionAction::Decline,
                        unix_timestamp_ms(),
                    ) {
                        Ok(resolve_req) => {
                            errors.update(|m| {
                                m.remove(&key_decline);
                            });
                            bridge_decline.send(BotSpaceCommand::ResolveElicitation {
                                bot_id: bid_decline.clone(),
                                request: resolve_req,
                            });
                        }
                        Err(err) => {
                            errors.update(|m| {
                                m.insert(key_decline.clone(), err.message.clone());
                            });
                        }
                    }
                },
            ))
            .child(gradient_button(
                send_label,
                Some(icons::check()),
                pal.grad_from,
                pal.grad_to,
                pal.bubble_fg,
                false,
                move || {
                    let draft = drafts
                        .with_untracked(|m| m.get(&key_accept).cloned())
                        .unwrap_or_else(|| ElicitationFormDraft::from_request(&req_accept));
                    match draft.resolve_request(
                        &req_accept,
                        ElicitationResolutionAction::Accept,
                        unix_timestamp_ms(),
                    ) {
                        Ok(resolve_req) => {
                            errors.update(|m| {
                                m.remove(&key_accept);
                            });
                            bridge_accept.send(BotSpaceCommand::ResolveElicitation {
                                bot_id: bid_accept.clone(),
                                request: resolve_req,
                            });
                        }
                        Err(err) => {
                            errors.update(|m| {
                                m.insert(key_accept.clone(), err.message.clone());
                            });
                        }
                    }
                },
            )),
    );

    view()
        .w_full()
        .min_w(px(0.0))
        .pt(px(12.0))
        .flex_row()
        .justify_start()
        .child(card)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_elicitation_field(
    request: &ElicitationRequest,
    field: &ElicitationField,
    default_draft: &ElicitationFormDraft,
    pal: BotPalette,
    theme: SpaceTheme,
    locale: BotSpaceLocale,
    drafts: Signal<HashMap<String, ElicitationFormDraft>>,
    errors: Signal<HashMap<String, String>>,
) -> AnyElement {
    let req_key = request.id.as_str().to_string();
    let req_template = request.clone();
    let field_id = field.id.clone();

    let mut header = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            text(field.title.clone())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        );
    if field.required {
        header = header.child(
            text("*")
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(pal.accent),
        );
    }

    let mut col = view()
        .key(format!("elicit-field-{req_key}-{field_id}"))
        .w_full()
        .min_w(px(0.0))
        .gap(px(6.0))
        .child(header);

    if let Some(desc) = field
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        col = col.child(
            text(desc.to_string())
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    }

    match &field.kind {
        ElicitationFieldKind::Text { options, .. } if !options.is_empty() => {
            let default_selected = default_draft.text(&field.id).unwrap_or("").to_string();
            let rk_memo = req_key.clone();
            let fid_memo = field_id.clone();
            let sel_memo = computed(move || {
                drafts
                    .with(|m| {
                        m.get(&rk_memo)
                            .and_then(|d| d.text(&fid_memo))
                            .map(ToOwned::to_owned)
                    })
                    .unwrap_or_else(|| default_selected.clone())
            });
            let options = options.clone();
            col = col.child(dynamic(move || {
                let selected = sel_memo.get();
                let mut choices = view().w_full().flex_row().flex_wrap().gap(px(6.0));
                for opt in &options {
                    let is_sel = selected == opt.value;
                    let rk = req_key.clone();
                    let rt = req_template.clone();
                    let fid = field_id.clone();
                    let val = opt.value.clone();
                    let mut chip = button()
                        .on_press(move || {
                            drafts.update(|m| {
                                let entry = m
                                    .entry(rk.clone())
                                    .or_insert_with(|| ElicitationFormDraft::from_request(&rt));
                                entry.select_option(fid.clone(), val.clone());
                            });
                            errors.update(|m| {
                                m.remove(&rk);
                            });
                        })
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(12.0))
                        .bg(if is_sel {
                            pal.soft_tint
                        } else {
                            theme.surface_subtle
                        })
                        .border(px(1.0))
                        .border_color(if is_sel {
                            pal.accent
                        } else {
                            theme.border_subtle
                        })
                        .cursor_pointer()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .hover(move |s| {
                            s.bg(if is_sel {
                                pal.soft_tint
                            } else {
                                theme.surface_hover
                            })
                        });
                    if is_sel {
                        chip = chip.child(
                            svg(icons::check())
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(pal.accent),
                        );
                    }
                    let mut label_col = view().min_w(px(0.0)).gap(px(1.5)).child(
                        text(opt.title.clone())
                            .text_size(px(12.5))
                            .font_weight(if is_sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_sel { pal.accent } else { theme.fg }),
                    );
                    if let Some(opt_desc) = opt
                        .description
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        label_col = label_col.child(
                            text(opt_desc.to_string())
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        );
                    }
                    choices = choices.child(chip.child(label_col));
                }
                choices.into_element()
            }));
        }
        ElicitationFieldKind::MultiSelect { options, .. } => {
            let option_vals: Vec<String> = options.iter().map(|o| o.value.clone()).collect();
            let default_flags: Vec<bool> = options
                .iter()
                .map(|o| default_draft.multi_selected(&field.id, &o.value))
                .collect();
            let rk_memo = req_key.clone();
            let fid_memo = field_id.clone();
            let flags_memo = computed(move || {
                drafts
                    .with(|m| {
                        m.get(&rk_memo).map(|d| {
                            option_vals
                                .iter()
                                .map(|v| d.multi_selected(&fid_memo, v))
                                .collect::<Vec<_>>()
                        })
                    })
                    .unwrap_or_else(|| default_flags.clone())
            });
            let options = options.clone();
            col = col.child(dynamic(move || {
                let flags = flags_memo.get();
                let mut choices = view().w_full().flex_row().flex_wrap().gap(px(6.0));
                for (idx, opt) in options.iter().enumerate() {
                    let is_sel = flags.get(idx).copied().unwrap_or(false);
                    let rk = req_key.clone();
                    let rt = req_template.clone();
                    let fid = field_id.clone();
                    let val = opt.value.clone();
                    let mut chip = button()
                        .on_press(move || {
                            drafts.update(|m| {
                                let entry = m
                                    .entry(rk.clone())
                                    .or_insert_with(|| ElicitationFormDraft::from_request(&rt));
                                entry.toggle_multi_option(fid.clone(), val.clone());
                            });
                            errors.update(|m| {
                                m.remove(&rk);
                            });
                        })
                        .px(px(11.0))
                        .py(px(7.0))
                        .rounded(px(12.0))
                        .bg(if is_sel {
                            pal.soft_tint
                        } else {
                            theme.surface_subtle
                        })
                        .border(px(1.0))
                        .border_color(if is_sel {
                            pal.accent
                        } else {
                            theme.border_subtle
                        })
                        .cursor_pointer()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0));
                    if is_sel {
                        chip = chip.child(
                            svg(icons::check())
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(pal.accent),
                        );
                    }
                    choices = choices.child(
                        chip.child(
                            text(opt.title.clone())
                                .text_size(px(12.5))
                                .font_weight(if is_sel {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_sel { pal.accent } else { theme.fg }),
                        ),
                    );
                }
                choices.into_element()
            }));
        }
        ElicitationFieldKind::Boolean { .. } => {
            let default_bool = default_draft.boolean(&field.id);
            let rk_memo = req_key.clone();
            let fid_memo = field_id.clone();
            let bool_memo = computed(move || {
                drafts
                    .with(|m| m.get(&rk_memo).and_then(|d| d.boolean(&fid_memo)))
                    .or(default_bool)
            });
            col = col.child(dynamic(move || {
                let current = bool_memo.get();
                let rk_yes = req_key.clone();
                let rt_yes = req_template.clone();
                let fid_yes = field_id.clone();
                let rk_no = req_key.clone();
                let rt_no = req_template.clone();
                let fid_no = field_id.clone();

                let yes_selected = current == Some(true);
                let no_selected = current == Some(false);
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        button()
                            .on_press(move || {
                                drafts.update(|m| {
                                    let entry = m.entry(rk_yes.clone()).or_insert_with(|| {
                                        ElicitationFormDraft::from_request(&rt_yes)
                                    });
                                    entry.set_boolean(fid_yes.clone(), true);
                                });
                                errors.update(|m| {
                                    m.remove(&rk_yes);
                                });
                            })
                            .px(px(14.0))
                            .py(px(6.0))
                            .rounded_full()
                            .bg(if yes_selected {
                                pal.soft_tint
                            } else {
                                theme.surface_subtle
                            })
                            .border(px(1.0))
                            .border_color(if yes_selected {
                                pal.accent
                            } else {
                                theme.border_subtle
                            })
                            .cursor_pointer()
                            .child(
                                text(locale.tr("Yes", "是", "是"))
                                    .text_size(px(12.5))
                                    .font_weight(if yes_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if yes_selected { pal.accent } else { theme.fg }),
                            ),
                    )
                    .child(
                        button()
                            .on_press(move || {
                                drafts.update(|m| {
                                    let entry = m.entry(rk_no.clone()).or_insert_with(|| {
                                        ElicitationFormDraft::from_request(&rt_no)
                                    });
                                    entry.set_boolean(fid_no.clone(), false);
                                });
                                errors.update(|m| {
                                    m.remove(&rk_no);
                                });
                            })
                            .px(px(14.0))
                            .py(px(6.0))
                            .rounded_full()
                            .bg(if no_selected {
                                pal.soft_tint
                            } else {
                                theme.surface_subtle
                            })
                            .border(px(1.0))
                            .border_color(if no_selected {
                                pal.accent
                            } else {
                                theme.border_subtle
                            })
                            .cursor_pointer()
                            .child(
                                text(locale.tr("No", "否", "否"))
                                    .text_size(px(12.5))
                                    .font_weight(if no_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if no_selected { pal.accent } else { theme.fg }),
                            ),
                    )
                    .into_element()
            }));
        }
        ElicitationFieldKind::Text { .. }
        | ElicitationFieldKind::Number { .. }
        | ElicitationFieldKind::Integer { .. } => {
            let default_val = default_draft.text(&field.id).unwrap_or("").to_string();
            let placeholder = match &field.kind {
                ElicitationFieldKind::Integer {
                    minimum, maximum, ..
                } => match (minimum, maximum) {
                    (Some(lo), Some(hi)) => format!("{lo} – {hi}"),
                    _ => locale
                        .tr("Enter a whole number…", "输入整数…", "輸入整數…")
                        .to_string(),
                },
                ElicitationFieldKind::Number {
                    minimum, maximum, ..
                } => match (minimum, maximum) {
                    (Some(lo), Some(hi)) => format!("{lo} – {hi}"),
                    _ => locale
                        .tr("Enter a number…", "输入数字…", "輸入數字…")
                        .to_string(),
                },
                _ => locale
                    .tr("Type your answer…", "输入你的回答…", "輸入你的回答…")
                    .to_string(),
            };
            let rk_val = req_key.clone();
            let fid_val = field_id.clone();
            let rk = req_key.clone();
            let rt = req_template;
            let fid = field_id;
            col = col.child(
                view()
                    .w_full()
                    .px(px(11.0))
                    .py(px(7.0))
                    .rounded(px(11.0))
                    .bg(theme.input_bg)
                    .border(px(1.0))
                    .border_color(theme.composer_border)
                    .child(
                        input()
                            .w_full()
                            .value(move || {
                                drafts
                                    .with(|m| {
                                        m.get(&rk_val)
                                            .and_then(|d| d.text(&fid_val))
                                            .map(ToOwned::to_owned)
                                    })
                                    .unwrap_or_else(|| default_val.clone())
                            })
                            .placeholder(placeholder)
                            .placeholder_color(theme.fg_muted)
                            .caret_color(pal.accent)
                            .text_size(px(12.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| {
                                drafts.update(|m| {
                                    let entry = m
                                        .entry(rk.clone())
                                        .or_insert_with(|| ElicitationFormDraft::from_request(&rt));
                                    entry.set_text(fid.clone(), v.to_string());
                                });
                                errors.update(|m| {
                                    m.remove(&rk);
                                });
                            }),
                    ),
            );
        }
        ElicitationFieldKind::Unsupported { schema_type } => {
            col = col.child(
                text(locale.tr_fmt(
                    "Unsupported field type ({kind})",
                    "暂不支持的字段类型（{kind}）",
                    "暫不支援的欄位類型（{kind}）",
                    &[("kind", schema_type.clone())],
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            );
        }
    }

    col.into_element()
}

fn format_elicitation_receipt(
    request: &ElicitationRequest,
    resolution: Option<&ElicitationResolution>,
    action: ElicitationResolutionAction,
    locale: BotSpaceLocale,
) -> String {
    let title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(request.message.trim());
    if action != ElicitationResolutionAction::Accept {
        return if title.is_empty() {
            locale
                .tr("Skipped question", "已跳过确认", "已跳過確認")
                .to_string()
        } else {
            format!("{title} · {}", locale.tr("Skipped", "已跳过", "已跳過"))
        };
    }
    let Some(res) = resolution else {
        return if title.is_empty() {
            locale.tr("Answered", "已回复", "已回覆").to_string()
        } else {
            title.to_string()
        };
    };
    let parts: Vec<String> = res
        .answers
        .iter()
        .take(3)
        .map(|(k, v)| {
            let label = request
                .fields
                .iter()
                .find(|f| f.id == *k)
                .map(|f| f.title.as_str())
                .unwrap_or(k.as_str());
            let val_str = match v {
                ElicitationAnswerValue::String(s) => s.clone(),
                ElicitationAnswerValue::Integer(n) => n.to_string(),
                ElicitationAnswerValue::Number(s) => s.clone(),
                ElicitationAnswerValue::Boolean(b) => {
                    if *b {
                        locale.tr("Yes", "是", "是").to_string()
                    } else {
                        locale.tr("No", "否", "否").to_string()
                    }
                }
                ElicitationAnswerValue::StringArray(arr) => arr.join(", "),
            };
            format!("{label}: {val_str}")
        })
        .collect();
    if parts.is_empty() {
        title.to_string()
    } else if title.is_empty() {
        parts.join(" · ")
    } else {
        format!("{title} · {}", parts.join(" · "))
    }
}

/// Renders a native NSH Intelligent UI (`vibex_render_ui` / `vibex_render_html` /
/// `UiSurface`) card inside the Bot direct chat stream with humanized Bot styling.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_ui_surface_card(
    resolved: &ResolvedUiSurface,
    session_id: Option<VibexSessionId>,
    bot_id: BotId,
    pal: BotPalette,
    theme: SpaceTheme,
    appearance: &BotSpaceAppearance,
    locale: BotSpaceLocale,
    max_w: Length,
    bridge: Arc<BotSpaceBridge>,
    forms: Signal<HashMap<String, UiSurfaceFormState>>,
    reply_quote: Signal<Option<(String, String)>>,
    snapshot_state: Option<&BotUiSurfaceSnapshotState>,
    inline_state: Option<&BotUiSurfaceInlineState>,
    inline_canvas_capable: bool,
    is_canvas_active: bool,
) -> AnyElement {
    let surface = &resolved.payload;
    if matches!(surface.mode, UiSurfaceMode::Html | UiSurfaceMode::McpApp) {
        return render_bot_html_ui_surface_card(
            resolved,
            surface,
            session_id,
            bot_id,
            pal,
            theme,
            locale,
            max_w,
            bridge,
            reply_quote,
            snapshot_state,
            inline_state,
            inline_canvas_capable,
            is_canvas_active,
        );
    }
    let sid_key = surface.surface_id.as_str().to_string();
    let default_state = Arc::new(UiSurfaceFormState::from_spec(surface.spec.as_ref()));
    let is_settled = resolved.is_settled();
    let is_waiting_blocking = resolved.is_waiting() && resolved.is_blocking();

    let (badge_label, badge_bg, badge_fg) = match resolved.effective_status {
        UiSurfaceStatus::Waiting if resolved.is_blocking() => (
            locale.tr("Your choice", "等你确认", "等你確認"),
            pal.soft_tint,
            pal.accent,
        ),
        UiSurfaceStatus::Waiting | UiSurfaceStatus::Active => (
            locale.tr("Interactive", "交互卡片", "互動卡片"),
            theme.surface_subtle,
            theme.fg_secondary,
        ),
        UiSurfaceStatus::Streaming => (
            locale.tr("Updating…", "更新中…", "更新中…"),
            pal.soft_tint,
            pal.accent,
        ),
        UiSurfaceStatus::Settled => (
            locale.tr("Submitted", "已确认", "已確認"),
            with_alpha(theme.success, 0.14),
            theme.success,
        ),
        UiSurfaceStatus::Dismissed => (
            locale.tr("Dismissed", "已关闭", "已關閉"),
            theme.surface_subtle,
            theme.fg_muted,
        ),
        UiSurfaceStatus::Error => (
            locale.tr("Error", "出错", "出錯"),
            with_alpha(theme.danger, 0.14),
            theme.danger,
        ),
    };

    let surface_arc = Arc::new(surface.clone());
    let appearance_owned = appearance.clone();
    let summary_line_owned = resolved.summary_line();
    let render_expanded_card = move || -> AnyElement {
        let mut header_right = view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(badge_pill(badge_label, badge_bg, badge_fg));
        if is_settled {
            let sk_collapse = sid_key.clone();
            let spec_clone = surface_arc.spec.clone();
            header_right = header_right.child(
                button()
                    .on_press(move || {
                        forms.update(|m| {
                            let entry = m.entry(sk_collapse.clone()).or_insert_with(|| {
                                UiSurfaceFormState::from_spec(spec_clone.as_ref())
                            });
                            entry.expanded_after_settled = false;
                        });
                    })
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        svg(icons::chevron_up())
                            .size(px(12.0))
                            .text_color(theme.fg_muted),
                    ),
            );
        }

        let mut header_left = view().flex_1().min_w(px(0.0)).gap(px(2.0)).child(
            text(surface_arc.title.clone())
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );
        if let Some(sub) = surface_arc
            .subtitle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            header_left = header_left.child(
                text(sub.to_string())
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
            );
        }

        let border_col = if is_waiting_blocking {
            with_alpha(pal.accent, 0.36)
        } else {
            theme.border
        };

        let b_card_sel = bridge.clone();
        let card_sel_key = format!("form-card:{sid_key}");
        let mut card = view()
            .key(format!("bot-uisurf-card-{sid_key}"))
            .flex_shrink(1.0)
            .w_full()
            .min_w(px(0.0))
            .max_w(max_w)
            .p(px(16.0))
            .rounded(px(18.0))
            .bg(theme.surface_card)
            .border(px(1.0))
            .border_color(border_col)
            .gap(px(12.0))
            .selectable(true)
            .on_text_selection_change(move |ev: &TextSelectionEvent| {
                b_card_sel.set_active_bubble_selection(&card_sel_key, &ev.text);
            })
            .child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_start()
                    .justify_between()
                    .gap(px(10.0))
                    .child(header_left)
                    .child(header_right),
            );

        let read_only = is_settled || session_id.is_none();
        if let Some(spec) = &surface_arc.spec {
            let ctx = UiNodeRenderCtx {
                surface: Arc::clone(&surface_arc),
                spec: Arc::new(spec.clone()),
                default_state: Arc::clone(&default_state),
                session_id: session_id.clone(),
                bot_id: bot_id.clone(),
                pal,
                theme,
                appearance: appearance_owned.clone(),
                locale,
                read_only,
                bridge: bridge.clone(),
                forms,
                reply_quote,
            };
            card = card.child(render_ui_node(&spec.root, &ctx));
        } else if !surface_arc.fallback_markdown.trim().is_empty() {
            let normalized_fallback = vibex_ui::markdown::normalize_emphasized_autolinks(
                &surface_arc.fallback_markdown,
                false,
            );
            card = card.child(
                view().w_full().min_w(px(0.0)).child(
                    text_view()
                        .markdown(Some(SharedString::from(normalized_fallback)))
                        .options(MarkdownOptions::default())
                        .selectable(false)
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(13.0))
                        .text_color(theme.fg),
                ),
            );
        }

        {
            let sk_err = sid_key.clone();
            let submit_err_memo = computed(move || {
                forms.with(|m| m.get(&sk_err).and_then(|s| s.submit_error.clone()))
            });
            card = card.child(dynamic(move || {
                let Some(err_msg) = submit_err_memo.get() else {
                    return view().into_element();
                };
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(10.0))
                    .bg(with_alpha(theme.danger, 0.10))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::alert_triangle())
                            .size(px(12.0))
                            .text_color(theme.danger),
                    )
                    .child(
                        text(err_msg)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .text_color(theme.danger),
                    )
                    .into_element()
            }));
        }

        // Provide a gentle dismiss option on blocking cards so the user is never stuck.
        if is_waiting_blocking && let Some(sid) = session_id.clone() {
            let surf_clone = Arc::clone(&surface_arc);
            let bid_dismiss = bot_id.clone();
            let b_dismiss = bridge.clone();
            card = card.child(view().w_full().pt(px(2.0)).flex_row().justify_end().child(
                pill_button(
                    locale.tr("Maybe later", "先跳过", "先跳過"),
                    None,
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_muted,
                    Some(theme.border_subtle),
                    move || {
                        let req = UiSurfaceFormState::build_dismiss_request(
                            sid.clone(),
                            surf_clone.as_ref(),
                            Some("user_dismissed".to_string()),
                            None,
                        );
                        b_dismiss.send(BotSpaceCommand::DismissUiSurface {
                            bot_id: bid_dismiss.clone(),
                            request: req,
                        });
                    },
                ),
            ));
        }

        view()
            .w_full()
            .min_w(px(0.0))
            .pt(px(12.0))
            .flex_row()
            .justify_start()
            .child(card)
            .into_element()
    };

    if !is_settled {
        return render_expanded_card();
    }

    let sk_exp = surface.surface_id.as_str().to_string();
    let expanded_memo = computed(move || {
        forms.with(|m| {
            m.get(&sk_exp)
                .map(|s| s.expanded_after_settled)
                .unwrap_or(false)
        })
    });
    let sk_collapsed = surface.surface_id.as_str().to_string();
    let spec_collapsed = surface.spec.clone();
    let title_collapsed = surface.title.clone();
    dynamic(move || {
        if !expanded_memo.get() {
            let sk_toggle = sk_collapsed.clone();
            let spec_clone = spec_collapsed.clone();
            let display_line = if summary_line_owned.trim().is_empty() {
                title_collapsed.clone()
            } else {
                format!("{title_collapsed} · {summary_line_owned}")
            };
            return view()
                .key(format!("bot-uisurf-done-{sk_collapsed}"))
                .w_full()
                .min_w(px(0.0))
                .pt(px(10.0))
                .flex_row()
                .justify_start()
                .child(
                    button()
                        .on_press(move || {
                            forms.update(|m| {
                                let entry = m.entry(sk_toggle.clone()).or_insert_with(|| {
                                    UiSurfaceFormState::from_spec(spec_clone.as_ref())
                                });
                                entry.expanded_after_settled = true;
                            });
                        })
                        .flex_shrink(1.0)
                        .w_full()
                        .min_w(px(0.0))
                        .max_w(max_w)
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(16.0))
                        .bg(theme.surface_subtle)
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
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
                                    svg(icons::check())
                                        .size(px(13.0))
                                        .flex_shrink_0()
                                        .text_color(badge_fg),
                                )
                                .child(
                                    text(display_line)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(12.5))
                                        .text_color(theme.fg_secondary)
                                        .truncate(),
                                ),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(badge_pill(badge_label, badge_bg, badge_fg))
                                .child(
                                    svg(icons::chevron_down())
                                        .size(px(12.0))
                                        .text_color(theme.fg_muted),
                                ),
                        ),
                )
                .into_element();
        }
        render_expanded_card()
    })
    .into_element()
}

fn canvas_thumbnail_height_px(
    width: Option<u32>,
    height: Option<u32>,
    preferred_height_px: Option<u32>,
) -> f32 {
    if let (Some(w), Some(h)) = (width, height)
        && w > 0
        && h > 0
    {
        let ratio = (h as f32) / (w as f32);
        return (560.0 * ratio).clamp(180.0, 340.0);
    }
    preferred_height_px
        .map(|h| (h as f32).clamp(180.0, 340.0))
        .unwrap_or(240.0)
}

/// Renders a Tier-2 Agent Canvas (`UiSurfaceMode::Html`) or MCP App
/// (`UiSurfaceMode::McpApp`) card inside the Bot direct chat stream:
/// - Frames the artifact inside a concentric bezel (`16px` outer / `10px` inner)
///   with a calm two-line identity header and a recessed optical preview stage;
/// - Embeds the live interactive GPUI `BrowserSurface` inline via the
///   registered native component [`BOT_HTML_CANVAS_COMPONENT`] when active;
/// - Displays a full-bleed PNG snapshot preview with a bottom depth vignette and
///   floating launch cue when parked, tucking secondary utilities behind a quiet
///   `⋯` overflow drawer.
#[allow(clippy::too_many_arguments)]
fn render_bot_html_ui_surface_card(
    resolved: &ResolvedUiSurface,
    surface: &UiSurfacePayload,
    session_id: Option<VibexSessionId>,
    bot_id: BotId,
    pal: BotPalette,
    theme: SpaceTheme,
    locale: BotSpaceLocale,
    max_w: Length,
    bridge: Arc<BotSpaceBridge>,
    reply_quote: Signal<Option<(String, String)>>,
    snapshot_state: Option<&BotUiSurfaceSnapshotState>,
    inline_state: Option<&BotUiSurfaceInlineState>,
    inline_canvas_capable: bool,
    is_canvas_active: bool,
) -> AnyElement {
    let sid_key = surface.surface_id.as_str().to_string();
    let is_mcp_app = surface.mode == UiSurfaceMode::McpApp;

    let origin_label = if !surface.origin_label.trim().is_empty() {
        surface.origin_label.trim().to_string()
    } else if is_mcp_app {
        locale.tr("MCP App", "MCP 应用", "MCP 應用").to_string()
    } else {
        locale
            .tr("Agent Canvas", "Agent 画布", "Agent 畫布")
            .to_string()
    };
    let origin_fg = if is_mcp_app {
        theme.primary
    } else {
        pal.accent
    };

    let summary_excerpt: String = surface
        .fallback_markdown
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join("\n");

    let quote_excerpt = if !summary_excerpt.is_empty() {
        summary_excerpt
            .lines()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ")
    } else if let Some(sub) = surface
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sub.to_string()
    } else {
        surface.title.clone()
    };

    let has_ready_snapshot = matches!(
        snapshot_state,
        Some(BotUiSurfaceSnapshotState::Ready { .. })
    );
    let can_export_png = has_ready_snapshot
        || surface
            .html_meta
            .as_ref()
            .and_then(|meta| meta.snapshot_artifact_id.as_ref())
            .is_some();

    let is_inline_live =
        !is_canvas_active && matches!(inline_state, Some(BotUiSurfaceInlineState::Live { .. }));
    let is_inline_loading =
        !is_canvas_active && matches!(inline_state, Some(BotUiSurfaceInlineState::Loading { .. }));
    let expect_inline_canvas = is_inline_live || is_inline_loading;
    let show_activate_button = !is_canvas_active && !expect_inline_canvas && inline_canvas_capable;

    let mut title_row = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(surface.title.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if surface.pinned {
        title_row = title_row.child(
            svg(icons::star(true))
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(theme.warning),
        );
    }

    let mut meta_row = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            svg(if is_mcp_app {
                icons::sparkles()
            } else {
                icons::layers()
            })
            .size(px(11.5))
            .flex_shrink_0()
            .text_color(with_alpha(origin_fg, 0.88)),
        )
        .child(
            text(origin_label)
                .flex_shrink_0()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        )
        .child(
            text("·")
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(with_alpha(theme.fg_muted, 0.55)),
        )
        .child(
            text(format!("v{}", surface.revision))
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );

    match resolved.effective_status {
        UiSurfaceStatus::Streaming => {
            meta_row = meta_row
                .child(
                    text("·")
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(with_alpha(theme.fg_muted, 0.55)),
                )
                .child(
                    text(locale.tr("Updating", "更新中", "更新中"))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(pal.accent),
                );
        }
        UiSurfaceStatus::Error => {
            meta_row = meta_row
                .child(
                    text("·")
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(with_alpha(theme.fg_muted, 0.55)),
                )
                .child(
                    text(locale.tr("Error", "出错", "出錯"))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger),
                );
        }
        _ if is_canvas_active => {
            meta_row = meta_row
                .child(
                    text("·")
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(with_alpha(theme.fg_muted, 0.55)),
                )
                .child(
                    text(locale.tr("Side canvas", "右侧展开中", "右側展開中"))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success),
                );
        }
        _ if is_inline_live => {
            meta_row = meta_row
                .child(
                    text("·")
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(with_alpha(theme.fg_muted, 0.55)),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded_full()
                        .bg(theme.success),
                )
                .child(
                    text(locale.tr("Live", "实时交互", "即時互動"))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success),
                );
        }
        _ if is_inline_loading => {
            meta_row = meta_row
                .child(
                    text("·")
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(with_alpha(theme.fg_muted, 0.55)),
                )
                .child(
                    text(locale.tr("Loading", "加载中", "載入中"))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(pal.accent),
                );
        }
        _ => {}
    }

    if let Some(sub) = surface
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        meta_row = meta_row
            .child(
                text("·")
                    .flex_shrink_0()
                    .text_size(px(11.5))
                    .text_color(with_alpha(theme.fg_muted, 0.55)),
            )
            .child(
                text(sub.to_string())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.5))
                    .text_color(with_alpha(theme.fg_muted, 0.88))
                    .truncate(),
            );
    }

    let header_left = view()
        .flex_1()
        .min_w(px(0.0))
        .gap(px(3.0))
        .child(title_row)
        .child(meta_row);

    let more_open = signal(false);

    let mut header_actions = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(4.0));

    if let Some(sid) = session_id.clone() {
        let b_open = bridge.clone();
        let bid_open = bot_id.clone();
        let surf_open = surface.clone();
        let open_label = if is_canvas_active {
            locale.tr("Return to chat", "收回会话", "收回對話")
        } else {
            locale.tr("Side canvas", "右侧展开", "右側展開")
        };
        if is_canvas_active {
            header_actions = header_actions.child(
                button()
                    .on_press(move || {
                        b_open.send(BotSpaceCommand::CloseUiSurfaceCanvas);
                    })
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(26.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(pal.soft_tint)
                    .border(px(1.0))
                    .border_color(with_alpha(pal.accent, 0.36))
                    .cursor_pointer()
                    .hover(move |s| s.bg(with_alpha(pal.accent, 0.22)))
                    .active(|s| s.scale(0.97))
                    .child(
                        svg(icons::panel_right())
                            .size(px(12.0))
                            .text_color(pal.accent),
                    )
                    .child(
                        text(open_label)
                            .selectable(false)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(pal.accent),
                    ),
            );
        } else {
            header_actions = header_actions.child(icon_btn(
                icons::panel_right(),
                26.0,
                13.5,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || {
                    b_open.send(BotSpaceCommand::OpenUiSurfaceCanvas {
                        bot_id: bid_open.clone(),
                        session_id: sid.clone(),
                        surface: surf_open.clone(),
                    });
                },
            ));
        }
    }

    {
        header_actions = header_actions.child(icon_btn(
            icons::more_horizontal(),
            26.0,
            14.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || {
                more_open.update(|open| *open = !*open);
            },
        ));
    }

    let border_col = if is_canvas_active {
        with_alpha(pal.accent, 0.42)
    } else {
        theme.border
    };

    let b_card_sel = bridge.clone();
    let card_sel_key = format!("form-html-card:{sid_key}");
    let mut card = view()
        .key(format!("bot-uisurf-card-{sid_key}"))
        .flex_shrink(1.0)
        .w_full()
        .min_w(px(0.0))
        .max_w(max_w)
        .p(px(6.0))
        .rounded(px(16.0))
        .bg(theme.surface_card)
        .border(px(1.0))
        .border_color(border_col)
        .gap(px(4.0))
        .selectable(true)
        .on_text_selection_change(move |ev: &TextSelectionEvent| {
            b_card_sel.set_active_bubble_selection(&card_sel_key, &ev.text);
        })
        .child(
            view()
                .w_full()
                .min_w(px(0.0))
                .px(px(10.0))
                .pt(px(6.0))
                .pb(px(4.0))
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(10.0))
                .child(header_left)
                .child(header_actions),
        );

    let preferred_h = surface
        .html_meta
        .as_ref()
        .and_then(|m| m.preferred_height_px);
    let snap_meta_w = surface.html_meta.as_ref().and_then(|m| m.snapshot_width);
    let snap_meta_h = surface.html_meta.as_ref().and_then(|m| m.snapshot_height);

    let preview_body: AnyElement = if let Some(BotUiSurfaceInlineState::Live { height_px }) =
        (!is_canvas_active).then_some(inline_state).flatten()
    {
        let canvas_h = height_px.clamp(240.0, 960.0);
        view()
            .w_full()
            .min_w(px(0.0))
            .h(px(canvas_h))
            .overflow_hidden()
            .rounded(px(10.0))
            .border(px(1.0))
            .border_color(theme.border_subtle)
            .bg(theme.canvas_bg)
            .child(
                nsh_core::element::native(BOT_HTML_CANVAS_COMPONENT)
                    .key(format!("bot-html-canvas-native-{sid_key}"))
                    .prop("surface_id", serde_json::Value::String(sid_key.clone()))
                    .w_full()
                    .h(px(canvas_h)),
            )
            .into_element()
    } else if let Some(BotUiSurfaceInlineState::Loading { height_px }) =
        (!is_canvas_active).then_some(inline_state).flatten()
    {
        if let Some(BotUiSurfaceSnapshotState::Ready {
            path,
            width,
            height,
        }) = snapshot_state
        {
            let thumb_h = canvas_thumbnail_height_px(
                (*width).or(snap_meta_w),
                (*height).or(snap_meta_h),
                preferred_h,
            );
            view()
                .w_full()
                .min_w(px(0.0))
                .h(px(thumb_h))
                .overflow_hidden()
                .rounded(px(10.0))
                .border(px(1.0))
                .border_color(theme.border_subtle)
                .bg(theme.canvas_bg)
                .child(
                    image(ImageSrc::from(path.clone()))
                        .w_full()
                        .h(px(thumb_h))
                        .object_fit(ResizeMode::Cover),
                )
                .into_element()
        } else {
            let load_h = height_px.clamp(180.0, 320.0);
            view()
                .w_full()
                .h(px(load_h))
                .rounded(px(10.0))
                .border(px(1.0))
                .border_color(theme.border_subtle)
                .bg(theme.surface_subtle)
                .items_center()
                .justify_center()
                .child(
                    text(locale.tr(
                        "Loading live canvas",
                        "正在加载交互画布",
                        "正在載入互動畫布",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element()
        }
    } else {
        match snapshot_state {
            Some(BotUiSurfaceSnapshotState::Ready {
                path,
                width,
                height,
            }) => {
                let thumb_h = canvas_thumbnail_height_px(
                    (*width).or(snap_meta_w),
                    (*height).or(snap_meta_h),
                    preferred_h,
                );
                let scrim_end = with_alpha(theme.canvas_bg, if theme.dark { 0.62 } else { 0.42 });
                let scrim_start = with_alpha(theme.canvas_bg, 0.0);
                let cue_label = if is_canvas_active {
                    locale.tr("Return to chat", "收回会话", "收回對話")
                } else if show_activate_button {
                    locale.tr("Interact", "交互预览", "互動預覽")
                } else {
                    locale.tr("Open canvas", "打开画布", "開啟畫布")
                };
                let cue_bg = with_alpha(theme.surface_card, if theme.dark { 0.90 } else { 0.95 });
                let stage_content = view()
                    .relative()
                    .w_full()
                    .h(px(thumb_h))
                    .overflow_hidden()
                    .child(
                        image(ImageSrc::from(path.clone()))
                            .w_full()
                            .h(px(thumb_h))
                            .object_fit(ResizeMode::Cover),
                    )
                    .child(
                        view()
                            .absolute()
                            .left(px(0.0))
                            .right(px(0.0))
                            .bottom(px(0.0))
                            .h(px(52.0))
                            .bg_linear_to_b()
                            .gradient_from(scrim_start)
                            .gradient_to(scrim_end)
                            .pointer_events(PointerEvents::None),
                    )
                    .child(
                        view()
                            .absolute()
                            .right(px(10.0))
                            .bottom(px(10.0))
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded_full()
                            .bg(cue_bg)
                            .border(px(1.0))
                            .border_color(theme.border)
                            .pointer_events(PointerEvents::None)
                            .child(
                                svg(if show_activate_button {
                                    icons::play()
                                } else {
                                    icons::panel_right()
                                })
                                .size(px(10.5))
                                .text_color(pal.accent),
                            )
                            .child(
                                text(cue_label)
                                    .selectable(false)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            ),
                    );
                if let Some(sid) = session_id.clone() {
                    let b_thumb = bridge.clone();
                    let bid_thumb = bot_id.clone();
                    let surf_thumb = surface.clone();
                    let hover_border = with_alpha(pal.accent, 0.55);
                    button()
                        .on_press(move || {
                            if is_canvas_active {
                                b_thumb.send(BotSpaceCommand::CloseUiSurfaceCanvas);
                            } else if inline_canvas_capable {
                                b_thumb.send(BotSpaceCommand::ActivateInlineUiSurface {
                                    bot_id: bid_thumb.clone(),
                                    session_id: sid.clone(),
                                    surface: surf_thumb.clone(),
                                });
                            } else {
                                b_thumb.send(BotSpaceCommand::OpenUiSurfaceCanvas {
                                    bot_id: bid_thumb.clone(),
                                    session_id: sid.clone(),
                                    surface: surf_thumb.clone(),
                                });
                            }
                        })
                        .w_full()
                        .min_w(px(0.0))
                        .h(px(thumb_h))
                        .overflow_hidden()
                        .rounded(px(10.0))
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .bg(theme.canvas_bg)
                        .cursor_pointer()
                        .hover(move |s| s.border_color(hover_border))
                        .child(stage_content)
                        .into_element()
                } else {
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .h(px(thumb_h))
                        .overflow_hidden()
                        .rounded(px(10.0))
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .bg(theme.canvas_bg)
                        .child(stage_content)
                        .into_element()
                }
            }
            Some(BotUiSurfaceSnapshotState::Loading) => {
                let loading_label = locale.tr(
                    "Loading canvas preview",
                    "正在加载画布预览",
                    "正在載入畫布預覽",
                );
                if let Some(sid) = session_id.clone() {
                    let b_load = bridge.clone();
                    let bid_load = bot_id.clone();
                    let surf_load = surface.clone();
                    button()
                        .on_press(move || {
                            if inline_canvas_capable {
                                b_load.send(BotSpaceCommand::ActivateInlineUiSurface {
                                    bot_id: bid_load.clone(),
                                    session_id: sid.clone(),
                                    surface: surf_load.clone(),
                                });
                            } else {
                                b_load.send(BotSpaceCommand::OpenUiSurfaceCanvas {
                                    bot_id: bid_load.clone(),
                                    session_id: sid.clone(),
                                    surface: surf_load.clone(),
                                });
                            }
                        })
                        .w_full()
                        .h(px(160.0))
                        .rounded(px(10.0))
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .bg(theme.surface_subtle)
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text(loading_label)
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted),
                        )
                        .into_element()
                } else {
                    view()
                        .w_full()
                        .h(px(160.0))
                        .rounded(px(10.0))
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .bg(theme.surface_subtle)
                        .items_center()
                        .justify_center()
                        .child(
                            text(loading_label)
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted),
                        )
                        .into_element()
                }
            }
            None | Some(BotUiSurfaceSnapshotState::Failed) => {
                let prompt_label = if is_canvas_active {
                    locale.tr(
                        "Live interactive canvas is open in the side canvas panel",
                        "实时交互画布已在右侧画布面板中打开",
                        "即時互動畫布已在右側畫布面板中開啟",
                    )
                } else if inline_canvas_capable {
                    locale.tr(
                        "Click to load the live interactive canvas",
                        "点击在会话中加载实时交互画布",
                        "點擊在對話中載入即時互動畫布",
                    )
                } else {
                    locale.tr(
                        "Click to open the live interactive canvas",
                        "点击在右侧画布面板打开实时交互画布",
                        "點擊在右側畫布面板開啟即時互動畫布",
                    )
                };
                let mut fallback_body = view().w_full().min_w(px(0.0)).gap(px(8.0));
                if !summary_excerpt.is_empty() {
                    let normalized_summary =
                        vibex_ui::markdown::normalize_emphasized_autolinks(&summary_excerpt, false);
                    fallback_body = fallback_body.child(
                        view().w_full().min_w(px(0.0)).child(
                            text_view()
                                .markdown(Some(SharedString::from(normalized_summary)))
                                .options(MarkdownOptions::default())
                                .selectable(false)
                                .w_full()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted),
                        ),
                    );
                }
                fallback_body = fallback_body.child(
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
                                    svg(icons::play())
                                        .size(px(12.0))
                                        .flex_shrink_0()
                                        .text_color(origin_fg),
                                )
                                .child(
                                    text(prompt_label)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .whitespace_normal()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_secondary),
                                ),
                        )
                        .child(
                            svg(icons::chevron_right())
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(theme.fg_muted),
                        ),
                );

                if let Some(sid) = session_id.clone() {
                    let b_launch = bridge.clone();
                    let bid_launch = bot_id.clone();
                    let surf_launch = surface.clone();
                    button()
                        .on_press(move || {
                            if is_canvas_active {
                                b_launch.send(BotSpaceCommand::CloseUiSurfaceCanvas);
                            } else if inline_canvas_capable {
                                b_launch.send(BotSpaceCommand::ActivateInlineUiSurface {
                                    bot_id: bid_launch.clone(),
                                    session_id: sid.clone(),
                                    surface: surf_launch.clone(),
                                });
                            } else {
                                b_launch.send(BotSpaceCommand::OpenUiSurfaceCanvas {
                                    bot_id: bid_launch.clone(),
                                    session_id: sid.clone(),
                                    surface: surf_launch.clone(),
                                });
                            }
                        })
                        .w_full()
                        .min_w(px(0.0))
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .bg(theme.surface_subtle)
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(fallback_body)
                        .into_element()
                } else {
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .border(px(1.0))
                        .border_color(theme.border_subtle)
                        .bg(theme.surface_subtle)
                        .child(fallback_body)
                        .into_element()
                }
            }
        }
    };
    card = card.child(preview_body);

    if let Some(BotUiSurfaceInlineState::Failed { message }) =
        (!is_canvas_active).then_some(inline_state).flatten()
        && !message.trim().is_empty()
    {
        card = card.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .bg(with_alpha(theme.danger, 0.08))
                .border(px(1.0))
                .border_color(with_alpha(theme.danger, 0.24))
                .child(
                    text(message.clone())
                        .w_full()
                        .whitespace_normal()
                        .text_size(px(11.5))
                        .text_color(theme.danger),
                ),
        );
    }

    let sandbox_caption = if is_mcp_app {
        locale.tr(
            "MCP App · Sandboxed Bridge",
            "MCP App · 沙箱桥接",
            "MCP App · 沙箱橋接",
        )
    } else {
        locale.tr(
            "Sandboxed HTML · Offline CSP",
            "沙箱 HTML · 离线安全策略",
            "沙箱 HTML · 離線安全策略",
        )
    };

    let drawer_surface = surface.clone();
    let drawer_title = surface.title.clone();
    let drawer_quote_body = quote_excerpt;
    let drawer_pinned = surface.pinned;
    let drawer_session_id = session_id;
    let drawer_bot_id = bot_id;
    let drawer_bridge = bridge;
    card = card.child(dynamic(move || {
        if !more_open.get() {
            return view().h(px(0.0)).into_element();
        }
        let mut actions = view()
            .flex_shrink_0()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));

        if let Some(sid) = drawer_session_id.clone() {
            let b_pin = drawer_bridge.clone();
            let bid_pin = drawer_bot_id.clone();
            let surf_pin = drawer_surface.clone();
            let next_pinned = !drawer_pinned;
            actions = actions.child(compact_canvas_action_btn(
                if drawer_pinned {
                    locale.tr("Unpin", "取消置顶", "取消釘選")
                } else {
                    locale.tr("Pin to Top", "置顶", "釘選")
                },
                icons::star(drawer_pinned),
                theme,
                move || {
                    b_pin.send(BotSpaceCommand::ToggleUiSurfacePin {
                        bot_id: bid_pin.clone(),
                        session_id: sid.clone(),
                        surface: surf_pin.clone(),
                        pinned: next_pinned,
                    });
                },
            ));
        }

        {
            let quote_title = drawer_title.clone();
            let quote_body = drawer_quote_body.clone();
            let rq = reply_quote;
            actions = actions.child(compact_canvas_action_btn(
                locale.tr("Quote", "引用", "引用"),
                icons::reply(),
                theme,
                move || {
                    rq.set(Some((quote_title.clone(), quote_body.clone())));
                },
            ));
        }

        if let Some(sid) = drawer_session_id.clone() {
            {
                let b_copy = drawer_bridge.clone();
                let bid_copy = drawer_bot_id.clone();
                let sid_copy = sid.clone();
                let surf_copy = drawer_surface.clone();
                actions = actions.child(compact_canvas_action_btn(
                    locale.tr("Copy HTML", "复制源码", "複製原始碼"),
                    icons::copy(),
                    theme,
                    move || {
                        b_copy.send(BotSpaceCommand::CopyUiSurfaceHtml {
                            bot_id: bid_copy.clone(),
                            session_id: sid_copy.clone(),
                            surface: surf_copy.clone(),
                        });
                    },
                ));
            }

            if can_export_png {
                let b_png = drawer_bridge.clone();
                let bid_png = drawer_bot_id.clone();
                let sid_png = sid.clone();
                let surf_png = drawer_surface.clone();
                actions = actions.child(compact_canvas_action_btn(
                    locale.tr("Export PNG", "导出 PNG", "匯出 PNG"),
                    icons::download_import(),
                    theme,
                    move || {
                        b_png.send(BotSpaceCommand::ExportUiSurfacePng {
                            bot_id: bid_png.clone(),
                            session_id: sid_png.clone(),
                            surface: surf_png.clone(),
                        });
                    },
                ));
            }

            {
                let b_ext = drawer_bridge.clone();
                let bid_ext = drawer_bot_id.clone();
                let sid_ext = sid;
                let surf_ext = drawer_surface.clone();
                actions = actions.child(compact_canvas_action_btn(
                    locale.tr("Open External", "外部打开", "外部開啟"),
                    icons::globe(),
                    theme,
                    move || {
                        b_ext.send(BotSpaceCommand::OpenUiSurfaceExternal {
                            bot_id: bid_ext.clone(),
                            session_id: sid_ext.clone(),
                            surface: surf_ext.clone(),
                        });
                    },
                ));
            }
        }

        view()
            .w_full()
            .min_w(px(0.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(10.0))
            .bg(theme.surface_subtle)
            .border(px(1.0))
            .border_color(theme.border_subtle)
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                text(sandbox_caption)
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            )
            .child(actions)
            .into_element()
    }));

    view()
        .w_full()
        .min_w(px(0.0))
        .pt(px(12.0))
        .flex_row()
        .justify_start()
        .child(card)
        .into_element()
}

fn compact_canvas_action_btn(
    label: &'static str,
    icon: ImageSrc,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .h(px(24.0))
        .px(px(8.0))
        .rounded_full()
        .bg(theme.surface_subtle)
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .cursor_pointer()
        .hover(move |s| s.bg(theme.surface_hover))
        .active(|s| s.scale(0.97))
        .child(svg(icon).size(px(11.0)).text_color(theme.fg_secondary))
        .child(
            text(label)
                .selectable(false)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
}

#[derive(Clone)]
struct UiNodeRenderCtx {
    surface: Arc<vibex_core::UiSurfacePayload>,
    spec: Arc<vibex_core::UiSpecDocument>,
    default_state: Arc<UiSurfaceFormState>,
    session_id: Option<VibexSessionId>,
    bot_id: BotId,
    pal: BotPalette,
    theme: SpaceTheme,
    appearance: BotSpaceAppearance,
    locale: BotSpaceLocale,
    read_only: bool,
    bridge: Arc<BotSpaceBridge>,
    forms: Signal<HashMap<String, UiSurfaceFormState>>,
    reply_quote: Signal<Option<(String, String)>>,
}

fn gap_px(gap: UiGap) -> Points {
    match gap {
        UiGap::Xs => px(4.0),
        UiGap::Sm => px(8.0),
        UiGap::Md => px(12.0),
        UiGap::Lg => px(16.0),
    }
}

fn tone_color(tone: UiSemanticTone, pal: BotPalette, theme: SpaceTheme) -> Hsla {
    match tone {
        UiSemanticTone::Neutral => theme.fg_secondary,
        UiSemanticTone::Accent => pal.accent,
        UiSemanticTone::Success => theme.success,
        UiSemanticTone::Warning => theme.warning,
        UiSemanticTone::Danger => theme.danger,
    }
}

fn render_ui_node(node: &UiNode, ctx: &UiNodeRenderCtx) -> AnyElement {
    let sid_key = ctx.surface.surface_id.as_str().to_string();
    let spec_clone = Arc::clone(&ctx.spec);
    let theme = ctx.theme;
    let pal = ctx.pal;

    match &node.kind {
        UiNodeKind::Stack {
            direction,
            gap,
            children,
        } => {
            let mut container = view().w_full().min_w(px(0.0)).gap(gap_px(*gap));
            if matches!(direction, UiStackDirection::Horizontal) {
                container = container.flex_row().flex_wrap().items_center();
            }
            for child in children {
                container = container.child(render_ui_node(child, ctx));
            }
            container.into_element()
        }
        UiNodeKind::Grid {
            columns,
            gap,
            children,
        } => {
            let cols = (*columns).clamp(1, 4) as usize;
            let mut rows = view().w_full().min_w(px(0.0)).gap(gap_px(*gap));
            for chunk in children.chunks(cols) {
                let mut row = view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_stretch()
                    .gap(gap_px(*gap));
                for child in chunk {
                    row = row.child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(render_ui_node(child, ctx)),
                    );
                }
                rows = rows.child(row);
            }
            rows.into_element()
        }
        UiNodeKind::Section {
            title,
            subtitle,
            children,
        } => {
            let mut sec = view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .p(px(12.0))
                .rounded(px(14.0))
                .bg(theme.surface_subtle)
                .gap(px(8.0))
                .child(
                    text(title.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                );
            if let Some(sub) = subtitle.as_deref().filter(|s| !s.trim().is_empty()) {
                sec = sec.child(
                    text(sub.to_string())
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                );
            }
            for child in children {
                sec = sec.child(render_ui_node(child, ctx));
            }
            sec.into_element()
        }
        UiNodeKind::Tabs { default_tab, tabs } => {
            let sk_memo = sid_key.clone();
            let nid_memo = node.id.clone();
            let default_tab_memo = default_tab.clone();
            let tabs_memo = tabs.clone();
            let default_state_memo = Arc::clone(&ctx.default_state);
            let forms = ctx.forms;
            let active_tab_memo = computed(move || {
                forms
                    .with(|m| {
                        m.get(&sk_memo).map(|s| {
                            s.active_tab(&nid_memo, default_tab_memo.as_deref(), &tabs_memo)
                                .to_string()
                        })
                    })
                    .unwrap_or_else(|| {
                        default_state_memo
                            .active_tab(&nid_memo, default_tab_memo.as_deref(), &tabs_memo)
                            .to_string()
                    })
            });
            let tabs_owned = tabs.clone();
            let node_id_owned = node.id.clone();
            let ctx_owned = ctx.clone();
            dynamic(move || {
                let active_id = active_tab_memo.get();
                let mut bar = view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(4.0))
                    .p(px(3.0))
                    .rounded(px(11.0))
                    .bg(theme.pill_track);
                for tab in &tabs_owned {
                    let is_active = tab.id == active_id;
                    let sk = sid_key.clone();
                    let sp = Arc::clone(&spec_clone);
                    let nid = node_id_owned.clone();
                    let tid = tab.id.clone();
                    bar = bar.child(
                        button()
                            .on_press(move || {
                                forms.update(|m| {
                                    let entry = m.entry(sk.clone()).or_insert_with(|| {
                                        UiSurfaceFormState::from_spec(Some(sp.as_ref()))
                                    });
                                    entry.set_active_tab(nid.clone(), tid.clone());
                                });
                            })
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(8.0))
                            .bg(if is_active {
                                theme.surface_card
                            } else {
                                with_alpha(theme.surface_card, 0.0)
                            })
                            .cursor_pointer()
                            .child(
                                text(tab.label.clone())
                                    .text_size(px(12.0))
                                    .font_weight(if is_active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if is_active { theme.fg } else { theme.fg_muted }),
                            ),
                    );
                }
                let mut out = view().w_full().min_w(px(0.0)).gap(px(10.0)).child(bar);
                if let Some(tab) = tabs_owned
                    .iter()
                    .find(|t| t.id == active_id)
                    .or_else(|| tabs_owned.first())
                {
                    for child in &tab.children {
                        out = out.child(render_ui_node(child, &ctx_owned));
                    }
                }
                out.into_element()
            })
            .into_element()
        }
        UiNodeKind::Divider => view()
            .w_full()
            .h(px(1.0))
            .bg(theme.border_subtle)
            .into_element(),
        UiNodeKind::Text {
            text: body,
            tone,
            emphasis,
            monospace,
        } => {
            let mut t = text(body.clone())
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(13.0))
                .line_height(px(19.0))
                .text_color(if matches!(tone, UiSemanticTone::Neutral) {
                    if *emphasis {
                        theme.fg
                    } else {
                        theme.fg_secondary
                    }
                } else {
                    tone_color(*tone, pal, theme)
                });
            if *emphasis {
                t = t.font_weight(FontWeight::SEMIBOLD);
            }
            if *monospace {
                t = t.font_family(SharedString::from(
                    ctx.appearance.code_font_family_or_default().to_string(),
                ));
            }
            t.into_element()
        }
        UiNodeKind::Metric {
            label,
            value,
            delta,
            tone,
        } => {
            let col = tone_color(*tone, pal, theme);
            let mut tile = view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .gap(px(3.0))
                .child(
                    text(label.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(value.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(18.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(if matches!(tone, UiSemanticTone::Neutral) {
                            theme.fg
                        } else {
                            col
                        }),
                );
            if let Some(d) = delta.as_deref().filter(|s| !s.trim().is_empty()) {
                tile = tile.child(
                    text(d.to_string())
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(11.0))
                        .text_color(col),
                );
            }
            tile.into_element()
        }
        UiNodeKind::Badge { label, tone } => {
            let col = tone_color(*tone, pal, theme);
            badge_pill(label.clone(), with_alpha(col, 0.14), col).into_element()
        }
        UiNodeKind::Kv { items } => {
            let mut col = view().w_full().min_w(px(0.0)).gap(px(6.0));
            for item in items {
                let val_color = item
                    .tone
                    .map(|t| tone_color(t, pal, theme))
                    .unwrap_or(theme.fg);
                let long_value = display_text_width(&item.value) > 40 || item.value.contains('\n');
                let mut val_text = text(item.value.clone())
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(12.5))
                    .line_height(px(17.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(val_color);
                if !long_value {
                    val_text = val_text.text_right();
                }
                col = col.child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_start()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            text(item.key.clone())
                                .flex_shrink_0()
                                .max_w(percentage(0.42))
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .text_size(px(12.0))
                                .line_height(px(17.5))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .child(val_text),
                        ),
                );
            }
            col.into_element()
        }
        UiNodeKind::Table { columns, rows } => {
            let sk_memo = sid_key.clone();
            let nid_memo = node.id.clone();
            let forms = ctx.forms;
            let selected_row_memo = computed(move || {
                forms.with(|m| {
                    m.get(&sk_memo)
                        .and_then(|s| s.selected_table_row(&nid_memo))
                })
            });
            let col_weights = compute_table_column_weights(columns, rows);
            let columns_owned = columns.clone();
            let rows_owned = rows.clone();
            let node_id_owned = node.id.clone();
            let surface_title = ctx.surface.title.clone();
            let reply_quote = ctx.reply_quote;
            let bridge = ctx.bridge.clone();
            let locale = ctx.locale;
            dynamic(move || {
                let selected_row = selected_row_memo.get();
                let mut tbl = view()
                    .w_full()
                    .min_w(px(0.0))
                    .rounded(px(12.0))
                    .border(px(1.0))
                    .border_color(theme.border_subtle)
                    .overflow_hidden();

                // Header row: proportional column weights, wrapped labels, leading spacer for chevron.
                let mut head = view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_start()
                    .px(px(10.0))
                    .py(px(7.0))
                    .bg(theme.surface_subtle)
                    .gap(px(8.0))
                    .child(view().w(px(14.0)).flex_shrink_0());
                for (col_idx, col) in columns_owned.iter().enumerate() {
                    let weight = col_weights.get(col_idx).copied().unwrap_or(1.0);
                    head = head.child(
                        view()
                            .flex_grow(weight.max(0.25))
                            .flex_shrink(1.0)
                            .basis(px(0.0))
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(
                                text(col.label.clone())
                                    .w_full()
                                    .min_w(px(0.0))
                                    .whitespace_normal()
                                    .text_size(px(11.5))
                                    .line_height(px(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg_secondary),
                            ),
                    );
                }
                tbl = tbl.child(head);

                // Body rows: full multi-line wrapped cells + click to expand inline detail drawer.
                for (r_idx, row_cells) in rows_owned.iter().enumerate() {
                    let is_expanded = selected_row == Some(r_idx);
                    let sk_row = sid_key.clone();
                    let sp_row = Arc::clone(&spec_clone);
                    let nid_row = node_id_owned.clone();
                    let forms_row = forms;
                    let row_bg = if is_expanded {
                        pal.soft_tint
                    } else if r_idx % 2 == 1 {
                        with_alpha(theme.surface_subtle, 0.45)
                    } else {
                        with_alpha(theme.surface_card, 0.0)
                    };
                    let hover_bg = if is_expanded {
                        pal.soft_tint
                    } else {
                        theme.surface_hover
                    };

                    let mut row_btn = button()
                        .on_press(move || {
                            forms_row.update(|m| {
                                let entry = m.entry(sk_row.clone()).or_insert_with(|| {
                                    UiSurfaceFormState::from_spec(Some(sp_row.as_ref()))
                                });
                                entry.toggle_table_row(nid_row.clone(), r_idx);
                            });
                        })
                        .w_full()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_start()
                        .px(px(10.0))
                        .py(px(8.0))
                        .gap(px(8.0))
                        .border_t(px(1.0))
                        .border_color(theme.border_subtle)
                        .bg(row_bg)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .child(
                            view()
                                .w(px(14.0))
                                .pt(px(2.5))
                                .flex_shrink_0()
                                .items_center()
                                .child(
                                    svg(if is_expanded {
                                        icons::chevron_down()
                                    } else {
                                        icons::chevron_right()
                                    })
                                    .size(px(11.0))
                                    .text_color(
                                        if is_expanded {
                                            pal.accent
                                        } else {
                                            theme.fg_muted
                                        },
                                    ),
                                ),
                        );

                    for (col_idx, _col) in columns_owned.iter().enumerate() {
                        let weight = col_weights.get(col_idx).copied().unwrap_or(1.0);
                        let cell_text = row_cells.get(col_idx).cloned().unwrap_or_default();
                        row_btn = row_btn.child(
                            view()
                                .flex_grow(weight.max(0.25))
                                .flex_shrink(1.0)
                                .basis(px(0.0))
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .child(
                                    text(cell_text)
                                        .w_full()
                                        .min_w(px(0.0))
                                        .whitespace_normal()
                                        .text_size(px(12.0))
                                        .line_height(px(17.5))
                                        .text_color(theme.fg),
                                ),
                        );
                    }
                    tbl = tbl.child(row_btn);

                    if is_expanded {
                        let copy_text = format_table_row_copy_text(&columns_owned, row_cells);
                        let summary_preview = row_cells
                            .iter()
                            .map(|s| s.trim())
                            .find(|s| !s.is_empty())
                            .unwrap_or("")
                            .to_string();
                        let quote_title = surface_title.clone();
                        let quote_body = copy_text.clone();
                        let rq = reply_quote;
                        let b_copy = bridge.clone();
                        let sk_collapse = sid_key.clone();
                        let sp_collapse = Arc::clone(&spec_clone);
                        let nid_collapse = node_id_owned.clone();
                        let forms_collapse = forms;

                        let details_badge = locale.tr_fmt(
                            "Details #{n}",
                            "详情 #{n}",
                            "詳情 #{n}",
                            &[("n", (r_idx + 1).to_string())],
                        );

                        let mut detail_header_left = view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(badge_pill(details_badge, pal.soft_tint, pal.accent));
                        if !summary_preview.is_empty() {
                            detail_header_left = detail_header_left.child(
                                text(summary_preview)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_secondary)
                                    .truncate(),
                            );
                        }

                        let detail_actions = view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                button()
                                    .on_press(move || {
                                        rq.set(Some((quote_title.clone(), quote_body.clone())));
                                    })
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .px(px(8.0))
                                    .h(px(24.0))
                                    .rounded_full()
                                    .bg(theme.surface_card)
                                    .border(px(1.0))
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .child(
                                        svg(icons::reply())
                                            .size(px(11.0))
                                            .text_color(theme.fg_secondary),
                                    )
                                    .child(
                                        text(locale.tr("Quote row", "引用此行", "引用此列"))
                                            .selectable(false)
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg_secondary),
                                    ),
                            )
                            .child(
                                button()
                                    .on_press(move || {
                                        b_copy.send(BotSpaceCommand::CopyText(copy_text.clone()));
                                    })
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .px(px(8.0))
                                    .h(px(24.0))
                                    .rounded_full()
                                    .bg(theme.surface_card)
                                    .border(px(1.0))
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .child(
                                        svg(icons::copy())
                                            .size(px(11.0))
                                            .text_color(theme.fg_secondary),
                                    )
                                    .child(
                                        text(locale.tr("Copy", "复制", "複製"))
                                            .selectable(false)
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg_secondary),
                                    ),
                            )
                            .child(
                                button()
                                    .on_press(move || {
                                        forms_collapse.update(|m| {
                                            let entry =
                                                m.entry(sk_collapse.clone()).or_insert_with(|| {
                                                    UiSurfaceFormState::from_spec(Some(
                                                        sp_collapse.as_ref(),
                                                    ))
                                                });
                                            entry.toggle_table_row(nid_collapse.clone(), r_idx);
                                        });
                                    })
                                    .px(px(8.0))
                                    .h(px(24.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .child(
                                        text(locale.tr("Collapse", "收起", "收合"))
                                            .selectable(false)
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg_muted),
                                    ),
                            );

                        let mut fields_col = view().w_full().min_w(px(0.0)).gap(px(8.0));
                        for (col_idx, col) in columns_owned.iter().enumerate() {
                            let raw_value = row_cells
                                .get(col_idx)
                                .map(|s| s.trim())
                                .filter(|s| !s.is_empty())
                                .unwrap_or("—");
                            let is_empty = raw_value == "—";
                            fields_col = fields_col.child(
                                view()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .gap(px(2.0))
                                    .child(
                                        text(col.label.clone())
                                            .w_full()
                                            .min_w(px(0.0))
                                            .whitespace_normal()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg_muted),
                                    )
                                    .child(
                                        text(raw_value.to_string())
                                            .w_full()
                                            .min_w(px(0.0))
                                            .whitespace_normal()
                                            .text_size(px(12.5))
                                            .line_height(px(18.5))
                                            .text_color(if is_empty {
                                                theme.fg_muted
                                            } else {
                                                theme.fg
                                            }),
                                    ),
                            );
                        }

                        tbl = tbl.child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .px(px(12.0))
                                .py(px(10.0))
                                .gap(px(10.0))
                                .border_t(px(1.0))
                                .border_color(with_alpha(pal.accent, 0.25))
                                .bg(with_alpha(theme.surface_subtle, 0.72))
                                .child(
                                    view()
                                        .w_full()
                                        .min_w(px(0.0))
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(detail_header_left)
                                        .child(detail_actions),
                                )
                                .child(fields_col),
                        );
                    }
                }
                tbl.into_element()
            })
            .into_element()
        }
        UiNodeKind::Callout {
            title,
            text: body,
            tone,
        } => {
            let col = tone_color(*tone, pal, theme);
            let mut box_v = view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .p(px(11.0))
                .rounded(px(12.0))
                .bg(with_alpha(col, 0.10))
                .border(px(1.0))
                .border_color(with_alpha(col, 0.24))
                .gap(px(4.0));
            if let Some(t) = title.as_deref().filter(|s| !s.trim().is_empty()) {
                box_v = box_v.child(
                    text(t.to_string())
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(col),
                );
            }
            box_v
                .child(
                    text(body.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .text_color(theme.fg),
                )
                .into_element()
        }
        UiNodeKind::Chart {
            title,
            labels,
            series,
            unit,
            ..
        } => {
            let mut box_v = view()
                .w_full()
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .gap(px(6.0));
            if let Some(t) = title.as_deref().filter(|s| !s.trim().is_empty()) {
                box_v = box_v.child(
                    text(t.to_string())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                );
            }
            let max_val = series
                .iter()
                .flat_map(|s| s.values.iter().map(|v| v.get().abs()))
                .fold(0.0_f64, f64::max)
                .max(1.0);
            if let Some(first) = series.first() {
                for (i, val) in first.values.iter().enumerate() {
                    let lbl = labels
                        .get(i)
                        .cloned()
                        .unwrap_or_else(|| format!("#{}", i + 1));
                    let pct = (val.get().clamp(0.0, max_val) / max_val) as f32;
                    let unit_suffix = unit.as_deref().unwrap_or("");
                    box_v = box_v.child(
                        view()
                            .w_full()
                            .gap(px(3.0))
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .justify_between()
                                    .child(
                                        text(lbl)
                                            .text_size(px(11.5))
                                            .text_color(theme.fg_secondary),
                                    )
                                    .child(
                                        text(format!("{}{}", val, unit_suffix))
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg),
                                    ),
                            )
                            .child(
                                view()
                                    .w_full()
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(theme.pill_track)
                                    .overflow_hidden()
                                    .child(
                                        view()
                                            .h_full()
                                            .w(relative(pct.clamp(0.02, 1.0)))
                                            .rounded_full()
                                            .bg(pal.accent),
                                    ),
                            ),
                    );
                }
            }
            box_v.into_element()
        }
        UiNodeKind::Progress {
            label,
            value,
            max,
            display_value,
            tone,
        } => {
            let max_f = max.get().max(1.0);
            let ratio = (value.get() / max_f).clamp(0.0, 1.0) as f32;
            let bar_col = if matches!(tone, UiSemanticTone::Neutral) {
                pal.accent
            } else {
                tone_color(*tone, pal, theme)
            };
            let right_text = display_value
                .clone()
                .unwrap_or_else(|| format!("{}%", (ratio * 100.0).round() as i32));
            let mut col = view().w_full().gap(px(5.0));
            if label.is_some() || !right_text.is_empty() {
                col = col.child(
                    view()
                        .w_full()
                        .flex_row()
                        .justify_between()
                        .child(
                            text(label.clone().unwrap_or_default())
                                .text_size(px(12.0))
                                .text_color(theme.fg_secondary),
                        )
                        .child(
                            text(right_text)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        ),
                );
            }
            col.child(
                view()
                    .w_full()
                    .h(px(6.0))
                    .rounded_full()
                    .bg(theme.pill_track)
                    .overflow_hidden()
                    .child(
                        view()
                            .h_full()
                            .w(relative(ratio))
                            .rounded_full()
                            .bg(bar_col),
                    ),
            )
            .into_element()
        }
        UiNodeKind::DiffSnippet {
            path, title, diff, ..
        } => {
            let header = title.as_deref().or(path.as_deref()).unwrap_or("Diff");
            view()
                .w_full()
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .border(px(1.0))
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.0))
                        .border_b(px(1.0))
                        .border_color(theme.border_subtle)
                        .child(
                            text(header.to_string())
                                .text_size(px(11.5))
                                .font_family(SharedString::from(
                                    ctx.appearance.code_font_family_or_default().to_string(),
                                ))
                                .text_color(theme.fg_secondary),
                        ),
                )
                .child(
                    view().w_full().p(px(10.0)).child(
                        text(diff.clone())
                            .w_full()
                            .text_size(px(ctx.appearance.code_font_base_px().min(12.5)))
                            .font_family(SharedString::from(
                                ctx.appearance.code_font_family_or_default().to_string(),
                            ))
                            .text_color(theme.fg),
                    ),
                )
                .into_element()
        }
        UiNodeKind::FileLink {
            path, line, label, ..
        } => {
            let display = label.clone().unwrap_or_else(|| match line {
                Some(l) => format!("{path}:{l}"),
                None => path.clone(),
            });
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(9.0))
                .py(px(4.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .child(
                    svg(icons::file_text())
                        .size(px(11.5))
                        .text_color(pal.accent),
                )
                .child(
                    text(display)
                        .text_size(px(11.5))
                        .font_family(SharedString::from(
                            ctx.appearance.code_font_family_or_default().to_string(),
                        ))
                        .text_color(theme.fg_secondary),
                )
                .into_element()
        }
        UiNodeKind::Select {
            state_key,
            label,
            description,
            options,
            required,
            ..
        } => {
            let default_sel = ctx.default_state.string_value(state_key);
            let sk_memo = sid_key.clone();
            let key_memo = state_key.clone();
            let forms = ctx.forms;
            let select_memo = computed(move || {
                forms
                    .with(|m| {
                        m.get(&sk_memo).map(|s| {
                            (
                                s.string_value(&key_memo),
                                s.field_errors.get(&key_memo).cloned(),
                            )
                        })
                    })
                    .unwrap_or_else(|| (default_sel.clone(), None))
            });
            let label = label.clone();
            let description = description.clone();
            let options = options.clone();
            let state_key = state_key.clone();
            let required = *required;
            let read_only = ctx.read_only;
            dynamic(move || {
                let (selected, err) = select_memo.get();
                let mut col = render_field_label_block(
                    &label,
                    description.as_deref(),
                    required,
                    err.as_deref(),
                    pal,
                    theme,
                );
                let mut list = view().w_full().gap(px(6.0));
                for opt in &options {
                    let is_sel = selected == opt.value;
                    let sk = sid_key.clone();
                    let sp = Arc::clone(&spec_clone);
                    let key_id = state_key.clone();
                    let val = opt.value.clone();

                    let mut chip = button()
                        .on_press(move || {
                            if read_only {
                                return;
                            }
                            forms.update(|m| {
                                let entry = m.entry(sk.clone()).or_insert_with(|| {
                                    UiSurfaceFormState::from_spec(Some(sp.as_ref()))
                                });
                                entry.set_string(key_id.clone(), val.clone());
                            });
                        })
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(12.0))
                        .bg(if is_sel {
                            pal.soft_tint
                        } else {
                            theme.surface_subtle
                        })
                        .border(px(1.0))
                        .border_color(if is_sel {
                            pal.accent
                        } else {
                            theme.border_subtle
                        })
                        .cursor_pointer()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .w(px(16.0))
                                .h(px(16.0))
                                .rounded_full()
                                .border(px(1.5))
                                .border_color(if is_sel {
                                    pal.accent
                                } else {
                                    theme.border_strong
                                })
                                .bg(if is_sel {
                                    pal.accent
                                } else {
                                    with_alpha(theme.surface_card, 0.0)
                                })
                                .items_center()
                                .justify_center()
                                .child(if is_sel {
                                    svg(icons::check())
                                        .size(px(10.0))
                                        .text_color(pal.bubble_fg)
                                        .into_element()
                                } else {
                                    view().into_element()
                                }),
                        );

                    let mut text_col = view().flex_1().min_w(px(0.0)).gap(px(1.5)).child(
                        text(opt.label.clone())
                            .text_size(px(12.5))
                            .font_weight(if is_sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_sel { pal.accent } else { theme.fg }),
                    );
                    if let Some(d) = opt.description.as_deref().filter(|s| !s.trim().is_empty()) {
                        text_col = text_col.child(
                            text(d.to_string())
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        );
                    }
                    chip = chip.child(text_col);
                    list = list.child(chip);
                }
                col = col.child(list);
                col.into_element()
            })
            .into_element()
        }
        UiNodeKind::CheckboxGroup {
            state_key,
            label,
            description,
            options,
            required,
            ..
        } => {
            let opt_values: Vec<String> = options.iter().map(|o| o.value.clone()).collect();
            let default_flags: Vec<bool> = options
                .iter()
                .map(|o| ctx.default_state.is_checked(state_key, &o.value))
                .collect();
            let sk_memo = sid_key.clone();
            let key_memo = state_key.clone();
            let forms = ctx.forms;
            let cb_memo = computed(move || {
                forms
                    .with(|m| {
                        m.get(&sk_memo).map(|s| {
                            let flags = opt_values
                                .iter()
                                .map(|v| s.is_checked(&key_memo, v))
                                .collect::<Vec<_>>();
                            (flags, s.field_errors.get(&key_memo).cloned())
                        })
                    })
                    .unwrap_or_else(|| (default_flags.clone(), None))
            });
            let label = label.clone();
            let description = description.clone();
            let options = options.clone();
            let state_key = state_key.clone();
            let required = *required;
            let read_only = ctx.read_only;
            dynamic(move || {
                let (flags, err) = cb_memo.get();
                let mut col = render_field_label_block(
                    &label,
                    description.as_deref(),
                    required,
                    err.as_deref(),
                    pal,
                    theme,
                );
                let mut list = view().w_full().gap(px(6.0));
                for (idx, opt) in options.iter().enumerate() {
                    let checked = flags.get(idx).copied().unwrap_or(false);
                    let sk = sid_key.clone();
                    let sp = Arc::clone(&spec_clone);
                    let key_id = state_key.clone();
                    let val = opt.value.clone();

                    let mut row = button()
                        .on_press(move || {
                            if read_only {
                                return;
                            }
                            forms.update(|m| {
                                let entry = m.entry(sk.clone()).or_insert_with(|| {
                                    UiSurfaceFormState::from_spec(Some(sp.as_ref()))
                                });
                                entry.toggle_checkbox(&key_id, &val);
                            });
                        })
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(12.0))
                        .bg(if checked {
                            pal.soft_tint
                        } else {
                            theme.surface_subtle
                        })
                        .border(px(1.0))
                        .border_color(if checked {
                            pal.accent
                        } else {
                            theme.border_subtle
                        })
                        .cursor_pointer()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .w(px(16.0))
                                .h(px(16.0))
                                .rounded(px(5.0))
                                .border(px(1.5))
                                .border_color(if checked {
                                    pal.accent
                                } else {
                                    theme.border_strong
                                })
                                .bg(if checked {
                                    pal.accent
                                } else {
                                    with_alpha(theme.surface_card, 0.0)
                                })
                                .items_center()
                                .justify_center()
                                .child(if checked {
                                    svg(icons::check())
                                        .size(px(10.0))
                                        .text_color(pal.bubble_fg)
                                        .into_element()
                                } else {
                                    view().into_element()
                                }),
                        );

                    let mut text_col = view().flex_1().min_w(px(0.0)).gap(px(1.5)).child(
                        text(opt.label.clone())
                            .text_size(px(12.5))
                            .font_weight(if checked {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if checked { pal.accent } else { theme.fg }),
                    );
                    if let Some(d) = opt.description.as_deref().filter(|s| !s.trim().is_empty()) {
                        text_col = text_col.child(
                            text(d.to_string())
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        );
                    }
                    row = row.child(text_col);
                    list = list.child(row);
                }
                col = col.child(list);
                col.into_element()
            })
            .into_element()
        }
        UiNodeKind::TextInput {
            state_key,
            label,
            description,
            placeholder,
            multiline,
            required,
            ..
        } => {
            let default_val = ctx.default_state.string_value(state_key);
            let sk_err = sid_key.clone();
            let key_err = state_key.clone();
            let forms = ctx.forms;
            let err_memo = computed(move || {
                forms.with(|m| {
                    m.get(&sk_err)
                        .and_then(|s| s.field_errors.get(&key_err).cloned())
                })
            });
            let mut col = render_field_label_block(
                label,
                description.as_deref(),
                *required,
                None,
                pal,
                theme,
            );
            col = col.child(dynamic(move || {
                let Some(err) = err_memo.get() else {
                    return view().into_element();
                };
                text(err)
                    .text_size(px(11.0))
                    .text_color(theme.danger)
                    .into_element()
            }));
            let sk_val = sid_key.clone();
            let key_val = state_key.clone();
            let sk = sid_key.clone();
            let sp = Arc::clone(&spec_clone);
            let key_id = state_key.clone();
            let read_only = ctx.read_only;

            let mut inp = input()
                .w_full()
                .value(move || {
                    forms
                        .with(|m| m.get(&sk_val).map(|s| s.string_value(&key_val)))
                        .unwrap_or_else(|| default_val.clone())
                })
                .placeholder(placeholder.clone().unwrap_or_else(|| {
                    ctx.locale
                        .tr("Type here…", "输入内容…", "輸入內容…")
                        .to_string()
                }))
                .placeholder_color(theme.fg_muted)
                .caret_color(pal.accent)
                .text_size(px(12.5))
                .text_color(theme.fg)
                .on_change(move |v: &str| {
                    if read_only {
                        return;
                    }
                    forms.update(|m| {
                        let entry = m
                            .entry(sk.clone())
                            .or_insert_with(|| UiSurfaceFormState::from_spec(Some(sp.as_ref())));
                        entry.set_string(key_id.clone(), v.to_string());
                    });
                });
            if *multiline {
                inp = inp.multiline(true).min_h(px(62.0));
            }
            col = col.child(
                view()
                    .w_full()
                    .px(px(11.0))
                    .py(px(7.0))
                    .rounded(px(11.0))
                    .bg(theme.input_bg)
                    .border(px(1.0))
                    .border_color(theme.composer_border)
                    .child(inp),
            );
            col.into_element()
        }
        UiNodeKind::NumberInput {
            state_key,
            label,
            description,
            placeholder,
            unit,
            required,
            ..
        } => {
            let default_val = ctx.default_state.string_value(state_key);
            let sk_err = sid_key.clone();
            let key_err = state_key.clone();
            let forms = ctx.forms;
            let err_memo = computed(move || {
                forms.with(|m| {
                    m.get(&sk_err)
                        .and_then(|s| s.field_errors.get(&key_err).cloned())
                })
            });
            let mut col = render_field_label_block(
                label,
                description.as_deref(),
                *required,
                None,
                pal,
                theme,
            );
            col = col.child(dynamic(move || {
                let Some(err) = err_memo.get() else {
                    return view().into_element();
                };
                text(err)
                    .text_size(px(11.0))
                    .text_color(theme.danger)
                    .into_element()
            }));
            let sk_val = sid_key.clone();
            let key_val = state_key.clone();
            let sk = sid_key.clone();
            let sp = Arc::clone(&spec_clone);
            let key_id = state_key.clone();
            let read_only = ctx.read_only;

            let mut row = view()
                .w_full()
                .px(px(11.0))
                .py(px(7.0))
                .rounded(px(11.0))
                .bg(theme.input_bg)
                .border(px(1.0))
                .border_color(theme.composer_border)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(move || {
                            forms
                                .with(|m| m.get(&sk_val).map(|s| s.string_value(&key_val)))
                                .unwrap_or_else(|| default_val.clone())
                        })
                        .placeholder(placeholder.clone().unwrap_or_else(|| "0".to_string()))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(pal.accent)
                        .text_size(px(12.5))
                        .text_color(theme.fg)
                        .on_change(move |v: &str| {
                            if read_only {
                                return;
                            }
                            forms.update(|m| {
                                let entry = m.entry(sk.clone()).or_insert_with(|| {
                                    UiSurfaceFormState::from_spec(Some(sp.as_ref()))
                                });
                                entry.set_string(key_id.clone(), v.to_string());
                            });
                        }),
                );
            if let Some(u) = unit.as_deref().filter(|s| !s.trim().is_empty()) {
                row = row.child(
                    text(u.to_string())
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                );
            }
            col = col.child(row);
            col.into_element()
        }
        UiNodeKind::Switch {
            state_key,
            label,
            description,
            default,
        } => {
            let default_on = ctx.default_state.bool_value(state_key, *default);
            let sk_memo = sid_key.clone();
            let key_memo = state_key.clone();
            let default_flag = *default;
            let forms = ctx.forms;
            let on_memo = computed(move || {
                forms
                    .with(|m| {
                        m.get(&sk_memo)
                            .map(|s| s.bool_value(&key_memo, default_flag))
                    })
                    .unwrap_or(default_on)
            });
            let label = label.clone();
            let description = description.clone();
            let key_id = state_key.clone();
            let read_only = ctx.read_only;

            dynamic(move || {
                let on = on_memo.get();
                let sk = sid_key.clone();
                let sp = Arc::clone(&spec_clone);
                let key_id = key_id.clone();

                let mut label_col = view().flex_1().min_w(px(0.0)).gap(px(2.0)).child(
                    text(label.clone())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                );
                if let Some(d) = description.as_deref().filter(|s| !s.trim().is_empty()) {
                    label_col = label_col.child(
                        text(d.to_string())
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    );
                }
                button()
                    .on_press(move || {
                        if read_only {
                            return;
                        }
                        forms.update(|m| {
                            let entry = m.entry(sk.clone()).or_insert_with(|| {
                                UiSurfaceFormState::from_spec(Some(sp.as_ref()))
                            });
                            entry.set_bool(key_id.clone(), !on);
                        });
                    })
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_subtle)
                    .cursor_pointer()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(label_col)
                    .child(
                        view()
                            .w(px(36.0))
                            .h(px(20.0))
                            .p(px(2.0))
                            .rounded_full()
                            .bg(if on { pal.accent } else { theme.border_strong })
                            .flex_row()
                            .items_center()
                            .justify_end_if(on)
                            .child(
                                view()
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded_full()
                                    .bg(pal.bubble_fg),
                            ),
                    )
                    .into_element()
            })
            .into_element()
        }
        UiNodeKind::Slider {
            state_key,
            label,
            description,
            min,
            max,
            step,
            default,
            unit,
        } => {
            let default_num = default.get();
            let default_cur = ctx.default_state.number_value(state_key, default_num);
            let min_f = min.get();
            let max_f = max.get().max(min_f + 1e-6);
            let step_f = step.get().abs().max(0.01);
            let sk_memo = sid_key.clone();
            let key_memo = state_key.clone();
            let forms = ctx.forms;
            let slider_memo = computed(move || {
                forms
                    .with(|m| {
                        m.get(&sk_memo).map(|s| {
                            (
                                s.number_value(&key_memo, default_num).to_bits(),
                                s.field_errors.get(&key_memo).cloned(),
                            )
                        })
                    })
                    .unwrap_or_else(|| (default_cur.to_bits(), None))
            });
            let label = label.clone();
            let description = description.clone();
            let unit = unit.clone();
            let state_key = state_key.clone();
            let read_only = ctx.read_only;

            dynamic(move || {
                let (current_bits, err) = slider_memo.get();
                let current = f64::from_bits(current_bits);
                let pct = ((current - min_f) / (max_f - min_f)).clamp(0.0, 1.0) as f32;
                let unit_str = unit.as_deref().unwrap_or("");
                let formatted = if (current - current.round()).abs() < 1e-6 {
                    format!("{}{}", current.round() as i64, unit_str)
                } else {
                    format!("{current:.2}{unit_str}")
                };

                let mut col = render_field_label_block(
                    &label,
                    description.as_deref(),
                    false,
                    err.as_deref(),
                    pal,
                    theme,
                );
                let sk_dec = sid_key.clone();
                let sp_dec = Arc::clone(&spec_clone);
                let key_dec = state_key.clone();
                let sk_inc = sid_key.clone();
                let sp_inc = Arc::clone(&spec_clone);
                let key_inc = state_key.clone();

                col = col.child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            button()
                                .on_press(move || {
                                    if read_only {
                                        return;
                                    }
                                    let next = (current - step_f).clamp(min_f, max_f);
                                    forms.update(|m| {
                                        let entry = m.entry(sk_dec.clone()).or_insert_with(|| {
                                            UiSurfaceFormState::from_spec(Some(sp_dec.as_ref()))
                                        });
                                        entry.set_number(key_dec.clone(), next);
                                    });
                                })
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded_full()
                                .bg(theme.surface_subtle)
                                .border(px(1.0))
                                .border_color(theme.border_subtle)
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(
                                    text("−")
                                        .selectable(false)
                                        .text_size(px(13.0))
                                        .text_color(theme.fg),
                                ),
                        )
                        .child(
                            view()
                                .flex_1()
                                .h(px(6.0))
                                .rounded_full()
                                .bg(theme.pill_track)
                                .overflow_hidden()
                                .child(
                                    view()
                                        .h_full()
                                        .w(relative(pct))
                                        .rounded_full()
                                        .bg(pal.accent),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    if read_only {
                                        return;
                                    }
                                    let next = (current + step_f).clamp(min_f, max_f);
                                    forms.update(|m| {
                                        let entry = m.entry(sk_inc.clone()).or_insert_with(|| {
                                            UiSurfaceFormState::from_spec(Some(sp_inc.as_ref()))
                                        });
                                        entry.set_number(key_inc.clone(), next);
                                    });
                                })
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded_full()
                                .bg(theme.surface_subtle)
                                .border(px(1.0))
                                .border_color(theme.border_subtle)
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(
                                    text("+")
                                        .selectable(false)
                                        .text_size(px(13.0))
                                        .text_color(theme.fg),
                                ),
                        )
                        .child(
                            text(formatted)
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(pal.accent),
                        ),
                );
                col.into_element()
            })
            .into_element()
        }
        UiNodeKind::Button {
            action_id,
            label,
            kind,
            ..
        } => {
            let sk = sid_key.clone();
            let sp = Arc::clone(&spec_clone);
            let surf = Arc::clone(&ctx.surface);
            let sess = ctx.session_id.clone();
            let bid = ctx.bot_id.clone();
            let aid = action_id.clone();
            let lbl = label.clone();
            let bridge = ctx.bridge.clone();
            let forms = ctx.forms;
            let read_only = ctx.read_only;

            let on_click = move || {
                if read_only {
                    return;
                }
                let Some(sid) = sess.clone() else {
                    return;
                };
                let mut valid_req = None;
                forms.update(|m| {
                    let entry = m
                        .entry(sk.clone())
                        .or_insert_with(|| UiSurfaceFormState::from_spec(Some(sp.as_ref())));
                    if entry.validate(sp.as_ref()).is_ok() {
                        valid_req = Some(entry.build_submit_request(
                            sid.clone(),
                            surf.as_ref(),
                            Some(aid.clone()),
                            Some(lbl.clone()),
                            None,
                        ));
                    }
                });
                if let Some(req) = valid_req {
                    bridge.send(BotSpaceCommand::SubmitUiSurface {
                        bot_id: bid.clone(),
                        request: req,
                    });
                }
            };

            match kind {
                UiButtonKind::Primary => gradient_button(
                    label.clone(),
                    None,
                    pal.grad_from,
                    pal.grad_to,
                    pal.bubble_fg,
                    read_only,
                    on_click,
                )
                .into_element(),
                UiButtonKind::Danger => pill_button(
                    label.clone(),
                    None,
                    with_alpha(theme.danger, 0.12),
                    with_alpha(theme.danger, 0.20),
                    theme.danger,
                    None,
                    on_click,
                )
                .into_element(),
                UiButtonKind::Secondary | UiButtonKind::Ghost => pill_button(
                    label.clone(),
                    None,
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border_subtle),
                    on_click,
                )
                .into_element(),
            }
        }
    }
}

fn render_field_label_block(
    label: &str,
    description: Option<&str>,
    required: bool,
    error: Option<&str>,
    pal: BotPalette,
    theme: SpaceTheme,
) -> View {
    let mut header = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(
            text(label.to_string())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        );
    if required {
        header = header.child(
            text("*")
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(pal.accent),
        );
    }
    let mut col = view().w_full().min_w(px(0.0)).gap(px(5.0)).child(header);
    if let Some(d) = description.map(str::trim).filter(|s| !s.is_empty()) {
        col = col.child(
            text(d.to_string())
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    }
    if let Some(err) = error {
        col = col.child(
            text(err.to_string())
                .text_size(px(11.0))
                .text_color(theme.danger),
        );
    }
    col
}

trait JustifyEndIf: Sized {
    fn justify_end_if(self, cond: bool) -> Self;
}

impl JustifyEndIf for View {
    fn justify_end_if(self, cond: bool) -> Self {
        if cond { self.justify_end() } else { self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn humanize_tool_activity_suppresses_predict_input_and_formats_known_tools() {
        assert_eq!(
            humanize_tool_activity(
                "Agent-delegation_vibex_predict_input",
                "",
                true,
                BotSpaceLocale::ZhCn
            ),
            None
        );
        let delegate = humanize_tool_activity(
            "Agent-delegation_vibex_delegate",
            "",
            true,
            BotSpaceLocale::ZhCn,
        )
        .expect("delegate label");
        assert!(delegate.contains("Agent"));

        let avatar =
            humanize_tool_activity("vibex_bot_update_avatar", "", false, BotSpaceLocale::En)
                .expect("avatar label");
        assert!(avatar.contains("3D avatar"));

        let topic_list =
            humanize_tool_activity("vibex_bot_topic_list", "", true, BotSpaceLocale::En)
                .expect("topic list label");
        assert!(topic_list.contains("direct topics"));

        let topic_create = humanize_tool_activity(
            "Agent-delegation_vibex_bot_topic_create",
            "",
            false,
            BotSpaceLocale::En,
        )
        .expect("topic create label");
        assert!(topic_create.contains("side topic"));

        let topic_rename =
            humanize_tool_activity("vibex_bot_topic_rename", "", false, BotSpaceLocale::En)
                .expect("topic rename label");
        assert!(topic_rename.contains("Renamed"));

        let topic_archive =
            humanize_tool_activity("vibex_bot_topic_archive", "", false, BotSpaceLocale::En)
                .expect("topic archive label");
        assert!(topic_archive.contains("archive"));

        let routine_list =
            humanize_tool_activity("vibex_bot_routine_list", "", true, BotSpaceLocale::En)
                .expect("routine list label");
        assert!(routine_list.contains("Checking your scheduled routines"));

        let routine_update = humanize_tool_activity(
            "Agent-delegation_vibex_bot_routine_update",
            "",
            false,
            BotSpaceLocale::En,
        )
        .expect("routine update label");
        assert!(routine_update.contains("Updated scheduled routine"));

        let routine_delete =
            humanize_tool_activity("vibex_bot_routine_delete", "", false, BotSpaceLocale::ZhCn)
                .expect("routine delete label");
        assert!(routine_delete.contains("已删除定时任务"));

        let routine_create =
            humanize_tool_activity("vibex_bot_routine_create", "", true, BotSpaceLocale::En)
                .expect("routine create label");
        assert!(routine_create.contains("Scheduling a routine reminder"));

        let item_list = humanize_tool_activity("vibex_bot_item_list", "", true, BotSpaceLocale::En)
            .expect("item list label");
        assert!(item_list.contains("Checking your work items"));

        let item_get = humanize_tool_activity(
            "Agent-delegation_vibex_bot_item_get",
            "",
            false,
            BotSpaceLocale::ZhCn,
        )
        .expect("item get label");
        assert!(item_get.contains("已查看工作事项详情"));
    }

    #[test]
    fn humanize_permission_card_translates_raw_mcp_names() {
        let (title, body, tech) = humanize_permission_card(
            "圆宝",
            "Agent-delegation_vibex_react",
            "Approval required (CustomTool)",
            BotSpaceLocale::ZhCn,
        );
        assert!(title.contains("表情"));
        assert!(body.contains("圆宝"));
        assert_eq!(tech.as_deref(), Some("Agent-delegation_vibex_react"));

        let (list_title, _, _) = humanize_permission_card(
            "圆宝",
            "vibex_bot_routine_list",
            "Approval required (CustomTool)",
            BotSpaceLocale::En,
        );
        assert!(list_title.contains("List scheduled routines"));

        let (update_title, _, _) = humanize_permission_card(
            "圆宝",
            "vibex_bot_routine_update",
            "Approval required (CustomTool)",
            BotSpaceLocale::ZhCn,
        );
        assert!(update_title.contains("修改"));

        let (delete_title, _, _) = humanize_permission_card(
            "圆宝",
            "vibex_bot_routine_delete",
            "Approval required (CustomTool)",
            BotSpaceLocale::ZhCn,
        );
        assert!(delete_title.contains("删除"));

        let (item_list_title, _, _) = humanize_permission_card(
            "圆宝",
            "vibex_bot_item_list",
            "Approval required (CustomTool)",
            BotSpaceLocale::En,
        );
        assert!(item_list_title.contains("List work items"));

        let (item_get_title, _, _) = humanize_permission_card(
            "圆宝",
            "vibex_bot_item_get",
            "Approval required (CustomTool)",
            BotSpaceLocale::ZhCn,
        );
        assert!(item_get_title.contains("工作事项详情"));
    }

    #[test]
    fn bot_ui_surface_table_expands_full_row_details_and_quotes_row() {
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
        };
        use vibex_core::{
            BotId, UiInteractionMode, UiNode, UiNodeKind, UiSpecDocument, UiSurfaceId,
            UiSurfaceMode, UiSurfacePayload, UiSurfaceStatus, UiTableColumn,
        };
        use vibex_ui::ui_surface::ResolvedUiSurface;

        use crate::bridge::BotSpaceSnapshot;
        use std::cell::RefCell;
        use std::sync::Mutex;

        #[derive(Default)]
        struct FixedTextEngine;

        impl TextEngine for FixedTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && w > max => Size {
                        width: Points(max),
                        height: Points((w / max).ceil().max(1.0) * 18.0),
                    },
                    _ => Size {
                        width: Points(w),
                        height: Points(18.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let long_cell = "Very long Bot interactive table cell value containing complete diagnostic details that must remain readable and inspectable in full without irreversible ellipsis clipping.";
        let surface_id = UiSurfaceId::new();
        let surface = ResolvedUiSurface {
            payload: UiSurfacePayload {
                surface_id: surface_id.clone(),
                revision: 1,
                mode: UiSurfaceMode::Spec,
                interaction: UiInteractionMode::Passive,
                status: UiSurfaceStatus::Active,
                title: "Diagnostic Table".to_string(),
                subtitle: None,
                origin_label: "Agent UI".to_string(),
                fallback_markdown: String::new(),
                spec: Some(UiSpecDocument {
                    version: 1,
                    root: UiNode {
                        id: "diag_table".to_string(),
                        kind: UiNodeKind::Table {
                            columns: vec![
                                UiTableColumn {
                                    key: "item".to_string(),
                                    label: "Item".to_string(),
                                },
                                UiTableColumn {
                                    key: "detail".to_string(),
                                    label: "Detail".to_string(),
                                },
                            ],
                            rows: vec![vec!["CI-1".to_string(), long_cell.to_string()]],
                        },
                    },
                }),
                html_meta: None,
                pinned: false,
            },
            effective_status: UiSurfaceStatus::Active,
            action: None,
            latest_sequence: 1,
        };

        type TableCardSetup = (
            ResolvedUiSurface,
            Arc<BotSpaceBridge>,
            Arc<Mutex<Option<(String, String)>>>,
        );
        thread_local! {
            static TABLE_CARD_SETUP: RefCell<Option<TableCardSetup>> = const { RefCell::new(None) };
        }

        #[component]
        fn TableCardHarness() -> impl IntoElement {
            let (surface, bridge, quote_mirror) = TABLE_CARD_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("table card setup populated");
            let forms = signal(HashMap::<String, UiSurfaceFormState>::new());
            let reply_quote = signal(Option::<(String, String)>::None);
            effect(move || {
                *quote_mirror.lock().unwrap() = reply_quote.get();
            });
            let snap = BotSpaceSnapshot::default();
            let theme = SpaceTheme::from_snapshot(&snap);
            let appearance = snap.appearance.clone();
            let pal = crate::theme::bot_palette(vibex_core::BotAvatarColor::Teal, theme.dark);
            let bot_id = BotId::new();
            dynamic(move || {
                render_bot_ui_surface_card(
                    &surface,
                    None,
                    bot_id.clone(),
                    pal,
                    theme,
                    &appearance,
                    BotSpaceLocale::En,
                    px(600.0).into(),
                    bridge.clone(),
                    forms,
                    reply_quote,
                    None,
                    None,
                    false,
                    false,
                )
            })
        }

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(640.0),
                height: Points(680.0),
            },
        );
        let (bridge, _rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let quote_mirror: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));

        TABLE_CARD_SETUP.with(|slot| {
            *slot.borrow_mut() = Some((surface, bridge, quote_mirror.clone()));
        });
        let root = Root::new::<TableCardHarness>(|| ());
        core.mount_root(&root);

        let mut all_text = Vec::new();
        let mut initial_views: Vec<NodeId> = Vec::new();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::Text { text, .. } => {
                        all_text.push(text.text.clone());
                    }
                    MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    } => {
                        initial_views.push(id);
                    }
                    _ => {}
                }
            }
        }
        assert!(
            all_text.iter().any(|t| t == long_cell),
            "full long table cell text must be rendered without truncation"
        );

        // Click the table row directly to expand the inline row detail drawer (`Details #1` + `Quote row`).
        let mut expanded_texts = Vec::new();
        let mut expanded_nodes: Vec<NodeId> = Vec::new();
        for id in initial_views {
            core.component_event(id, EventKind::Press, &EventPayload::None);
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Text { id, text, .. } => {
                            expanded_texts.push((id, text.text.clone()));
                        }
                        MountItem::Create {
                            id,
                            kind: ViewKind::View,
                        } => {
                            expanded_nodes.push(id);
                        }
                        _ => {}
                    }
                }
            }
            if expanded_texts.iter().any(|(_, t)| t == "Details #1") {
                break;
            }
        }
        assert!(
            expanded_texts.iter().any(|(_, t)| t == "Details #1"),
            "clicking a table row must render the inline row detail panel"
        );
        assert!(
            expanded_texts.iter().any(|(_, t)| t == "Quote row"),
            "expanded row detail panel must offer Quote row"
        );

        // Trigger Press on the expanded action buttons until `reply_quote` is populated.
        for id in expanded_nodes {
            core.component_event(id, EventKind::Press, &EventPayload::None);
            let _ = core.commit();
            if quote_mirror.lock().unwrap().is_some() {
                break;
            }
        }
        let quoted = quote_mirror
            .lock()
            .unwrap()
            .clone()
            .expect("clicking Quote row must populate reply_quote");
        assert_eq!(quoted.0, "Diagnostic Table");
        assert!(
            quoted.1.contains("CI-1") && quoted.1.contains(long_cell),
            "quoted row reference should include complete row fields, got: {:?}",
            quoted
        );
    }

    #[test]
    fn html_canvas_ui_surface_card_renders_snapshot_and_dispatches_all_actions() {
        use crate::bridge::BotSpaceSnapshot;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Size, TextEngine,
            TextLayout, ViewKind,
            element::{IntoElement, Root, component},
        };
        use std::cell::RefCell;
        use std::sync::Mutex;
        use vibex_core::{UiHtmlSurfaceMeta, UiSurfaceId, UiSurfacePayload};

        #[derive(Default)]
        struct FixedTextEngine;
        impl TextEngine for FixedTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && w > max => Size {
                        width: Points(max),
                        height: Points((w / max).ceil().max(1.0) * 18.0),
                    },
                    _ => Size {
                        width: Points(w),
                        height: Points(18.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let surface_id = UiSurfaceId::new();
        let session_id = VibexSessionId::new();
        let bot_id = BotId::new();
        let surface = ResolvedUiSurface {
            payload: UiSurfacePayload {
                surface_id: surface_id.clone(),
                revision: 2,
                mode: UiSurfaceMode::Html,
                title: "Bicycle Diagram".to_string(),
                subtitle: Some("Click parts to inspect specs".to_string()),
                interaction: vibex_core::UiInteractionMode::Passive,
                status: UiSurfaceStatus::Active,
                spec: None,
                html_meta: Some(UiHtmlSurfaceMeta {
                    artifact_id: Some("art_html_1".to_string()),
                    snapshot_artifact_id: Some("art_png_1".to_string()),
                    preferred_height_px: Some(480),
                    ..Default::default()
                }),
                fallback_markdown:
                    "Interactive 9-part bicycle schematic.\nSupports system filters.".to_string(),
                origin_label: String::new(),
                pinned: false,
            },
            effective_status: UiSurfaceStatus::Active,
            action: None,
            latest_sequence: 12,
        };

        type CanvasCardSetup = (
            ResolvedUiSurface,
            VibexSessionId,
            BotId,
            Arc<BotSpaceBridge>,
            Arc<Mutex<Option<(String, String)>>>,
        );
        thread_local! {
            static CANVAS_CARD_SETUP: RefCell<Option<CanvasCardSetup>> = const { RefCell::new(None) };
        }

        #[component]
        fn CanvasCardHarness() -> impl IntoElement {
            let (surface, session_id, bot_id, bridge, quote_mirror) = CANVAS_CARD_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("canvas card setup populated");
            let forms = signal(HashMap::<String, UiSurfaceFormState>::new());
            let reply_quote = signal(Option::<(String, String)>::None);
            effect(move || {
                *quote_mirror.lock().unwrap() = reply_quote.get();
            });
            let snap = BotSpaceSnapshot::default();
            let theme = SpaceTheme::from_snapshot(&snap);
            let appearance = snap.appearance.clone();
            let pal = crate::theme::bot_palette(vibex_core::BotAvatarColor::Teal, theme.dark);
            let snap_state = BotUiSurfaceSnapshotState::Ready {
                path: "/cache/snapshots/bike-r2.png".to_string(),
                width: Some(800),
                height: Some(480),
            };
            dynamic(move || {
                render_bot_ui_surface_card(
                    &surface,
                    Some(session_id.clone()),
                    bot_id.clone(),
                    pal,
                    theme,
                    &appearance,
                    BotSpaceLocale::En,
                    px(600.0).into(),
                    bridge.clone(),
                    forms,
                    reply_quote,
                    Some(&snap_state),
                    None,
                    true,
                    false,
                )
            })
        }

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(640.0),
                height: Points(720.0),
            },
        );
        let (bridge, mut rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let quote_mirror: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        CANVAS_CARD_SETUP.with(|slot| {
            *slot.borrow_mut() = Some((
                surface,
                session_id.clone(),
                bot_id.clone(),
                bridge,
                quote_mirror.clone(),
            ));
        });

        let root = Root::new::<CanvasCardHarness>(|| ());
        core.mount_root(&root);

        let mut all_text = Vec::new();
        let mut image_ids: Vec<NodeId> = Vec::new();
        let mut frame_heights: HashMap<NodeId, f32> = HashMap::new();
        let mut pressable_views: Vec<NodeId> = Vec::new();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::Text { text, .. } => all_text.push(text.text.clone()),
                    MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    } => pressable_views.push(id),
                    MountItem::Create {
                        id,
                        kind: ViewKind::Image,
                    } => image_ids.push(id),
                    MountItem::Frame { id, frame } => {
                        frame_heights.insert(id, frame.size.height.0);
                    }
                    _ => {}
                }
            }
        }

        assert!(all_text.iter().any(|t| t == "Agent Canvas"));
        assert!(all_text.iter().any(|t| t == "v2"));
        assert!(all_text.iter().any(|t| t == "Bicycle Diagram"));
        assert!(all_text.iter().any(|t| t == "Interact"));
        assert!(
            !all_text.iter().any(|t| t == "Sandboxed HTML · Offline CSP"),
            "secondary footer utilities should stay tucked behind the overflow toggle at rest"
        );
        assert!(
            image_ids
                .iter()
                .any(|id| frame_heights.get(id).copied().unwrap_or(0.0) >= 180.0),
            "HTML canvas card with Ready snapshot must render PNG thumbnail with non-zero explicit height (got {:?})",
            image_ids
                .iter()
                .map(|id| (id, frame_heights.get(id)))
                .collect::<Vec<_>>()
        );

        // Press all initial controls (including the overflow toggle to open the secondary drawer).
        let mut drawer_text = Vec::new();
        let mut drawer_pressables: Vec<NodeId> = Vec::new();
        for id in pressable_views {
            core.component_event(id, EventKind::Press, &EventPayload::None);
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Text { text, .. } => drawer_text.push(text.text.clone()),
                        MountItem::Create {
                            id,
                            kind: ViewKind::View,
                        } => drawer_pressables.push(id),
                        _ => {}
                    }
                }
            }
        }

        assert!(drawer_text.iter().any(|t| t == "Quote"));
        assert!(drawer_text.iter().any(|t| t == "Copy HTML"));
        assert!(drawer_text.iter().any(|t| t == "Export PNG"));
        assert!(drawer_text.iter().any(|t| t == "Open External"));
        assert!(
            drawer_text
                .iter()
                .any(|t| t == "Sandboxed HTML · Offline CSP")
        );

        for id in drawer_pressables {
            core.component_event(id, EventKind::Press, &EventPayload::None);
            let _ = core.commit();
        }

        let mut saw_activate = false;
        let mut saw_open = false;
        let mut saw_copy = false;
        let mut saw_export = false;
        let mut saw_external = false;
        let mut saw_pin = false;
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                BotSpaceCommand::ActivateInlineUiSurface {
                    bot_id: bid,
                    session_id: sid,
                    surface,
                } => {
                    assert_eq!(bid, bot_id);
                    assert_eq!(sid, session_id);
                    assert_eq!(surface.surface_id, surface_id);
                    saw_activate = true;
                }
                BotSpaceCommand::OpenUiSurfaceCanvas {
                    bot_id: bid,
                    session_id: sid,
                    surface,
                } => {
                    assert_eq!(bid, bot_id);
                    assert_eq!(sid, session_id);
                    assert_eq!(surface.surface_id, surface_id);
                    saw_open = true;
                }
                BotSpaceCommand::CopyUiSurfaceHtml { surface, .. } => {
                    assert_eq!(surface.surface_id, surface_id);
                    saw_copy = true;
                }
                BotSpaceCommand::ExportUiSurfacePng { surface, .. } => {
                    assert_eq!(surface.surface_id, surface_id);
                    saw_export = true;
                }
                BotSpaceCommand::OpenUiSurfaceExternal { surface, .. } => {
                    assert_eq!(surface.surface_id, surface_id);
                    saw_external = true;
                }
                BotSpaceCommand::ToggleUiSurfacePin {
                    surface, pinned, ..
                } => {
                    assert_eq!(surface.surface_id, surface_id);
                    assert!(pinned);
                    saw_pin = true;
                }
                _ => {}
            }
        }
        assert!(saw_activate, "must dispatch ActivateInlineUiSurface");
        assert!(saw_open, "must dispatch OpenUiSurfaceCanvas");
        assert!(saw_copy, "must dispatch CopyUiSurfaceHtml");
        assert!(saw_export, "must dispatch ExportUiSurfacePng");
        assert!(saw_external, "must dispatch OpenUiSurfaceExternal");
        assert!(saw_pin, "must dispatch ToggleUiSurfacePin");

        let quoted = quote_mirror
            .lock()
            .unwrap()
            .clone()
            .expect("clicking Quote on canvas card must populate reply_quote");
        assert_eq!(quoted.0, "Bicycle Diagram");
        assert!(quoted.1.contains("Interactive 9-part bicycle schematic."));
    }

    #[test]
    fn live_inline_html_canvas_mounts_native_component_with_explicit_height() {
        use crate::bridge::{BOT_HTML_CANVAS_COMPONENT, BotSpaceSnapshot};
        use nsh_core::{
            AttributedText, Core, MountItem, NodeId, Size, TextEngine, TextLayout,
            element::{IntoElement, Root, component},
        };
        use std::cell::RefCell;
        use vibex_core::{UiSurfaceId, UiSurfacePayload};

        #[derive(Default)]
        struct FixedTextEngine;
        impl TextEngine for FixedTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && w > max => Size {
                        width: Points(max),
                        height: Points((w / max).ceil().max(1.0) * 18.0),
                    },
                    _ => Size {
                        width: Points(w),
                        height: Points(18.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let surface_id = UiSurfaceId::new();
        let surface = ResolvedUiSurface {
            payload: UiSurfacePayload {
                surface_id: surface_id.clone(),
                revision: 1,
                mode: UiSurfaceMode::Html,
                title: "Live Bike".to_string(),
                subtitle: None,
                interaction: vibex_core::UiInteractionMode::Passive,
                status: UiSurfaceStatus::Active,
                spec: None,
                html_meta: None,
                fallback_markdown: "Fallback text hidden while live.".to_string(),
                origin_label: String::new(),
                pinned: false,
            },
            effective_status: UiSurfaceStatus::Active,
            action: None,
            latest_sequence: 9,
        };

        thread_local! {
            static LIVE_SETUP: RefCell<Option<(ResolvedUiSurface, Arc<BotSpaceBridge>)>> =
                const { RefCell::new(None) };
        }

        #[component]
        fn LiveCardHarness() -> impl IntoElement {
            let (surface, bridge) = LIVE_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("live setup populated");
            let forms = signal(HashMap::<String, UiSurfaceFormState>::new());
            let reply_quote = signal(Option::<(String, String)>::None);
            let snap = BotSpaceSnapshot::default();
            let theme = SpaceTheme::from_snapshot(&snap);
            let appearance = snap.appearance.clone();
            let pal = crate::theme::bot_palette(vibex_core::BotAvatarColor::Teal, theme.dark);
            let inline_state = BotUiSurfaceInlineState::Live { height_px: 460.0 };
            let session_id = VibexSessionId::new();
            let bot_id = BotId::new();
            dynamic(move || {
                render_bot_ui_surface_card(
                    &surface,
                    Some(session_id.clone()),
                    bot_id.clone(),
                    pal,
                    theme,
                    &appearance,
                    BotSpaceLocale::En,
                    px(600.0).into(),
                    bridge.clone(),
                    forms,
                    reply_quote,
                    None,
                    Some(&inline_state),
                    true,
                    false,
                )
            })
        }

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(640.0),
                height: Points(720.0),
            },
        );
        let (bridge, _rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        LIVE_SETUP.with(|slot| *slot.borrow_mut() = Some((surface, bridge)));
        let root = Root::new::<LiveCardHarness>(|| ());
        core.mount_root(&root);

        let mut native_id: Option<NodeId> = None;
        let mut saw_surface_prop = false;
        let mut frame_heights: HashMap<NodeId, f32> = HashMap::new();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::Component { id, name } if &*name == BOT_HTML_CANVAS_COMPONENT => {
                        native_id = Some(id);
                    }
                    MountItem::ComponentProps { props, .. } => {
                        if props.iter().any(|(k, v)| {
                            &**k == "surface_id"
                                && v.as_ref().and_then(|val| val.as_str())
                                    == Some(surface_id.as_str())
                        }) {
                            saw_surface_prop = true;
                        }
                    }
                    MountItem::Frame { id, frame } => {
                        frame_heights.insert(id, frame.size.height.0);
                    }
                    _ => {}
                }
            }
        }

        let id = native_id.expect("live inline canvas must mount registered native component");
        assert!(
            saw_surface_prop,
            "native component must receive surface_id prop"
        );
        assert!(
            (frame_heights.get(&id).copied().unwrap_or(0.0) - 460.0).abs() < 1.0,
            "native component must keep explicit height 460px"
        );
    }

    #[test]
    fn mcp_app_ui_surface_card_reflects_active_preview_state() {
        use crate::bridge::BotSpaceSnapshot;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, Size, TextEngine, TextLayout,
            ViewKind,
            element::{IntoElement, Root, component},
        };
        use std::cell::RefCell;
        use vibex_core::{UiSurfaceId, UiSurfacePayload};

        #[derive(Default)]
        struct FixedTextEngine;
        impl TextEngine for FixedTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && w > max => Size {
                        width: Points(max),
                        height: Points((w / max).ceil().max(1.0) * 18.0),
                    },
                    _ => Size {
                        width: Points(w),
                        height: Points(18.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let surface = ResolvedUiSurface {
            payload: UiSurfacePayload {
                surface_id: UiSurfaceId::new(),
                revision: 1,
                mode: UiSurfaceMode::McpApp,
                title: "Grafana Live View".to_string(),
                subtitle: None,
                interaction: vibex_core::UiInteractionMode::Passive,
                status: UiSurfaceStatus::Active,
                spec: None,
                html_meta: None,
                fallback_markdown: "Live cluster latency metrics.".to_string(),
                origin_label: String::new(),
                pinned: true,
            },
            effective_status: UiSurfaceStatus::Active,
            action: None,
            latest_sequence: 4,
        };

        thread_local! {
            static MCP_SETUP: RefCell<Option<(ResolvedUiSurface, Arc<BotSpaceBridge>)>> =
                const { RefCell::new(None) };
        }

        #[component]
        fn McpCardHarness() -> impl IntoElement {
            let (surface, bridge) = MCP_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("mcp setup populated");
            let forms = signal(HashMap::<String, UiSurfaceFormState>::new());
            let reply_quote = signal(Option::<(String, String)>::None);
            let snap = BotSpaceSnapshot::default();
            let theme = SpaceTheme::from_snapshot(&snap);
            let appearance = snap.appearance.clone();
            let pal = crate::theme::bot_palette(vibex_core::BotAvatarColor::Indigo, theme.dark);
            let session_id = VibexSessionId::new();
            let bot_id = BotId::new();
            dynamic(move || {
                render_bot_ui_surface_card(
                    &surface,
                    Some(session_id.clone()),
                    bot_id.clone(),
                    pal,
                    theme,
                    &appearance,
                    BotSpaceLocale::En,
                    px(600.0).into(),
                    bridge.clone(),
                    forms,
                    reply_quote,
                    None,
                    None,
                    true,
                    true,
                )
            })
        }

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(640.0),
                height: Points(520.0),
            },
        );
        let (bridge, _rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        MCP_SETUP.with(|slot| *slot.borrow_mut() = Some((surface, bridge)));
        let root = Root::new::<McpCardHarness>(|| ());
        core.mount_root(&root);

        let mut all_text = Vec::new();
        let mut pressable_views = Vec::new();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::Text { text, .. } => all_text.push(text.text.clone()),
                    MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    } => pressable_views.push(id),
                    _ => {}
                }
            }
        }

        assert!(all_text.iter().any(|t| t == "MCP App"));
        assert!(all_text.iter().any(|t| t == "Side canvas"));
        assert!(all_text.iter().any(|t| t == "Return to chat"));

        let mut drawer_text = Vec::new();
        for id in pressable_views {
            core.component_event(id, EventKind::Press, &EventPayload::None);
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::Text { text, .. } = item {
                        drawer_text.push(text.text.clone());
                    }
                }
            }
        }

        assert!(
            drawer_text
                .iter()
                .any(|t| t == "MCP App · Sandboxed Bridge")
        );
        assert!(
            !drawer_text.iter().any(|t| t == "Export PNG"),
            "Export PNG should be hidden when no snapshot artifact exists"
        );
    }

    #[test]
    fn bot_ui_surface_card_enables_selection_and_forwards_selection_events() {
        use crate::bridge::BotSpaceSnapshot;
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue, Size,
            TextEngine, TextLayout,
            element::{IntoElement, Root, component},
        };
        use std::cell::RefCell;
        use vibex_core::{
            UiGap, UiInteractionMode, UiNode, UiNodeKind, UiSemanticTone, UiSpecDocument,
            UiStackDirection, UiSurfaceId, UiSurfaceMode, UiSurfacePayload, UiSurfaceStatus,
        };

        #[derive(Default)]
        struct FixedTextEngine;
        impl TextEngine for FixedTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && w > max => Size {
                        width: Points(max),
                        height: Points((w / max).ceil().max(1.0) * 18.0),
                    },
                    _ => Size {
                        width: Points(w),
                        height: Points(18.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let surface = ResolvedUiSurface {
            payload: UiSurfacePayload {
                surface_id: UiSurfaceId::new(),
                revision: 1,
                mode: UiSurfaceMode::Spec,
                interaction: UiInteractionMode::Passive,
                status: UiSurfaceStatus::Active,
                title: "Selectable Card".to_string(),
                subtitle: Some("Subtitle copy".to_string()),
                origin_label: "Agent UI".to_string(),
                fallback_markdown: "Selectable Card body".to_string(),
                spec: Some(UiSpecDocument {
                    version: 1,
                    root: UiNode {
                        id: "root".to_string(),
                        kind: UiNodeKind::Stack {
                            direction: UiStackDirection::Vertical,
                            gap: UiGap::Sm,
                            children: vec![UiNode {
                                id: "body".to_string(),
                                kind: UiNodeKind::Text {
                                    text: "Copyable Agent UI paragraph".to_string(),
                                    tone: UiSemanticTone::Neutral,
                                    emphasis: false,
                                    monospace: false,
                                },
                            }],
                        },
                    },
                }),
                html_meta: None,
                pinned: false,
            },
            effective_status: UiSurfaceStatus::Active,
            action: None,
            latest_sequence: 1,
        };

        thread_local! {
            static SEL_SETUP: RefCell<Option<(ResolvedUiSurface, Arc<BotSpaceBridge>)>> =
                const { RefCell::new(None) };
        }

        #[component]
        fn SelectableCardHarness() -> impl IntoElement {
            let (surface, bridge) = SEL_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("selection setup populated");
            let forms = signal(HashMap::<String, UiSurfaceFormState>::new());
            let reply_quote = signal(Option::<(String, String)>::None);
            let snap = BotSpaceSnapshot::default();
            let theme = SpaceTheme::from_snapshot(&snap);
            let appearance = snap.appearance.clone();
            let pal = crate::theme::bot_palette(vibex_core::BotAvatarColor::Teal, theme.dark);
            let bot_id = BotId::new();
            dynamic(move || {
                render_bot_ui_surface_card(
                    &surface,
                    None,
                    bot_id.clone(),
                    pal,
                    theme,
                    &appearance,
                    BotSpaceLocale::En,
                    px(600.0).into(),
                    bridge.clone(),
                    forms,
                    reply_quote,
                    None,
                    None,
                    false,
                    false,
                )
            })
        }

        let mut core = Core::new(
            FixedTextEngine,
            Size {
                width: Points(640.0),
                height: Points(480.0),
            },
        );
        let (bridge, _rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        SEL_SETUP.with(|slot| *slot.borrow_mut() = Some((surface, bridge.clone())));
        let root = Root::new::<SelectableCardHarness>(|| ());
        core.mount_root(&root);

        let mut selectable_card_ids: Vec<NodeId> = Vec::new();
        let mut selection_listener_ids: Vec<NodeId> = Vec::new();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::ViewProps { id, props } if props.selectable_view => {
                        selectable_card_ids.push(id);
                    }
                    MountItem::Events { id, events }
                        if events.contains(EventKind::SelectionChange) =>
                    {
                        selection_listener_ids.push(id);
                    }
                    _ => {}
                }
            }
        }
        assert!(
            !selectable_card_ids.is_empty(),
            "Bot Agent UI card must set selectable_view = true"
        );
        let listener_id = selectable_card_ids
            .iter()
            .copied()
            .find(|id| selection_listener_ids.contains(id))
            .expect("selectable Bot Agent UI card must listen to SelectionChange");

        core.component_event(
            listener_id,
            EventKind::SelectionChange,
            &EventPayload::Map(vec![
                ("text", PayloadValue::Str("Copyable Agent UI".to_string())),
                ("start", PayloadValue::Number(0.0)),
                ("dragging", PayloadValue::Bool(false)),
            ]),
        );
        assert_eq!(
            bridge.active_bubble_selection().as_deref(),
            Some("Copyable Agent UI")
        );
    }
}
