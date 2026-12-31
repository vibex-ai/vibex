pub(super) use std::cell::{Cell, RefCell};

pub(super) use super::*;
pub(super) use crate::assets::{AgentBrandAsset, agent_brand_asset};
pub(super) use crate::locale::agent_account_display_label;
pub(super) use gpui::{Modifiers, TestAppContext, VisualTestContext};
pub(super) use vibex_core::{
    AgentCommandExecutionBehavior, AgentCommandSelectionBehavior, AgentId,
    AgentMessageDeltaPayload, AgentMessagePayload, ComputerPermissionReport,
    ComputerPermissionState, ComputerPlatform, ComputerPlatformSupport, FileOperationPayload,
    GitChange, GitChangeKind, GitWorktreeConflictFile, GitWorktreeMergeStrategy,
    GitWorktreeOperationDetail, GitWorktreeOperationKind, MessageSubmissionId, PlanPayload,
    PlanStepPayload, ProviderProfileId, ProviderProfileStatus, ReasoningPayload,
    RuntimeOptionAvailability, SessionConfigValue, SessionRuntimeOption, TimelineItemId,
    TimelineRedactionState, TimelineSource, TodoUpdatePayload, UserMessagePayload, WorkspaceId,
};

fn installed_driver() -> DriverState {
    DriverState::Installed {
        path: std::path::PathBuf::from("/usr/bin/cua-driver"),
        version: Some("28 tools".to_string()),
        responsive: true,
    }
}

fn availability_with(reason: Option<ComputerUnavailableReason>) -> ComputerAvailability {
    match reason {
        Some(reason) => ComputerAvailability {
            unavailable_reason: Some(reason),
            ..ComputerAvailability::unavailable(reason, None)
        },
        None => ComputerAvailability {
            unavailable_reason: None,
            ..ComputerAvailability::unavailable(ComputerUnavailableReason::EngineMissing, None)
        },
    }
}

fn indexed_timeline_item(session_id: &VibexSessionId, sequence: i64, text: &str) -> TimelineItem {
    timeline_item_with_payload(
        session_id,
        sequence,
        TimelineSource::Agent,
        TimelinePayload::AgentMessage(AgentMessagePayload {
            text: text.into(),
            is_final: true,
        }),
    )
}

fn timeline_item_with_payload(
    session_id: &VibexSessionId,
    sequence: i64,
    source: TimelineSource,
    payload: TimelinePayload,
) -> TimelineItem {
    TimelineItem {
        id: TimelineItemId::new(),
        session_id: session_id.clone(),
        sequence,
        timestamp_ms: sequence,
        source,
        kind: payload.kind(),
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload,
    }
}

fn streaming_timeline_fixture() -> (TimelineModel, Rc<Vec<Rc<TimelineConversationTurn>>>) {
    let session_id = VibexSessionId::parse("session_streaming_cache").unwrap();
    let items = [
        timeline_item_with_payload(
            &session_id,
            1,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "first question".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        ),
        indexed_timeline_item(&session_id, 2, "first answer"),
        timeline_item_with_payload(
            &session_id,
            3,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "second question".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        ),
        timeline_item_with_payload(
            &session_id,
            4,
            TimelineSource::Agent,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "stream".into(),
                chunk_index: 0,
                phase: Some(AgentMessagePhase::FinalAnswer),
            }),
        ),
    ];
    let mut timeline = TimelineModel::default();
    timeline.replace_authoritative(session_id, items);
    let turns =
        timeline_conversation_turns(&timeline.items, Some(AgentSessionState::Running), false);
    (timeline, Rc::new(turns.into_iter().map(Rc::new).collect()))
}

fn projection_test_row(kind: TimelineRowKind) -> TimelineRow {
    TimelineRow {
        id: "row:test".to_string(),
        kind,
        item_ids: vec!["item:test".to_string()],
        turn_id: Some("turn:test".to_string()),
        turn_item_count: 1,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: false,
        first_sequence: 1,
        last_sequence: 1,
        timestamp_ms: 1_700_000_000_000,
        title: String::new(),
        body: String::new(),
        streaming: false,
        collapsible: false,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: None,
        subagent_parent_ref: None,
        subagent_ref: None,
    }
}

struct LongMarkdownLayoutProbe {
    body: String,
    measured_height: Rc<Cell<f32>>,
}

struct ReasoningFirstLineLayoutProbe {
    measured_width: Rc<Cell<f32>>,
}

struct ReasoningConnectorLayoutProbe {
    connector_top: Rc<Cell<f32>>,
    connector_bottom: Rc<Cell<f32>>,
    content_bottom: Rc<Cell<f32>>,
}

/// A reasoning body long enough to outgrow a window several times over.
fn reasoning_window_probe_body() -> String {
    (0..30)
        .map(|line| format!("reasoning row {line} of a thought that keeps arriving"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

struct ReasoningWindowLayoutProbe {
    window_top: Rc<Cell<f32>>,
    window_bottom: Rc<Cell<f32>>,
    body_top: Rc<Cell<f32>>,
    body_bottom: Rc<Cell<f32>>,
}

impl Render for ReasoningFirstLineLayoutProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured_width = self.measured_width.clone();
        h_flex().w(px(640.0)).child(
            div()
                .on_prepaint(move |bounds, _, _| {
                    measured_width.set(f32::from(bounds.size.width));
                })
                .child(
                    probe_markdown_view(
                        "reasoning-first-line-layout-probe",
                        "Planning model naming and asset mapping",
                        MarkdownPresentation::Thought,
                        cx,
                    )
                    .w_auto()
                    .min_w_0()
                    .max_w_full()
                    .flex_shrink(1.0)
                    .whitespace_normal(),
                ),
        )
    }
}

impl Render for ReasoningConnectorLayoutProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let connector_top = self.connector_top.clone();
        let connector_bottom = self.connector_bottom.clone();
        let content_bottom = self.content_bottom.clone();
        div().w(px(640.0)).h(px(110.0)).child(
            h_flex()
                .w_full()
                .h_full()
                .items_stretch()
                .child(
                    v_flex()
                        .w(px(16.0))
                        .flex_none()
                        .items_center()
                        .child(div().w(px(14.0)).h(px(14.0)))
                        .child(
                            div()
                                .mt(px(2.0))
                                .w(px(1.0))
                                .flex_1()
                                .bg(rgb(0xff_ffff))
                                .on_prepaint(move |bounds, _, _| {
                                    connector_top.set(f32::from(bounds.origin.y));
                                    connector_bottom.set(f32::from(bounds.bottom()));
                                }),
                        ),
                )
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .child(div().w_full().h_full().on_prepaint(move |bounds, _, _| {
                            content_bottom.set(f32::from(bounds.bottom()));
                        })),
                ),
        )
    }
}

impl Render for ReasoningWindowLayoutProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let window_top = self.window_top.clone();
        let window_bottom = self.window_bottom.clone();
        let body_top = self.body_top.clone();
        let body_bottom = self.body_bottom.clone();
        div().w(px(520.0)).child(
            div()
                .w_full()
                .min_w_0()
                .on_prepaint(move |bounds, _, _| {
                    window_top.set(f32::from(bounds.origin.y));
                    window_bottom.set(f32::from(bounds.bottom()));
                })
                .child(reasoning_window_body(
                    div()
                        .w_full()
                        .min_w_0()
                        .on_prepaint(move |bounds, _, _| {
                            body_top.set(f32::from(bounds.origin.y));
                            body_bottom.set(f32::from(bounds.bottom()));
                        })
                        .child(
                            probe_markdown_view(
                                "reasoning-window-layout-probe",
                                reasoning_window_probe_body(),
                                MarkdownPresentation::Thought,
                                cx,
                            )
                            .w_full()
                            .min_w_0(),
                        )
                        .into_any_element(),
                    REASONING_WINDOW_HEIGHT,
                )),
        )
    }
}

struct AgentFileDiffScrollProbe {
    scroll: gpui::ScrollHandle,
    parent_scroll: gpui::ScrollHandle,
}

impl Render for AgentFileDiffScrollProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = (0..40)
            .map(|index| {
                div()
                    .w(px(1_600.0))
                    .h(px(20.0))
                    .flex_none()
                    .when(index == 39, |this| {
                        this.debug_selector(|| "agent-file-diff-last-row".to_string())
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .id("agent-file-diff-parent-scroll-area")
            .w(px(640.0))
            .h(px(360.0))
            .track_scroll(&self.parent_scroll)
            .overflow_scroll()
            .child(
                v_flex()
                    .flex_none()
                    .child(render_agent_file_diff_scroll_area(rows, &self.scroll, cx))
                    .child(div().h(px(800.0)).flex_none()),
            )
    }
}

impl Render for LongMarkdownLayoutProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured_height = self.measured_height.clone();
        h_flex()
            .w(px(640.0))
            .h(px(288.0))
            .items_start()
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .on_prepaint(move |bounds, _, _| {
                        measured_height.set(f32::from(bounds.size.height));
                    })
                    .child(probe_markdown_view(
                        "long-agent-markdown-probe",
                        self.body.clone(),
                        MarkdownPresentation::Agent,
                        cx,
                    )),
            )
    }
}

struct UserMessageBubbleLayoutProbe {
    body: String,
    timeline_width: f32,
    measured_width: Rc<Cell<f32>>,
    measured_height: Rc<Cell<f32>>,
}

impl Render for UserMessageBubbleLayoutProbe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured_width = self.measured_width.clone();
        let measured_height = self.measured_height.clone();
        h_flex().w(px(self.timeline_width)).justify_end().child(
            v_flex()
                .min_w_0()
                .w(relative(0.78))
                .items_end()
                .child(
                    div()
                        .min_w_0()
                        .max_w_full()
                        .on_prepaint(move |bounds, _, _| {
                            measured_width.set(f32::from(bounds.size.width));
                            measured_height.set(f32::from(bounds.size.height));
                        })
                        .child(render_user_message_bubble(
                            probe_user_message_text(
                                "user-message-layout-probe",
                                self.body.clone(),
                                None,
                                window,
                                cx,
                            ),
                            None,
                            theme::semantic_color("muted", true),
                            theme::semantic_color("foreground", true),
                            false,
                        )),
                )
                // The hidden hover actions still participate in the row's intrinsic width.
                .child(div().w(px(132.0)).h(px(24.0))),
        )
    }
}

/// Measures the user bubble against the text it contains.
///
/// The row renders through a real virtual list, so the pill is laid out the
/// way the timeline lays it out. The probe reports the height the pill
/// settled on next to the height the same body needs as a plain text
/// element at the pill's own content width, so a wrapped line the pill
/// clips shows up as a pill shorter than its text.
struct UserMessageBubbleTextFitProbe {
    body: String,
    list_width: f32,
    row_height: f32,
    content_max_width: Option<f32>,
    body_max_width: Option<f32>,
    measured_column: Rc<Cell<(f32, f32, f32)>>,
    measured_reference: Rc<Cell<f32>>,
}

/// The hover action row the rendered user row always reserves.
const USER_MESSAGE_FIT_PROBE_ACTIONS_HEIGHT: f32 = 24.0;
/// The gap between the pill and that row.
const USER_MESSAGE_FIT_PROBE_COLUMN_GAP: f32 = 4.0;

/// The user message row, mirrored from `render_user_message_row`.
fn user_message_fit_row(
    body: String,
    body_max_width: Option<f32>,
    measured_column: Rc<Cell<(f32, f32, f32)>>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    div()
        .flex()
        .w_full()
        .justify_end()
        .child(
            v_flex()
                .min_w_0()
                .w(relative(USER_MESSAGE_COLUMN_WIDTH_RATIO))
                .items_end()
                .gap_1()
                .on_prepaint(move |bounds, _, _| {
                    measured_column.set((
                        f32::from(bounds.origin.y),
                        f32::from(bounds.origin.y + bounds.size.height),
                        f32::from(bounds.size.width),
                    ));
                })
                .child(render_user_message_bubble(
                    probe_user_message_text(
                        "user-message-fit-probe",
                        body,
                        body_max_width,
                        window,
                        cx,
                    ),
                    None,
                    theme::semantic_color("muted", true),
                    theme::semantic_color("foreground", true),
                    false,
                ))
                .child(
                    h_flex()
                        .h(px(USER_MESSAGE_FIT_PROBE_ACTIONS_HEIGHT))
                        .w(px(132.0)),
                ),
        )
        .into_any_element()
}

impl Render for UserMessageBubbleTextFitProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list_width = self.list_width;
        let row_height = self.row_height;
        let content_max_width = self.content_max_width;
        let body_max_width = self.body_max_width;
        let row_body = self.body.clone();
        let row_column = self.measured_column.clone();
        let measured_reference = self.measured_reference.clone();
        let (_, _, column_width) = self.measured_column.get();
        // Without a cap the body fills the pill's content box; with one the
        // cap is exactly the width the text was given.
        let reference_width = body_max_width
            .unwrap_or_else(|| (column_width - USER_MESSAGE_PILL_HORIZONTAL_INSET_PX).max(40.0));
        let row_sizes = Rc::new(vec![size(px(list_width), px(row_height))]);
        v_flex()
            .w(px(list_width))
            .child(
                gpui_base::v_virtual_list(
                    cx.entity(),
                    "user-message-fit-list",
                    row_sizes,
                    move |_this, _range, window, cx| {
                        let row = user_message_fit_row(
                            row_body.clone(),
                            body_max_width,
                            row_column.clone(),
                            window,
                            cx,
                        );
                        vec![
                            h_flex()
                                .w_full()
                                .h(px(row_height))
                                .justify_center()
                                .items_start()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .when_some(content_max_width, |this, max_width| {
                                            this.max_w(px(max_width))
                                        })
                                        .child(v_flex().w_full().min_w_0().gap_3().child(row)),
                                )
                                .into_any_element(),
                        ]
                    },
                )
                .w_full()
                .h(px(row_height + 32.0))
                .px_4()
                .py_4(),
            )
            .child(
                // Ground truth for the wrapped height: the same body as a
                // plain text element at a definite width, with the Markdown
                // root's own typography.
                div()
                    .w(px(reference_width))
                    .min_w_0()
                    .text_sm()
                    .line_height(px(22.0))
                    .whitespace_normal()
                    .on_prepaint(move |bounds, _, _| {
                        measured_reference.set(f32::from(bounds.size.height));
                    })
                    .child(gpui::Text::new_inaccessible(self.body.clone().into())),
            )
    }
}

struct BotDelegatedUserMessageBubbleTextFitProbe {
    body: String,
    list_width: f32,
    row_height: f32,
    content_max_width: Option<f32>,
    body_max_width: Option<f32>,
    measured_bubble: Rc<Cell<(f32, f32, f32)>>,
    measured_column_width: Rc<Cell<f32>>,
    measured_reference: Rc<Cell<f32>>,
}

impl Render for BotDelegatedUserMessageBubbleTextFitProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list_width = self.list_width;
        let row_height = self.row_height;
        let content_max_width = self.content_max_width;
        let body_max_width = self.body_max_width;
        let row_body = self.body.clone();
        let measured_bubble = self.measured_bubble.clone();
        let measured_column_width = self.measured_column_width.clone();
        let measured_reference = self.measured_reference.clone();
        let column_width = self.measured_column_width.get();
        let reference_width = body_max_width.unwrap_or_else(|| {
            (column_width - BOT_DELEGATED_USER_MESSAGE_PILL_HORIZONTAL_INSET_PX).max(40.0)
        });
        let row_sizes = Rc::new(vec![size(px(list_width), px(row_height))]);
        v_flex()
            .w(px(list_width))
            .child(
                gpui_base::v_virtual_list(
                    cx.entity(),
                    "bot-delegated-user-message-fit-list",
                    row_sizes,
                    move |_this, _range, window, cx| {
                        let body_el = probe_user_message_text(
                            "bot-delegated-user-message-fit-probe",
                            row_body.clone(),
                            body_max_width,
                            window,
                            cx,
                        );
                        let bubble_slot = measured_bubble.clone();
                        let col_slot = measured_column_width.clone();
                        let delegated = v_flex()
                            .min_w_0()
                            .items_end()
                            .gap(px(4.0))
                            .max_w_full()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .child(div().text_xs().child("Sent by @Bot")),
                            )
                            .child(
                                div()
                                    .flex_shrink(1.0)
                                    .max_w_full()
                                    .on_prepaint(move |bounds, _, _| {
                                        bubble_slot.set((
                                            f32::from(bounds.origin.y),
                                            f32::from(bounds.origin.y + bounds.size.height),
                                            f32::from(bounds.size.width),
                                        ));
                                    })
                                    .child(
                                        Bubble::new()
                                            .alignment(MessageAlignment::End)
                                            .flex_shrink(1.0)
                                            .max_w_full()
                                            .content(
                                                BubbleContent::new()
                                                    .border_1()
                                                    .rounded(px(12.0))
                                                    .pl(px(10.0))
                                                    .pr(px(14.0))
                                                    .py(px(10.0))
                                                    .text_sm()
                                                    .line_height(relative(1.5))
                                                    .child(
                                                        h_flex()
                                                            .min_w_0()
                                                            .max_w_full()
                                                            .items_stretch()
                                                            .gap(px(10.0))
                                                            .child(div().w(px(2.5)).flex_none())
                                                            .child(
                                                                div()
                                                                    .min_w_0()
                                                                    .flex_1()
                                                                    .child(body_el),
                                                            ),
                                                    ),
                                            ),
                                    ),
                            );
                        let row = div().flex().w_full().justify_end().child(
                            v_flex()
                                .min_w_0()
                                .w(relative(USER_MESSAGE_COLUMN_WIDTH_RATIO))
                                .items_end()
                                .gap_1()
                                .on_prepaint(move |bounds, _, _| {
                                    col_slot.set(f32::from(bounds.size.width));
                                })
                                .child(delegated)
                                .child(
                                    h_flex()
                                        .h(px(USER_MESSAGE_FIT_PROBE_ACTIONS_HEIGHT))
                                        .w(px(132.0)),
                                ),
                        );
                        vec![
                            h_flex()
                                .w_full()
                                .h(px(row_height))
                                .justify_center()
                                .items_start()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .when_some(content_max_width, |this, max_width| {
                                            this.max_w(px(max_width))
                                        })
                                        .child(v_flex().w_full().min_w_0().gap_3().child(row)),
                                )
                                .into_any_element(),
                        ]
                    },
                )
                .w_full()
                .h(px(row_height + 32.0))
                .px_4()
                .py_4(),
            )
            .child(
                div()
                    .w(px(reference_width))
                    .min_w_0()
                    .text_sm()
                    .line_height(px(22.0))
                    .whitespace_normal()
                    .on_prepaint(move |bounds, _, _| {
                        measured_reference.set(f32::from(bounds.size.height));
                    })
                    .child(gpui::Text::new_inaccessible(self.body.clone().into())),
            )
    }
}

struct UserMessageEditBubbleLayoutProbe {
    timeline_width: f32,
    measured_editor_width: Rc<Cell<f32>>,
}

impl Render for UserMessageEditBubbleLayoutProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let measured_editor_width = self.measured_editor_width.clone();
        h_flex().w(px(self.timeline_width)).justify_end().child(
            v_flex()
                .min_w_0()
                .w(relative(0.78))
                .items_end()
                .child(render_user_message_bubble(
                    // Mirrors the inline editor: every layer is
                    // percentage-width and carries no intrinsic width.
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .child(div().w_full().h(px(24.0)).on_prepaint(move |bounds, _, _| {
                            measured_editor_width.set(f32::from(bounds.size.width));
                        }))
                        .child(
                            h_flex()
                                .w_full()
                                .justify_end()
                                .child(div().w(px(60.0)).h(px(24.0))),
                        )
                        .into_any_element(),
                    None,
                    theme::semantic_color("muted", true),
                    theme::semantic_color("foreground", true),
                    true,
                )),
        )
    }
}

struct ComposerLayoutProbe {
    input: Entity<TextareaState>,
    queue_width: Rc<Cell<f32>>,
    header_height: Rc<Cell<f32>>,
    composer_width: Rc<Cell<f32>>,
    composer_height: Rc<Cell<f32>>,
    row_height: Rc<Cell<f32>>,
    queue_bottom: Rc<Cell<f32>>,
    composer_top: Rc<Cell<f32>>,
    goal_width: Rc<Cell<f32>>,
    goal_top: Rc<Cell<f32>>,
    queue_goal_bottom: Rc<Cell<f32>>,
}

struct ComposerBottomAnchorProbe {
    input: Entity<TextareaState>,
    root_bottom: Rc<Cell<f32>>,
    shell_bottom: Rc<Cell<f32>>,
    center_bottom: Rc<Cell<f32>>,
    workbench_bottom: Rc<Cell<f32>>,
    composer_bottom: Rc<Cell<f32>>,
    composer_height: Rc<Cell<f32>>,
}

struct RuntimePopoverLayoutProbe {
    placement: RuntimeMenuPlacement,
    trigger_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    menu_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

struct RuntimeSelectorWidthProbe {
    short_width: Rc<Cell<f32>>,
    long_width: Rc<Cell<f32>>,
}

struct RuntimeSelectorScrollProbe {
    scroll: gpui::ScrollHandle,
}

struct ComposerPasteScrollProbe {
    input: Entity<TextareaState>,
}

impl Render for ComposerPasteScrollProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(320.0))
            .h(px(160.0))
            .child(Textarea::new(&self.input).appearance(false).size_full())
    }
}

/// Lays one composer suggestion row out at a chosen width, so the boxes its
/// name, preview and source badge resolve to can be measured.
struct ComposerSuggestionRowProbe {
    entry: AgentCommandEntry,
    phrase_layout: bool,
    agent_identity: Option<String>,
    width: Pixels,
}

impl Render for ComposerSuggestionRowProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().w(self.width).child(composer_suggestion_row(
            ComposerTarget::Session,
            &self.entry,
            false,
            self.phrase_layout,
            self.agent_identity.as_deref(),
            None,
            cx.theme(),
        ))
    }
}

/// The popup's scroll region, with more rows than it can show.
///
/// Rendered through the same [`composer_suggestion_scroll`] the popup uses,
/// so a wheel event proves the region is a real viewport rather than a
/// clipped column of rows.
struct ComposerSuggestionScrollProbe {
    handle: ScrollHandle,
}

impl Render for ComposerSuggestionScrollProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = (0..COMPOSER_SUGGESTION_MAX_ROWS)
            .map(|index| {
                div()
                    .h(px(COMPOSER_SUGGESTION_MENU_ROW_HEIGHT))
                    .flex_shrink_0()
                    .when(index == 0, |this| {
                        this.debug_selector(|| "suggestion-scroll-first".to_string())
                    })
                    .when(index + 1 == COMPOSER_SUGGESTION_MAX_ROWS, |this| {
                        this.debug_selector(|| "suggestion-scroll-last".to_string())
                    })
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        div().w(px(420.0)).child(composer_suggestion_scroll(
            "composer-command-menu-scroll:test",
            &self.handle,
            200.0,
            rows,
            None,
        ))
    }
}

/// A composer textarea in a window, so an accepted suggestion can be
/// written into a real editing state and read back.
struct ComposerTokenProbe {
    input: Entity<TextareaState>,
    agent_identity: Option<String>,
}

impl Render for ComposerTokenProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Narrow enough that the path a mention inserts cannot fit as text,
        // so the test can tell the chip's box from the run it replaced.
        let textarea = Textarea::new(&self.input).appearance(false).size_full();
        let textarea = match self.agent_identity.clone() {
            Some(identity) => textarea.token({
                let agents = vec![("Claude Code".to_string(), identity)];
                // The probe pins the chip's own rendering, not the caret
                // rule, so it passes no active range.
                move |context, _, cx| render_composer_inline_token(context, &agents, &[], None, cx)
            }),
            None => textarea,
        };
        div().w(px(160.0)).h(px(240.0)).child(textarea)
    }
}

/// A composer window holding `text`, and its input.
fn composer_token_window<'a>(
    text: &str,
    agent_identity: Option<&str>,
    cx: &'a mut TestAppContext,
) -> (Entity<TextareaState>, &'a mut VisualTestContext) {
    cx.update(gpui_component::init);
    let input_slot: Rc<RefCell<Option<Entity<TextareaState>>>> = Rc::new(RefCell::new(None));
    let input_slot_for_view = input_slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8));
        input.update(cx, |input, cx| input.set_value(text, window, cx));
        *input_slot_for_view.borrow_mut() = Some(input.clone());
        let probe = cx.new(|_| ComposerTokenProbe {
            input: input.clone(),
            agent_identity: agent_identity.map(str::to_string),
        });
        gpui_component::Root::new(probe, window, cx)
    });
    let input = input_slot
        .borrow()
        .clone()
        .expect("composer input should be created with the root view");
    (input, cx)
}

/// Mirrors the active composer's height chain (workbench → composer root →
/// surface → input row → input slot → textarea) so the fullscreen input's
/// editable height can be measured without booting the whole workbench.
struct ComposerFullscreenLayoutProbe {
    input: Entity<TextareaState>,
    expanded: bool,
    surface_height: Rc<Cell<f32>>,
    input_row_height: Rc<Cell<f32>>,
    input_slot_height: Rc<Cell<f32>>,
}

impl Render for ComposerFullscreenLayoutProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.expanded;
        let surface_height = self.surface_height.clone();
        let input_row_height = self.input_row_height.clone();
        let input_slot_height = self.input_slot_height.clone();
        v_flex()
            .id("agent-workbench")
            .size_full()
            .min_h_0()
            .min_w_0()
            .justify_end()
            .overflow_hidden()
            .child(
                v_flex()
                    .id("agent-composer")
                    .relative()
                    .w_full()
                    .min_w_0()
                    .flex_none()
                    .when(expanded, |this| this.flex_1().min_h_0())
                    .gap_2()
                    .items_center()
                    .px_4()
                    .py_2()
                    .when(expanded, |this| this.pt_4())
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .when(expanded, |this| this.flex_1().min_h_0())
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .min_h(px(ACTIVE_COMPOSER_SURFACE_MIN_HEIGHT))
                                    .when(expanded, |this| this.flex_1().min_h(px(240.0)))
                                    .rounded(px(COMPOSER_SURFACE_RADIUS))
                                    .border_1()
                                    .on_prepaint(move |bounds, _, _| {
                                        surface_height.set(f32::from(bounds.size.height));
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .min_w_0()
                                            .min_h(px(ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT))
                                            .flex_1()
                                            .items_start()
                                            .gap_2()
                                            .px_3()
                                            .pt_3()
                                            .pb_1()
                                            .on_prepaint(move |bounds, _, _| {
                                                input_row_height.set(f32::from(bounds.size.height));
                                            })
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .min_h(px(ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT))
                                                    .flex_1()
                                                    .when(expanded, |this| this.self_stretch())
                                                    .on_prepaint(move |bounds, _, _| {
                                                        input_slot_height
                                                            .set(f32::from(bounds.size.height));
                                                    })
                                                    .child(
                                                        Textarea::new(&self.input)
                                                            .appearance(false)
                                                            .when(expanded, |this| this.h_full()),
                                                    ),
                                            )
                                            .child(
                                                v_flex()
                                                    .flex_none()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(div().size(px(30.0))),
                                            ),
                                    )
                                    .child(h_flex().w_full().h(px(52.0)).flex_none()),
                            ),
                    ),
            )
    }
}

/// Mirrors the full box's height chain: the surface reserves the input's
/// minimum band, the input row stretches to meet it, and the textarea fills
/// it. The slot is measured because a band left as padding under a short
/// draft is exactly the regression this pins.
struct ComposerFullBoxLayoutProbe {
    input: Entity<TextareaState>,
    surface_height: Rc<Cell<f32>>,
    input_row_height: Rc<Cell<f32>>,
    input_slot_height: Rc<Cell<f32>>,
    slot_origin: Rc<Cell<f32>>,
    control_row_height: Rc<Cell<f32>>,
}

impl Render for ComposerFullBoxLayoutProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let surface_height = self.surface_height.clone();
        let input_row_height = self.input_row_height.clone();
        let input_slot_height = self.input_slot_height.clone();
        let slot_origin = self.slot_origin.clone();
        let control_row_height = self.control_row_height.clone();
        v_flex()
            .id("agent-workbench")
            .size_full()
            .min_h_0()
            .justify_end()
            .overflow_hidden()
            .child(
                v_flex().w(px(720.0)).child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .h(px(composer_surface_height(ComposerDensity::Full, 2)))
                        .overflow_hidden()
                        .border_1()
                        .on_prepaint(move |bounds, _, _| {
                            surface_height.set(f32::from(bounds.size.height));
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .min_h(px(COMPOSER_FULL_INPUT_ROW_MIN_HEIGHT))
                                .flex_1()
                                .items_start()
                                .px_3()
                                .pt_3()
                                .pb_1()
                                .on_prepaint(move |bounds, _, _| {
                                    input_row_height.set(f32::from(bounds.size.height));
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .min_h(px(ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT))
                                        .flex_1()
                                        .self_stretch()
                                        .on_prepaint(move |bounds, _, _| {
                                            input_slot_height.set(f32::from(bounds.size.height));
                                            slot_origin.set(f32::from(bounds.origin.y));
                                        })
                                        .child(
                                            Textarea::new(&self.input).appearance(false).h_full(),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .flex_none()
                                        .items_center()
                                        .child(div().size(px(COMPOSER_TRAILING_CONTROL_SIZE))),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .h(px(COMPOSER_FULL_CONTROL_ROW_HEIGHT))
                                .flex_none()
                                .on_prepaint(move |bounds, _, _| {
                                    control_row_height.set(f32::from(bounds.size.height));
                                }),
                        ),
                ),
            )
    }
}

impl Render for ComposerBottomAnchorProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let root_bottom = self.root_bottom.clone();
        let shell_bottom = self.shell_bottom.clone();
        let center_bottom = self.center_bottom.clone();
        let workbench_bottom = self.workbench_bottom.clone();
        let composer_bottom = self.composer_bottom.clone();
        let composer_height = self.composer_height.clone();
        v_flex()
            .size_full()
            .overflow_hidden()
            .on_prepaint(move |bounds, _, _| {
                root_bottom.set(f32::from(bounds.origin.y + bounds.size.height));
            })
            .child(div().h(px(TITLE_BAR_HEIGHT)).flex_none())
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .on_prepaint(move |bounds, _, _| {
                        shell_bottom.set(f32::from(bounds.origin.y + bounds.size.height));
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .self_stretch()
                            .overflow_hidden()
                            .child(
                                v_flex()
                                    .size_full()
                                    .min_h_0()
                                    .justify_end()
                                    .overflow_hidden()
                                    .on_prepaint(move |bounds, _, _| {
                                        center_bottom.set(f32::from(
                                            bounds.origin.y + bounds.size.height,
                                        ));
                                    })
                                    .child(v_flex().flex_1().min_h_0().child(div().flex_1()))
                                    .child(
                                        v_flex()
                                            .w_full()
                                            .flex_none()
                                            .min_h(px(ACTIVE_COMPOSER_SURFACE_MIN_HEIGHT))
                                            .on_prepaint(move |bounds, _, _| {
                                                workbench_bottom.set(f32::from(
                                                    bounds.origin.y + bounds.size.height,
                                                ));
                                                composer_bottom.set(f32::from(
                                                    bounds.origin.y + bounds.size.height,
                                                ));
                                                composer_height
                                                    .set(f32::from(bounds.size.height));
                                            })
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .min_h(px(ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT))
                                                .child(
                                                    div()
                                                        .min_h(px(
                                                            ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT,
                                                        ))
                                                        .flex_1()
                                                        .child(
                                                            Textarea::new(&self.input)
                                                                .appearance(false),
                                                        ),
                                                ),
                                        )
                                            .child(h_flex().w_full().h(px(52.0)).flex_none()),
                                    ),
                            ),
                    ),
            )
    }
}

impl Render for RuntimeSelectorScrollProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .id("runtime-selector-scroll-probe")
            .w(px(160.0))
            .h(px(40.0))
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .child(div().w(px(640.0)).h_full().flex_none())
    }
}

impl Render for RuntimeSelectorWidthProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let short_width = self.short_width.clone();
        let long_width = self.long_width.clone();
        let short = Button::new("runtime-selector-width-short")
            .xsmall()
            .ghost()
            .h(px(32.0))
            .px_2()
            .child(runtime_selector_dropdown_content(
                Icon::new(IconName::Bot).size(px(16.0)).into_any_element(),
                "Max".into(),
                false,
                cx,
            ));
        let long = Button::new("runtime-selector-width-long")
            .xsmall()
            .ghost()
            .h(px(32.0))
            .px_2()
            .child(runtime_selector_dropdown_content(
                Icon::new(IconName::Bot).size(px(16.0)).into_any_element(),
                "Provider profile / model with a much longer name".into(),
                false,
                cx,
            ));

        v_flex()
            .size_full()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .on_prepaint(move |bounds, _, _| {
                        short_width.set(f32::from(bounds.size.width));
                    })
                    .child(Popover::new("runtime-selector-width-short-popover").trigger(short)),
            )
            .child(
                div()
                    .flex_none()
                    .on_prepaint(move |bounds, _, _| {
                        long_width.set(f32::from(bounds.size.width));
                    })
                    .child(Popover::new("runtime-selector-width-long-popover").trigger(long)),
            )
    }
}

impl Render for RuntimePopoverLayoutProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let trigger_bounds = self.trigger_bounds.clone();
        let menu_bounds = self.menu_bounds.clone();
        let trigger = Button::new("runtime-popover-layout-trigger")
            .w(px(112.0))
            .h(px(32.0))
            .child(div().size_full().on_prepaint(move |bounds, _, _| {
                trigger_bounds.set(Some(bounds));
            }));
        let menu = div()
            .w(px(208.0))
            .h(px(84.0))
            .on_prepaint(move |bounds, _, _| menu_bounds.set(Some(bounds)));

        div().size_full().pl(px(80.0)).pt(px(240.0)).child(
            Popover::new("runtime-popover-layout-probe")
                .anchor(self.placement.anchor)
                .appearance(false)
                .open(true)
                .trigger(trigger)
                .child(menu)
                .offset(px(self.placement.trigger_offset)),
        )
    }
}

impl Render for ComposerLayoutProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let queue_width = self.queue_width.clone();
        let header_height = self.header_height.clone();
        let composer_width = self.composer_width.clone();
        let composer_height = self.composer_height.clone();
        let row_height = self.row_height.clone();
        let queue_bottom = self.queue_bottom.clone();
        let composer_top = self.composer_top.clone();
        let goal_width = self.goal_width.clone();
        let goal_top = self.goal_top.clone();
        let queue_goal_bottom = self.queue_goal_bottom.clone();
        let border = theme::semantic_color("border", true);
        let content_max_width = session_content_max_width(SessionContentWidthMode::Narrow).unwrap();

        v_flex()
            .w(px(815.0))
            .items_center()
            .bg(theme::semantic_color("background", true))
            .px_4()
            .py_2()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(content_max_width))
                    .child(
                        div()
                            .w_full()
                            .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                            .on_prepaint(move |bounds, _, _| {
                                queue_bottom.set(
                                    f32::from(bounds.origin.y) + f32::from(bounds.size.height),
                                );
                            })
                            .child(
                                v_flex()
                                    .w_full()
                                    .rounded_tl(px(COMPOSER_SURFACE_RADIUS))
                                    .rounded_tr(px(COMPOSER_SURFACE_RADIUS))
                                    .border_1()
                                    .border_b_0()
                                    .border_color(border)
                                    .bg(composer_queue_surface_background(true))
                                    .on_prepaint(move |bounds, _, _| {
                                        queue_width.set(f32::from(bounds.size.width));
                                    })
                                    .child(
                                        h_flex()
                                            .min_h(px(COMPOSER_QUEUE_HEADER_HEIGHT))
                                            .items_center()
                                            .gap_2()
                                            .border_b_1()
                                            .border_color(border)
                                            .px_3()
                                            .on_prepaint(move |bounds, _, _| {
                                                header_height.set(f32::from(bounds.size.height));
                                            })
                                            .child(Icon::new(IconName::Inbox).xsmall())
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .truncate()
                                                    .text_xs()
                                                    .child("Queue paused because you interrupted"),
                                            )
                                            .child(
                                                Button::new("composer-layout-resume-queue")
                                                    .xsmall()
                                                    .ghost()
                                                    .compact()
                                                    .size(px(28.0))
                                                    .icon(IconName::Play),
                                            )
                                            .child(
                                                Button::new("composer-layout-queue-mode")
                                                    .xsmall()
                                                    .ghost()
                                                    .compact()
                                                    .h(px(28.0))
                                                    .label("Auto send")
                                                    .child(
                                                        Icon::new(IconName::ChevronsUpDown)
                                                            .xsmall(),
                                                    ),
                                            )
                                            .child(
                                                Button::new("composer-layout-clear-queue")
                                                    .xsmall()
                                                    .ghost()
                                                    .compact()
                                                    .size(px(28.0))
                                                    .icon(sidebar_icon("icons/vibex/trash-2.svg")),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .min_h(px(COMPOSER_QUEUE_ROW_HEIGHT))
                                            .items_center()
                                            .px_3()
                                            .on_prepaint(move |bounds, _, _| {
                                                row_height.set(f32::from(bounds.size.height));
                                            })
                                            .child(div().flex_1().child("Queued message"))
                                            .child(
                                                Button::new("composer-layout-send")
                                                    .xsmall()
                                                    .ghost()
                                                    .compact()
                                                    .size(px(26.0))
                                                    .icon(sidebar_icon("icons/vibex/send.svg")),
                                            )
                                            .child(
                                                Button::new("composer-layout-edit")
                                                    .xsmall()
                                                    .ghost()
                                                    .compact()
                                                    .size(px(26.0))
                                                    .icon(sidebar_icon("icons/vibex/pencil.svg")),
                                            )
                                            .child(
                                                Button::new("composer-layout-delete")
                                                    .xsmall()
                                                    .ghost()
                                                    .compact()
                                                    .size(px(26.0))
                                                    .icon(sidebar_icon("icons/vibex/trash-2.svg")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .border_t_1()
                                            .border_color(border)
                                            .on_prepaint(move |bounds, _, _| {
                                                queue_goal_bottom.set(
                                                    f32::from(bounds.origin.y)
                                                        + f32::from(bounds.size.height),
                                                );
                                            })
                                            .child(
                                                h_flex()
                                                    .w_full()
                                                    .min_h(px(COMPOSER_GOAL_BAR_HEIGHT))
                                                    .items_center()
                                                    .gap_2()
                                                    .px_3()
                                                    .on_prepaint(move |bounds, _, _| {
                                                        goal_width
                                                            .set(f32::from(bounds.size.width));
                                                        goal_top.set(f32::from(bounds.origin.y));
                                                    })
                                                    .child(Icon::new(IconName::Map).size(px(16.0)))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_1()
                                                            .truncate()
                                                            .child("Goal active ship it"),
                                                    )
                                                    .child(
                                                        Button::new("composer-layout-goal-pause")
                                                            .xsmall()
                                                            .ghost()
                                                            .compact()
                                                            .size(px(28.0))
                                                            .icon(IconName::Pause),
                                                    )
                                                    .child(
                                                        Button::new("composer-layout-goal-clear")
                                                            .xsmall()
                                                            .ghost()
                                                            .compact()
                                                            .size(px(28.0))
                                                            .icon(IconName::Close),
                                                    ),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .on_prepaint(move |bounds, _, _| {
                                composer_top.set(f32::from(bounds.origin.y));
                            })
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_h(px(COMPOSER_SURFACE_MIN_HEIGHT))
                                    .rounded(px(COMPOSER_SURFACE_RADIUS))
                                    .border_1()
                                    .border_color(border)
                                    .bg(composer_surface_background(true))
                                    .shadow(vec![
                                        gpui::BoxShadow::new(
                                            px(0.0),
                                            px(-2.0),
                                            theme::semantic_color("foreground", true)
                                                .opacity(0.075),
                                        )
                                        .blur_radius(px(6.0)),
                                    ])
                                    .on_prepaint(move |bounds, _, _| {
                                        composer_width.set(f32::from(bounds.size.width));
                                        composer_height.set(f32::from(bounds.size.height));
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .min_h(px(52.0))
                                            .flex_1()
                                            .items_start()
                                            .gap_2()
                                            .px_3()
                                            .pt_3()
                                            .pb_1()
                                            .child(
                                                div().min_w_0().h_full().flex_1().child(
                                                    Textarea::new(&self.input)
                                                        .appearance(false)
                                                        .size_full(),
                                                ),
                                            )
                                            .child(
                                                Button::new("composer-layout-expand")
                                                    .xsmall()
                                                    .ghost()
                                                    .compact()
                                                    .size(px(30.0))
                                                    .icon(IconName::Maximize),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .justify_between()
                                            .px_3()
                                            .pb_3()
                                            .child(
                                                Button::new("composer-layout-add")
                                                    .ghost()
                                                    .compact()
                                                    .size(px(32.0))
                                                    .icon(IconName::Plus),
                                            )
                                            .child(
                                                Button::new("composer-layout-submit")
                                                    .primary()
                                                    .compact()
                                                    .size(px(32.0))
                                                    .icon(IconName::ArrowUp),
                                            ),
                                    ),
                            ),
                    ),
            )
    }
}

fn command_entry(
    source_kind: AgentCommandSourceKind,
    trigger: AgentCommandTrigger,
    command_name: Option<&str>,
) -> AgentCommandEntry {
    AgentCommandEntry {
        id: "command:test".into(),
        trigger,
        source_kind,
        label: "/review".into(),
        description: Some("Review changes".into()),
        insertion_text: "/review ".into(),
        command_name: command_name.map(str::to_string),
        provider_kind: None,
        prompt_id: None,
        skill_id: None,
        reference_path: None,
        selection_behavior: AgentCommandSelectionBehavior::Insert,
        execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
        destructive: false,
        metadata: Vec::new(),
    }
}

/// Lays a single suggestion row out and reports the boxes it painted.
///
/// The row builders register flat `debug_selector` keys, so this only makes
/// sense for a probe that renders one row.
fn composer_suggestion_row_bounds(
    cx: &mut TestAppContext,
    entry: AgentCommandEntry,
    phrase_layout: bool,
    width: f32,
) -> (
    Bounds<Pixels>,
    Bounds<Pixels>,
    Bounds<Pixels>,
    Bounds<Pixels>,
) {
    let (_, cx) = cx.add_window_view(|_, _| ComposerSuggestionRowProbe {
        entry,
        phrase_layout,
        agent_identity: None,
        width: px(width),
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let mut bounds = |selector: &'static str| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} should be laid out"))
    };
    (
        bounds("composer-suggestion-row"),
        bounds("composer-suggestion-name"),
        bounds("composer-suggestion-description"),
        bounds("composer-suggestion-source"),
    )
}

fn new_session_runtime_option(agent: &str, label: &str) -> SessionRuntimeOption {
    let agent_id = AgentId::parse(agent).unwrap();
    SessionRuntimeOption {
        selection: SessionRuntimeSelection::provider(
            agent_id,
            ProviderProfileId::parse(format!("provider_{agent}")).unwrap(),
            format!("{agent}_model"),
        ),
        agent_label: label.into(),
        auth_source_label: format!("{label} profile"),
        model_label: format!("{label} model"),
        reasoning_efforts: vec![SessionConfigValue {
            value: "high".into(),
            label: Some("High".into()),
        }],
        modes: vec![SessionConfigValue {
            value: "default".into(),
            label: Some("Default".into()),
        }],
        features: Vec::new(),
        availability: RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    }
}

fn runtime_profile_summary(
    agent_id: AgentId,
    configured_models: Vec<vibex_core::ProviderConfiguredModel>,
) -> ProviderProfileSummary {
    ProviderProfileSummary {
        id: ProviderProfileId::new(),
        agent_id,
        kind: vibex_core::ProviderKind::Acp,
        display_name: "Test provider".into(),
        status: ProviderProfileStatus::Enabled,
        account_alias: None,
        default_model: None,
        configured_models,
        secret_setup_state: vibex_core::ProviderSecretSetupState::Available,
        updated_at_ms: 1,
        launch_revision: 1,
    }
}

fn inline_composer_attachment(serial: u64, label: &str) -> InlineComposerAttachment {
    InlineComposerAttachment {
        attachment: ComposerAttachment {
            id: format!("attachment:{serial}"),
            label: label.into(),
            path: Some(format!("/tmp/{label}.png")),
            mime_type: Some("image/png".into()),
        },
        marker: inline_composer_attachment_marker(serial),
    }
}

fn message_attachment(label: &str, inline_text_offset: Option<u32>) -> MessageAttachment {
    MessageAttachment {
        label: label.into(),
        mime_type: Some("image/png".into()),
        uri: Some(format!("file:///tmp/{label}.png")),
        inline_text_offset,
    }
}

fn terminal_session(id: &str, workspace_id: &WorkspaceId) -> TerminalSession {
    TerminalSession {
        id: TerminalId::parse(id).unwrap(),
        workspace_id: workspace_id.clone(),
        title: id.to_string(),
        shell: "/bin/sh".to_string(),
        cwd: "/tmp".to_string(),
        rows: 24,
        cols: 80,
        status: TerminalStatus::Running,
        created_at_ms: 1,
        updated_at_ms: 1,
        closed_at_ms: None,
    }
}

fn child_agent_session(session_id: &VibexSessionId, state: AgentSessionState) -> AgentSession {
    AgentSession {
        id: session_id.clone(),
        title: "Child Agent".into(),
        project_id: ProjectId::new(),
        workspace_id: WorkspaceId::new(),
        workspace_root: "/tmp/vibex-child-agent".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 1,
        updated_at_ms: 2,
        last_message_at_ms: 2,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    }
}

/// Stands in for the workbench: an entity that closes a window it owns from
/// inside its own update, exactly the way docking the editor panel does.
struct PreviewWindowCloseProbe {
    closing: Rc<Cell<Option<WindowId>>>,
    removal_returned: Rc<Cell<bool>>,
    hand_backs: Rc<Cell<usize>>,
    hand_back_saw_removal_return: Rc<Cell<bool>>,
}

impl PreviewWindowCloseProbe {
    fn new(
        closing: Rc<Cell<Option<WindowId>>>,
        removal_returned: Rc<Cell<bool>>,
        hand_backs: Rc<Cell<usize>>,
        hand_back_saw_removal_return: Rc<Cell<bool>>,
    ) -> Self {
        Self {
            closing,
            removal_returned,
            hand_backs,
            hand_back_saw_removal_return,
        }
    }

    fn close_owned_window(&mut self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        self.closing.set(Some(handle.window_id()));
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        self.closing.set(None);
    }

    /// The hand-back the observer is expected to run.
    fn hand_back(&mut self, _: WindowId, _: &mut Context<Self>) {
        self.hand_backs.set(self.hand_backs.get() + 1);
        self.hand_back_saw_removal_return
            .set(self.removal_returned.get());
    }
}

impl Render for PreviewWindowCloseProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Registers the production window-closed hand-back against a probe owner.
///
/// Using [`observe_preview_window_close`] itself is the point: the
/// regression these tests guard is in that observer, so a test-local copy
/// would keep passing after the observer regressed.
fn observe_probe_window_close(
    owner: &Entity<PreviewWindowCloseProbe>,
    cx: &mut App,
) -> Subscription {
    observe_preview_window_close(
        owner.downgrade(),
        owner.read(cx).closing.clone(),
        PreviewWindowCloseProbe::hand_back,
        cx,
    )
}

/// A bare surface for the window the kit's overlay layers paint over.
///
/// Since GPUI Kit 0.7.0 `Root` mounts the dialog and hint layers itself, so
/// the probe only has to fill the window they cover.
struct HintLayerOrderProbe;

impl Render for HintLayerOrderProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("hint-layer-order-probe")
            .size_full()
            .child(div().size_full().bg(gpui::black()))
    }
}

/// Whether a painted quad carries `hue`.
///
/// The scene is read by hue because the enter animation multiplies the
/// quad's alpha, so the exact color is not stable across frames.
fn painted_quad_has_hue(quad: &gpui::Quad, hue: f32) -> bool {
    format!("{:?}", quad.background).contains(&format!("h: {hue}"))
}

/// How long a dismissed hint needs to leave the stack.
///
/// The kit's exit transition is 200ms; the extra frame keeps the assertion
/// from racing the animation.
const HINT_DISMISS_SETTLE: Duration = Duration::from_millis(400);

/// A focusable surface that stands in for the caret the user was typing at
/// while the hint layer paints over it.
struct HintProbe {
    anchor_focus: FocusHandle,
}

impl HintProbe {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            anchor_focus: cx.focus_handle(),
        }
    }
}

impl Render for HintProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex().id("hint-probe").size_full().child(
            div()
                .id("hint-focus-anchor")
                .track_focus(&self.anchor_focus)
                .size_full()
                .bg(gpui::black()),
        )
    }
}

/// Pushes one hint onto a window whose root mounts the workbench's hint
/// layer, with the probe's focusable surface holding focus behind it.
fn hint_window<'a>(
    message: &'static str,
    cx: &'a mut TestAppContext,
) -> (&'a mut VisualTestContext, FocusHandle) {
    hint_window_with(
        hint_notification(NotificationType::Error, message).autohide(false),
        cx,
    )
}

fn hint_window_with(
    hint: hint_layer::Hint,
    cx: &mut TestAppContext,
) -> (&mut VisualTestContext, FocusHandle) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| {
        Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
        // The hint's enter animation is wall-clock driven and would leave
        // the card above the viewport, where no pointer can reach it.
        cx.set_reduce_motion(true);
    });
    let probe = cx.update(|cx| cx.new(HintProbe::new));
    let anchor_focus = probe.read_with(cx, |probe, _| probe.anchor_focus.clone());
    let (_, cx) = cx.add_window_view(|window, cx| Root::new(probe, window, cx));
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|window, cx| {
        window.focus(&anchor_focus, cx);
        hint_layer::push(window, hint, cx);
    });
    settle_hints(cx);
    (cx, anchor_focus)
}

fn settle_hints(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }
}

fn mounted_hint_count(cx: &mut VisualTestContext) -> usize {
    cx.update(|window, cx| {
        hint_layer::list(window, cx)
            .expect("the hint layer should be mounted on the probe window")
            .read(cx)
            .hints()
            .len()
    })
}

/// Mirrors the developer HUD's interaction: an inner element whose click
/// handler stands in for the monitor's collapse toggle, inside the
/// full-window layer that centres the HUD and the offset that moves it.
struct FpsHudDragProbe {
    offset: FpsHudOffset,
    drag: Option<FpsHudDragState>,
    toggles: Rc<Cell<usize>>,
    moves: Rc<Cell<usize>>,
}

impl Render for FpsHudDragProbe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drag_target = cx.weak_entity();
        v_flex()
            .relative()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("fps-hud-drag-probe")
                    .relative()
                    .left(px(self.offset.x))
                    .top(px(self.offset.y))
                    .cursor_move()
                    .on_drag(FpsHudDrag, move |_, _, window, cx| {
                        let start_cursor = window.mouse_position();
                        let viewport = window.viewport_size();
                        let _ = drag_target.update(cx, |this, cx| {
                            this.drag = Some(FpsHudDragState {
                                start_cursor,
                                offset: fps_hud_offset_within_window(this.offset, viewport),
                            });
                            cx.notify();
                        });
                        cx.new(|_| FpsHudDrag)
                    })
                    .child(
                        div()
                            .id("fps-hud-drag-probe-body")
                            .w(px(172.0))
                            .h(px(64.0))
                            .on_click({
                                let toggles = self.toggles.clone();
                                move |_, _, _| toggles.set(toggles.get() + 1)
                            }),
                    ),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<FpsHudDrag>, window, cx| {
                    let Some(drag) = this.drag else {
                        return;
                    };
                    this.offset = dragged_fps_hud_offset(
                        drag.offset,
                        drag.start_cursor,
                        event.event.position,
                        window.viewport_size(),
                    );
                    this.moves.set(this.moves.get() + 1);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
    }
}

struct ActualFpsHudDragProbe {
    offset: FpsHudOffset,
    drag: Option<FpsHudDragState>,
    monitor: Option<Entity<FpsMonitor>>,
    moves: Rc<Cell<usize>>,
}

impl Render for ActualFpsHudDragProbe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let monitor = self
            .monitor
            .get_or_insert_with(|| cx.new(|cx| FpsMonitor::new(window, cx)))
            .clone();
        let drag_target = cx.weak_entity();
        let viewport = window.viewport_size();
        v_flex()
            .relative()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("actual-fps-hud-drag-probe")
                    .relative()
                    .left(px(self.offset.x))
                    .top(px(self.offset.y))
                    .cursor_move()
                    .on_drag(FpsHudDrag, move |_, _, window, cx| {
                        let start_cursor = window.mouse_position();
                        let _ = drag_target.update(cx, |this, cx| {
                            this.drag = Some(FpsHudDragState {
                                start_cursor,
                                offset: fps_hud_offset_within_window(this.offset, viewport),
                            });
                            cx.notify();
                        });
                        cx.new(|_| FpsHudDrag)
                    })
                    .child(monitor),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<FpsHudDrag>, window, cx| {
                    let Some(drag) = this.drag else {
                        return;
                    };
                    this.offset = dragged_fps_hud_offset(
                        drag.offset,
                        drag.start_cursor,
                        event.event.position,
                        window.viewport_size(),
                    );
                    this.moves.set(this.moves.get() + 1);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
    }
}

/// A release whose version parses, with no artifact for this platform: the
/// panel then reports the release and offers the download, without any
/// download machinery.
fn test_update_release(version: &str) -> UpdateRelease {
    UpdateRelease {
        version: semver::Version::parse(version).expect("the test version parses"),
        tag: format!("v{version}"),
        published_at: "2026-01-01T00:00:00Z".to_string(),
        notes_url: url::Url::parse("https://example.com/vibex/releases").expect("notes url"),
        artifact: None,
        notes: None,
    }
}

/// A continuation turn has the shape auto-continue produces: response items
/// only, no user row.
fn rail_preview_turn(id: &str, has_user_row: bool) -> Rc<TimelineConversationTurn> {
    rail_preview_turn_at(id, 1, has_user_row)
}

fn rail_preview_turn_at(
    id: &str,
    sequence: i64,
    has_user_row: bool,
) -> Rc<TimelineConversationTurn> {
    let user_row = has_user_row.then(|| TimelineRow {
        id: format!("{id}:user"),
        kind: TimelineRowKind::UserMessage,
        item_ids: vec![format!("{id}:user")],
        turn_id: Some(id.to_string()),
        turn_item_count: 1,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: false,
        first_sequence: sequence,
        last_sequence: sequence,
        timestamp_ms: 1_700_000_000_000,
        title: "prompt".into(),
        body: "prompt".into(),
        streaming: false,
        collapsible: false,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: None,
        subagent_parent_ref: None,
        subagent_ref: None,
    });
    Rc::new(TimelineConversationTurn {
        id: id.to_string(),
        user_row,
        subagent_rows: Default::default(),
        process_rows: Vec::new(),
        process_activity_groups: Vec::new(),
        process_activity_groups_with_commands: Vec::new(),
        process_activity_groups_with_file_operations: Vec::new(),
        process_activity_groups_with_commands_and_file_operations: Vec::new(),
        live_status: None,
        conclusion_row: None,
        runtime_attribution: None,
        complete: true,
        superseded: false,
        failed: false,
        pending_permission: false,
        item_count: 1,
        started_at_ms: 1,
        ended_at_ms: Some(2),
    })
}

/// Renders a delivered user message through the real bubble so the test can
/// measure what a user message row paints, and where the delivery mark
/// lands relative to the message and to the row that follows it.
struct UserMessageDeliveryMarkerProbe {
    delivery: Rc<Cell<UserMessageDelivery>>,
    /// Vertical center of the reaction pill's content.
    measured_marker_center: Rc<Cell<f32>>,
    /// Left edge, top edge, and height of the message text.
    measured_body: Rc<Cell<(f32, f32, f32)>>,
    /// Top edge of the row that follows the bubble.
    measured_next_row_top: Rc<Cell<f32>>,
}

impl Render for UserMessageDeliveryMarkerProbe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured_marker_center = self.measured_marker_center.clone();
        let measured_body = self.measured_body.clone();
        let measured_next_row_top = self.measured_next_row_top.clone();
        let marker = render_user_message_edge_reactions(
            "delivery-probe",
            self.delivery.get(),
            false,
            None,
            cx,
        )
        .map(|reactions| {
            // The pill centers its children, so a tiny child reports the
            // pill's own vertical center: where the mark actually paints.
            reactions.child(
                div()
                    .w(px(1.0))
                    .h(px(1.0))
                    .on_prepaint(move |bounds, _, _| {
                        measured_marker_center
                            .set(f32::from(bounds.origin.y) + f32::from(bounds.size.height) / 2.0);
                    }),
            )
        });
        let body = div()
            .on_prepaint(move |bounds, _, _| {
                measured_body.set((
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.height),
                ));
            })
            .child(probe_user_message_text(
                "user-message-delivery-probe",
                "hi".to_string(),
                None,
                window,
                cx,
            ));
        v_flex()
            .w(px(320.0))
            .items_end()
            .gap_1()
            .child(render_user_message_bubble(
                body.into_any_element(),
                marker,
                theme::semantic_color("muted", true),
                theme::semantic_color("foreground", true),
                false,
            ))
            .child(
                // Stands in for the row's hover action line, which the
                // reaction pill must not overlap.
                div().w_full().h(px(24.0)).on_prepaint(move |bounds, _, _| {
                    measured_next_row_top.set(f32::from(bounds.origin.y));
                }),
            )
    }
}

struct UserMessageGoalBadgeProbe {
    is_goal_message: Rc<Cell<bool>>,
    /// Vertical center of the reaction pill's content.
    measured_mark_center: Rc<Cell<f32>>,
    /// Left and right edge of the reaction pill's content.
    measured_mark_span: Rc<Cell<(f32, f32)>>,
    /// Left edge, top edge, and height of the message text.
    measured_body: Rc<Cell<(f32, f32, f32)>>,
    /// Left and right edge of the bubble's visible surface.
    measured_surface_span: Rc<Cell<(f32, f32)>>,
}

impl Render for UserMessageGoalBadgeProbe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured_mark_center = self.measured_mark_center.clone();
        let measured_mark_span = self.measured_mark_span.clone();
        let measured_body = self.measured_body.clone();
        let measured_surface_span = self.measured_surface_span.clone();
        let reactions = render_user_message_edge_reactions(
            "goal-badge-probe",
            UserMessageDelivery::Prompt,
            self.is_goal_message.get(),
            None,
            cx,
        )
        .map(|reactions| {
            reactions.child(
                div()
                    .w(px(1.0))
                    .h(px(1.0))
                    .on_prepaint(move |bounds, _, _| {
                        measured_mark_center
                            .set(f32::from(bounds.origin.y) + f32::from(bounds.size.height) / 2.0);
                        measured_mark_span.set((
                            f32::from(bounds.origin.x),
                            f32::from(bounds.origin.x) + f32::from(bounds.size.width),
                        ));
                    }),
            )
        });
        let body = div()
            .on_prepaint(move |bounds, _, _| {
                measured_body.set((
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.height),
                ));
            })
            .child(probe_user_message_text(
                "user-message-goal-probe",
                "/goal hi".to_string(),
                None,
                window,
                cx,
            ));
        v_flex().w(px(320.0)).items_end().gap_1().child(
            render_user_message_bubble(
                body.into_any_element(),
                reactions,
                theme::semantic_color("muted", true),
                theme::semantic_color("foreground", true),
                false,
            )
            .on_prepaint(move |bounds, _, _| {
                measured_surface_span.set((
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.x) + f32::from(bounds.size.width),
                ));
            }),
        )
    }
}

fn completed_turn_with_file_operations(
    operations: Vec<FileOperationPayload>,
) -> (Vec<TimelineItem>, TimelineConversationTurn) {
    let session_id = VibexSessionId::parse("session_turn_file_changes").unwrap();
    let mut items = vec![timeline_item_with_payload(
        &session_id,
        1,
        TimelineSource::User,
        TimelinePayload::UserMessage(UserMessagePayload {
            text: "Update the files".into(),
            attachments: Vec::new(),
            ..Default::default()
        }),
    )];
    for (index, operation) in operations.into_iter().enumerate() {
        items.push(timeline_item_with_payload(
            &session_id,
            index as i64 + 2,
            TimelineSource::Agent,
            TimelinePayload::FileOperation(operation),
        ));
    }
    items.push(timeline_item_with_payload(
        &session_id,
        items.len() as i64 + 1,
        TimelineSource::Agent,
        TimelinePayload::AgentMessage(AgentMessagePayload {
            text: "Done".into(),
            is_final: true,
        }),
    ));
    let turn = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false)
        .into_iter()
        .next()
        .expect("completed turn");
    (items, turn)
}

struct ReasoningFirstLineProbe {
    first_line_source: Arc<str>,
    remaining_source: Option<Arc<str>>,
    /// Draw the fold control a body too long to show whole carries. It is
    /// full-width, so it is the shape that used to squeeze the body column
    /// to nothing when it hung off the row's horizontal root.
    with_control: bool,
    measured: Rc<Cell<(f32, f32)>>,
}

impl Render for ReasoningFirstLineProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured = self.measured.clone();
        let first_line = probe_markdown_view(
            "reasoning-probe:first-line",
            self.first_line_source.clone(),
            MarkdownPresentation::Thought,
            cx,
        )
        .flex_auto()
        .min_w_0()
        .max_w_full()
        .flex_shrink(1.0)
        .whitespace_normal()
        .into_any_element();
        let remaining = self.remaining_source.clone().map(|source| {
            probe_markdown_view(
                "reasoning-probe:remaining",
                source,
                MarkdownPresentation::Thought,
                cx,
            )
            .w_full()
            .min_w_0()
            .into_any_element()
        });
        let control = self.with_control.then(|| {
            div()
                .w_full()
                .min_w_0()
                .h(px(18.0))
                .child("Show full message")
                .into_any_element()
        });
        div().w(px(680.0)).child(
            div()
                .w_full()
                .min_w_0()
                .on_prepaint(move |bounds, _, _| {
                    measured.set((f32::from(bounds.size.width), f32::from(bounds.size.height)));
                })
                .child(render_reasoning_first_line_layout(
                    gpui::hsla(0.0, 0.0, 0.6, 1.0),
                    first_line,
                    remaining,
                    None,
                    ReasoningReveal::new("reasoning-probe".into(), true, 1.0),
                    control,
                )),
        )
    }
}

/// A sidebar session run inside a scroll container, reporting the rows it
/// built and the height it reserved.
struct SidebarSessionRunProbe {
    rows: usize,
    windowed: bool,
    built: Rc<RefCell<Vec<usize>>>,
    reserved_height: Rc<Cell<f32>>,
    scroll: ScrollHandle,
}

impl Render for SidebarSessionRunProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let built = self.built.clone();
        let reserved_height = self.reserved_height.clone();
        div()
            .id("sidebar-session-run-probe")
            .w(px(320.0))
            .h(px(600.0))
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .on_children_prepainted(move |bounds, _, _| {
                        if let Some(run) = bounds.first() {
                            reserved_height.set(f32::from(run.size.height));
                        }
                    })
                    .child(SidebarSessionRun {
                        row_count: self.rows,
                        windowed: self.windowed,
                        selected_row: None,
                        build_row: Box::new(move |index, _window, _cx| {
                            built.borrow_mut().push(index);
                            div()
                                .w_full()
                                .min_w_0()
                                .h(px(SIDEBAR_SESSION_ROW_HEIGHT))
                                .into_any_element()
                        }),
                    }),
            )
    }
}

/// The height every row of a band occupies in the flow, gaps included.
fn sidebar_session_run_flow_height(rows: usize) -> f32 {
    rows as f32 * SIDEBAR_SESSION_ROW_HEIGHT + (rows - 1) as f32 * SIDEBAR_SESSION_CONTENT_GAP
}

/// A unit height as the run's recorder stamps it: the measurement plus the
/// content box it was taken in.
fn measured_process_unit(height: f32, layout_width: f32) -> TimelineProcessUnitHeight {
    TimelineProcessUnitHeight {
        revision: 7,
        layout_width: Some(layout_width),
        layout_invalidated: false,
        height,
    }
}

fn sidebar_selection_rows(ids: &[&str]) -> BTreeSet<SidebarOrganizationItem> {
    ids.iter()
        .map(|id| SidebarOrganizationItem::Session((*id).to_string()))
        .collect()
}

mod chip_and_draft;
mod file_ops_and_preview;
mod local_attach_bot;
mod runtime_and_sidebar;
mod scheduling_and_pacing;
mod settings_and_helper_ai;
