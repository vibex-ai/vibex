//! Global `Needs you` attention pill and bottom-sheet inbox for Vibex Mobile.
//!
//! Aggregates Bot questions and delegated Worker approvals across all Bots so
//! mobile users can triage, approve, snooze, or jump directly to the owning
//! session in one tap without hover affordances.

use std::rc::Rc;

use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    copy, theme,
    ui::{
        action, markdown,
        sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header},
        surface,
    },
};

/// One smart local-timezone Snooze preset button (`P2-T02`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnoozePresetView {
    pub key: String,
    pub label: String,
    pub until_ms: i64,
}

/// Colleague peer decision variant surfaced inside Mobile's `Needs you` bottom sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerNeedsYouCardKind {
    ReviewOutboundDraft,
    AnswerColleagueQuestion,
    ApproveConsensus,
    ClaimHandoffTask,
}

/// Resolution emitted by a peer-collaboration `Needs you` card on Mobile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeerNeedsYouResolution {
    SendReply(String),
    KeepInternalOnly(String),
    ApproveConsensus,
    ClaimHandoff { run_immediately: bool },
    Decline,
}

/// One attention card surfaced in the mobile `Needs you` inbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedsYouCardView {
    pub id: String,
    pub bot_id: String,
    pub bot_name: String,
    pub avatar_svg: Option<String>,
    pub title: String,
    pub detail: String,
    pub options: Vec<String>,
    pub target_session_id: String,
    pub can_approve: bool,
    pub can_snooze: bool,
    pub can_dismiss: bool,
    pub snooze_presets: Vec<SnoozePresetView>,
    pub peer_collaboration_id: Option<String>,
    pub peer_action_kind: Option<PeerNeedsYouCardKind>,
    pub peer_recipient_label: Option<String>,
    pub peer_reply_draft: Option<String>,
    pub peer_redaction_warning: Option<String>,
}

/// Callbacks and reactive state for the mobile `Needs you` inbox sheet.
pub type SnoozeUntilCallback = Rc<dyn Fn(&str, i64)>;
pub type ReplyOptionCallback = Rc<dyn Fn(&str, &str)>;
pub type PeerResolveCallback = Rc<dyn Fn(&str, PeerNeedsYouResolution)>;

#[derive(Clone)]
pub struct NeedsYouInboxHost {
    pub open: Signal<bool>,
    pub items: Signal<Vec<NeedsYouCardView>>,
    pub busy: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub on_refresh: Rc<dyn Fn()>,
    pub on_open: Rc<dyn Fn(&str)>,
    pub on_approve: Rc<dyn Fn(&str)>,
    pub on_reply_option: Option<ReplyOptionCallback>,
    pub on_resolve_peer: Option<PeerResolveCallback>,
    pub on_snooze: Rc<dyn Fn(&str)>,
    pub on_snooze_until: Option<SnoozeUntilCallback>,
    pub on_dismiss: Rc<dyn Fn(&str)>,
    pub on_close: Rc<dyn Fn()>,
}

/// Compact top pill shown whenever one or more Bots require a decision.
pub fn needs_you_pill(count: Signal<usize>, on_tap: Rc<dyn Fn()>) -> impl IntoElement {
    when(
        move || count.get() > 0,
        move || {
            let on_tap = on_tap.clone();
            action::solid(
                copy::text("Needs you", "待你确认", "待你確認"),
                move || on_tap(),
            )
            .h(px(theme::SEGMENT_HEIGHT))
        },
    )
}

/// Bottom-sheet inbox listing every pending Bot question or Worker approval.
pub fn needs_you_inbox(host: NeedsYouInboxHost) -> impl IntoElement {
    let open = host.open;
    let items = host.items;
    let busy = host.busy;
    let error = host.error;
    let on_close = host.on_close.clone();
    let on_refresh = host.on_refresh.clone();

    bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.82))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Needs you", "待你确认", "待你確認"),
                move || {
                    open.set(false);
                    on_close();
                },
            ))
            .child(
                view()
                    .w_full()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .pl(px(theme::SPACING_XL))
                    .pr(px(theme::SPACING_MD))
                    .child(
                        text(move || {
                            if let Some(err) = error.get() {
                                err
                            } else if busy.get() {
                                copy::text("Refreshing", "刷新中", "重新整理中").into()
                            } else if items.with(Vec::is_empty) {
                                copy::text(
                                    "All quiet. No Bots need a decision right now.",
                                    "目前一切顺利，没有需要确认的事项。",
                                    "目前一切順利，沒有需要確認的事項。",
                                )
                                .into()
                            } else {
                                copy::text(
                                    "Decisions and approvals waiting for you",
                                    "等待你确认的决策与审批",
                                    "等待你確認的決策與審批",
                                )
                                .into()
                            }
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_caption()))
                        .text_color(move || {
                            if error.with(Option::is_some) {
                                theme::accent_red()
                            } else {
                                theme::text_muted()
                            }
                        }),
                    )
                    .child(
                        action::link(copy::text("Refresh", "刷新", "重新整理"), move || {
                            on_refresh()
                        })
                        .disabled(move || busy.get()),
                    ),
            )
            .child(
                scroll()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .child(sheet_body().child(each(
                        move || items.get(),
                        |item| item.id.clone(),
                        move |item, _| {
                            needs_you_row(
                                item,
                                busy,
                                host.on_open.clone(),
                                host.on_approve.clone(),
                                host.on_reply_option.clone(),
                                host.on_resolve_peer.clone(),
                                host.on_snooze.clone(),
                                host.on_snooze_until.clone(),
                                host.on_dismiss.clone(),
                            )
                        },
                    ))),
            ),
    )
}

#[allow(clippy::too_many_arguments)]
fn needs_you_row(
    item: ReadSignal<NeedsYouCardView>,
    busy: Signal<bool>,
    on_open: Rc<dyn Fn(&str)>,
    on_approve: Rc<dyn Fn(&str)>,
    on_reply_option: Option<ReplyOptionCallback>,
    on_resolve_peer: Option<PeerResolveCallback>,
    on_snooze: Rc<dyn Fn(&str)>,
    on_snooze_until: Option<SnoozeUntilCallback>,
    on_dismiss: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let card_id = item.with(|i| i.id.clone());
    let target_session = item.with(|i| i.target_session_id.clone());
    let avatar_svg = item.with(|i| i.avatar_svg.clone());
    let peer_collab_id = item.with(|i| i.peer_collaboration_id.clone());
    let peer_action_kind = item.with(|i| i.peer_action_kind);
    let peer_recipient = item.with(|i| i.peer_recipient_label.clone());
    let peer_draft = item.with(|i| i.peer_reply_draft.clone());
    let peer_redaction = item.with(|i| i.peer_redaction_warning.clone());

    sheet_card()
        .p(px(surface::ROW_INSET))
        .gap(px(theme::SPACING_SM))
        .child(when(
            {
                let has_peer = peer_collab_id.is_some();
                move || has_peer
            },
            {
                let recipient_name = peer_recipient
                    .clone()
                    .unwrap_or_else(|| copy::text("Peer Bot", "互联 Bot", "互聯 Bot").to_string());
                let kind_label = match peer_action_kind
                    .unwrap_or(PeerNeedsYouCardKind::AnswerColleagueQuestion)
                {
                    PeerNeedsYouCardKind::ReviewOutboundDraft => {
                        copy::text("Review draft", "先审后发", "先審後發")
                    }
                    PeerNeedsYouCardKind::AnswerColleagueQuestion => {
                        copy::text("Bot Link ask", "互联来问", "互聯來問")
                    }
                    PeerNeedsYouCardKind::ApproveConsensus => {
                        copy::text("Consensus", "共识确认", "共識確認")
                    }
                    PeerNeedsYouCardKind::ClaimHandoffTask => {
                        copy::text("Task handoff", "任务交接", "任務交接")
                    }
                };
                move || {
                    let banner = format!(
                        "{} {recipient_name} · {} {recipient_name}",
                        copy::text("From", "来自", "來自"),
                        copy::text("Reply sends to", "回复将发给", "回覆將發給"),
                    );
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            text(banner)
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::accent_yellow),
                        )
                        .child(surface::badge(
                            move || SharedString::from(kind_label),
                            theme::text_secondary,
                        ))
                }
            },
        ))
        .child(when(
            {
                let has_warn = peer_redaction
                    .as_deref()
                    .is_some_and(|w| !w.trim().is_empty());
                move || has_warn
            },
            {
                let warn = peer_redaction.clone().unwrap_or_default();
                move || {
                    text(format!(
                        "{} ({warn})",
                        copy::text(
                            "Possible secret detected; masked and held for your review.",
                            "检测到疑似密钥或令牌，已自动遮蔽并转为人工审发。",
                            "偵測到疑似金鑰或權杖，已自動遮蔽並轉為人工審發。",
                        )
                    ))
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::accent_red)
                }
            },
        ))
        .child(when(
            {
                let has_draft = peer_draft.as_deref().is_some_and(|d| !d.trim().is_empty());
                move || has_draft
            },
            {
                let draft_val = peer_draft.clone().unwrap_or_default();
                move || {
                    text(format!(
                        "{}: {draft_val}",
                        copy::text("Draft", "草稿", "草稿")
                    ))
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::text_secondary)
                }
            },
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(when(move || avatar_svg.is_some(), {
                    let svg = item.with(|i| i.avatar_svg.clone()).unwrap_or_default();
                    move || {
                        image(ImageSrc::svg_markup(&svg))
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(6.0))
                    }
                }))
                .child(
                    text(move || item.with(|i| i.title.clone()))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(surface::badge(
                    move || SharedString::from(item.with(|i| i.bot_name.clone())),
                    theme::text_secondary,
                )),
        )
        .child(when(
            move || item.with(|i| !i.detail.trim().is_empty()),
            move || {
                markdown::reactive_block(
                    move || item.with(|i| i.detail.clone()),
                    theme::font_caption(),
                    theme::text_secondary,
                )
            },
        ))
        .child(when(
            {
                let has_reply_option = on_reply_option.is_some();
                move || has_reply_option && item.with(|i| !i.options.is_empty())
            },
            {
                let cid = card_id.clone();
                let on_reply_option = on_reply_option.clone();
                move || {
                    let cid = cid.clone();
                    let on_reply_option = on_reply_option.clone();
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(theme::SPACING_SM))
                        .child(each(
                            move || item.with(|i| i.options.clone()),
                            |opt| opt.clone(),
                            move |opt, _| {
                                let cid = cid.clone();
                                let on_reply_option = on_reply_option.clone();
                                let label = opt.get();
                                let reply_text = label.clone();
                                action::tonal(SharedString::from(label), move || {
                                    if let Some(cb) = &on_reply_option {
                                        cb(&cid, &reply_text);
                                    }
                                })
                                .h(px(theme::SEGMENT_HEIGHT))
                                .disabled(move || busy.get())
                            },
                        ))
                }
            },
        ))
        .child(when(
            {
                let has_peer = peer_collab_id.is_some() && on_resolve_peer.is_some();
                move || has_peer
            },
            {
                let collab = peer_collab_id.clone().unwrap_or_default();
                let on_resolve_peer = on_resolve_peer.clone();
                let kind =
                    peer_action_kind.unwrap_or(PeerNeedsYouCardKind::AnswerColleagueQuestion);
                let recipient_name = peer_recipient
                    .clone()
                    .unwrap_or_else(|| copy::text("Peer Bot", "互联 Bot", "互聯 Bot").to_string());
                let draft_text = peer_draft.clone().unwrap_or_default();
                move || {
                    let on_resolve = on_resolve_peer.clone();
                    let cid_primary = collab.clone();
                    let cid_secondary = collab.clone();
                    let cid_decline = collab.clone();
                    let draft_send = draft_text.clone();
                    let (primary_label, secondary_label) = match kind {
                        PeerNeedsYouCardKind::ReviewOutboundDraft
                        | PeerNeedsYouCardKind::AnswerColleagueQuestion => (
                            format!("{} {recipient_name}", copy::text("Send to", "发给", "發給")),
                            copy::text("Keep for my Bot only", "仅告知我的 Bot", "僅告知我的 Bot")
                                .to_string(),
                        ),
                        PeerNeedsYouCardKind::ApproveConsensus => (
                            copy::text("Approve & start", "同意并开工", "同意並開工").to_string(),
                            String::new(),
                        ),
                        PeerNeedsYouCardKind::ClaimHandoffTask => (
                            copy::text(
                                "Claim & run with my Bot",
                                "接下并交给我的 Bot",
                                "接下並交給我的 Bot",
                            )
                            .to_string(),
                            copy::text("Save to backlog", "先收进待办", "先收進待辦").to_string(),
                        ),
                    };
                    let mut row = view()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(theme::SPACING_SM))
                        .child({
                            let cb = on_resolve.clone();
                            action::solid(SharedString::from(primary_label), move || {
                                if let Some(cb) = &cb {
                                    let res = match kind {
                                        PeerNeedsYouCardKind::ReviewOutboundDraft
                                        | PeerNeedsYouCardKind::AnswerColleagueQuestion => {
                                            PeerNeedsYouResolution::SendReply(draft_send.clone())
                                        }
                                        PeerNeedsYouCardKind::ApproveConsensus => {
                                            PeerNeedsYouResolution::ApproveConsensus
                                        }
                                        PeerNeedsYouCardKind::ClaimHandoffTask => {
                                            PeerNeedsYouResolution::ClaimHandoff {
                                                run_immediately: true,
                                            }
                                        }
                                    };
                                    cb(&cid_primary, res);
                                }
                            })
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get())
                        });
                    if !secondary_label.is_empty() {
                        let cb = on_resolve.clone();
                        row = row.child(
                            action::tonal(SharedString::from(secondary_label), move || {
                                if let Some(cb) = &cb {
                                    let res = match kind {
                                        PeerNeedsYouCardKind::ClaimHandoffTask => {
                                            PeerNeedsYouResolution::ClaimHandoff {
                                                run_immediately: false,
                                            }
                                        }
                                        _ => PeerNeedsYouResolution::KeepInternalOnly(
                                            "Kept internal by owner.".to_string(),
                                        ),
                                    };
                                    cb(&cid_secondary, res);
                                }
                            })
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get()),
                        );
                    }
                    row.child({
                        let cb = on_resolve;
                        action::tonal(copy::text("Decline", "婉拒", "婉拒"), move || {
                            if let Some(cb) = &cb {
                                cb(&cid_decline, PeerNeedsYouResolution::Decline);
                            }
                        })
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get())
                    })
                }
            },
        ))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(theme::SPACING_SM))
                .child({
                    let sid = target_session.clone();
                    let on_open = on_open.clone();
                    action::solid(copy::text("Open", "查看", "查看"), move || {
                        on_open(&sid)
                    })
                    .h(px(theme::SEGMENT_HEIGHT))
                    .disabled(move || busy.get())
                })
                .child(when(move || item.with(|i| i.can_approve), {
                    let cid = card_id.clone();
                    let on_approve = on_approve.clone();
                    move || {
                        let cid = cid.clone();
                        let on_approve = on_approve.clone();
                        action::tonal(copy::text("Approve", "批准", "批准"), move || {
                            on_approve(&cid)
                        })
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get())
                    }
                }))
                .child(when(
                    move || item.with(|i| i.can_snooze && i.snooze_presets.is_empty()),
                    {
                        let cid = card_id.clone();
                        let on_snooze = on_snooze.clone();
                        move || {
                            let cid = cid.clone();
                            let on_snooze = on_snooze.clone();
                            action::tonal(
                                copy::text("Snooze 1h", "稍后 1 小时", "稍後 1 小時"),
                                move || on_snooze(&cid),
                            )
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get())
                        }
                    },
                ))
                .child(when(move || item.with(|i| i.can_dismiss), {
                    let cid = card_id.clone();
                    let on_dismiss = on_dismiss.clone();
                    move || {
                        let cid = cid.clone();
                        let on_dismiss = on_dismiss.clone();
                        action::tonal(copy::text("Dismiss", "忽略", "忽略"), move || {
                            on_dismiss(&cid)
                        })
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get())
                    }
                })),
        )
        .child(when(
            move || item.with(|i| i.can_snooze && !i.snooze_presets.is_empty()),
            {
                let cid = card_id.clone();
                let on_snooze = on_snooze.clone();
                let on_snooze_until = on_snooze_until.clone();
                move || {
                    let cid = cid.clone();
                    let on_snooze = on_snooze.clone();
                    let on_snooze_until = on_snooze_until.clone();
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(theme::SPACING_SM))
                        .child(each(
                            move || item.with(|i| i.snooze_presets.clone()),
                            |preset| preset.key.clone(),
                            move |preset, _| {
                                let cid = cid.clone();
                                let on_snooze = on_snooze.clone();
                                let on_snooze_until = on_snooze_until.clone();
                                let label = preset.with(|p| match p.key.as_str() {
                                    "today_18" | "later_today" => {
                                        copy::text("Today 18:00", "今天 18:00", "今天 18:00")
                                            .to_string()
                                    }
                                    "in_3h" => {
                                        copy::text("In 3 hours", "3 小时后", "3 小時後").to_string()
                                    }
                                    "tomorrow_9" | "tomorrow_morning" => {
                                        copy::text("Tomorrow 09:00", "明天 09:00", "明天 09:00")
                                            .to_string()
                                    }
                                    "next_monday_9" => copy::text(
                                        "Next Monday 09:00",
                                        "下周一 09:00",
                                        "下週一 09:00",
                                    )
                                    .to_string(),
                                    _ => p.label.clone(),
                                });
                                let until_ms = preset.with(|p| p.until_ms);
                                action::tonal(SharedString::from(label), move || {
                                    if let Some(cb) = &on_snooze_until {
                                        cb(&cid, until_ms);
                                    } else {
                                        on_snooze(&cid);
                                    }
                                })
                                .h(px(theme::SEGMENT_HEIGHT))
                                .disabled(move || busy.get())
                            },
                        ))
                }
            },
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_you_card_view_tracks_session_and_smart_snooze_presets() {
        let card = NeedsYouCardView {
            id: "ny-1".to_string(),
            bot_id: "bot-1".to_string(),
            bot_name: "Nova".to_string(),
            avatar_svg: Some("<svg/>".to_string()),
            title: "Approve git push".to_string(),
            detail: "Worker finished tests and asks to push branch.".to_string(),
            options: Vec::new(),
            target_session_id: "sess-worker-1".to_string(),
            can_approve: true,
            can_snooze: true,
            can_dismiss: true,
            snooze_presets: vec![
                SnoozePresetView {
                    key: "later_today".to_string(),
                    label: "Today 18:00".to_string(),
                    until_ms: 1_800_000_000_000,
                },
                SnoozePresetView {
                    key: "tomorrow_morning".to_string(),
                    label: "Tomorrow 09:00".to_string(),
                    until_ms: 1_800_050_000_000,
                },
            ],
            peer_collaboration_id: Some("collab-1".to_string()),
            peer_action_kind: Some(PeerNeedsYouCardKind::ReviewOutboundDraft),
            peer_recipient_label: Some("Zhang".to_string()),
            peer_reply_draft: Some("Auth v2 schema is frozen.".to_string()),
            peer_redaction_warning: None,
        };
        assert_eq!(card.bot_name, "Nova");
        assert!(card.can_approve);
        assert_eq!(card.snooze_presets.len(), 2);
        assert_eq!(card.snooze_presets[0].label, "Today 18:00");
        assert_eq!(card.peer_recipient_label.as_deref(), Some("Zhang"));
    }
}
