use std::collections::BTreeMap;

use gpui::{AnyElement, ClipboardItem, Context, Entity, SharedString, WeakEntity, Window, div, prelude::*, px, relative};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use vibex_backend::MutationRequest;
use vibex_core::{
    DismissUiSurfaceRequest, TimelinePayload, UiButtonKind, UiGap, UiInteractionMode, UiNode,
    UiNodeKind, UiSemanticTone, UiSpecDocument, UiStackDirection, UiSurfaceActionPayload,
    UiSurfacePayload, UiSurfaceStatus,
};
use vibex_desktop_model::TimelineRow;
use vibex_ui::{ResolvedUiSurface, UiSurfaceFormState, resolve_session_ui_surfaces};

use super::VibexWorkbench;
use crate::locale;

pub(super) enum UiSurfaceInputEntity {
    Single(Entity<InputState>),
    Multi(Entity<TextareaState>),
}

impl VibexWorkbench {
    pub(super) fn ui_surface_input_key(surface_id: &str, state_key: &str) -> String {
        format!("{surface_id}:{state_key}")
    }

    pub(super) fn ui_surface_for_row(&self, row: &TimelineRow) -> Option<ResolvedUiSurface> {
        let items = &self.active_timeline().items;
        let resolved = resolve_session_ui_surfaces(items);
        if let Some(surface_id_str) = row.id.strip_prefix("ui-surface:")
            && let Ok(surface_id) = vibex_core::UiSurfaceId::parse(surface_id_str.to_string())
            && let Some(entry) = resolved.get(&surface_id)
        {
            return Some(entry.clone());
        }
        let item = self.timeline_row_latest_item(row)?;
        let TimelinePayload::UiSurface(surface) = &item.payload else {
            return None;
        };
        resolved
            .get(&surface.surface_id)
            .cloned()
            .or_else(|| {
                Some(ResolvedUiSurface {
                    effective_status: surface.status,
                    payload: surface.clone(),
                    action: None,
                    latest_sequence: item.sequence,
                })
            })
    }

    pub(super) fn estimated_ui_surface_height(
        &self,
        row: &TimelineRow,
        surface: &UiSurfacePayload,
    ) -> f32 {
        let resolved = self.ui_surface_for_row(row);
        let settled = resolved
            .as_ref()
            .map(ResolvedUiSurface::collapsed_by_default)
            .unwrap_or_else(|| surface.status.is_terminal());
        let expanded = self
            .ui_surface_forms
            .get(surface.surface_id.as_str())
            .is_some_and(|form| form.expanded_after_settled);
        if settled && !expanded {
            return 44.0;
        }
        let node_count = surface
            .spec
            .as_ref()
            .map(UiSpecDocument::node_count)
            .unwrap_or(2);
        let field_count = surface
            .spec
            .as_ref()
            .map(UiSpecDocument::input_field_count)
            .unwrap_or(0);
        (110.0 + (node_count as f32 * 24.0) + (field_count as f32 * 36.0)).clamp(120.0, 560.0)
    }

    fn ensure_ui_surface_form(
        &mut self,
        surface: &UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = surface.surface_id.to_string();
        let entry = self
            .ui_surface_forms
            .entry(surface_id.clone())
            .or_insert_with(|| UiSurfaceFormState::from_spec(surface.spec.as_ref()));
        if let Some(spec) = &surface.spec {
            entry.sync_defaults_from_spec(spec);
            let mut text_inputs = Vec::new();
            collect_text_inputs(&spec.root, &mut text_inputs);
            for (state_key, placeholder, multiline) in text_inputs {
                let key = Self::ui_surface_input_key(&surface_id, &state_key);
                if self.ui_surface_inputs.contains_key(&key) {
                    continue;
                }
                let initial = self
                    .ui_surface_forms
                    .get(&surface_id)
                    .map(|form| form.string_value(&state_key))
                    .unwrap_or_default();
                let placeholder_text = placeholder.unwrap_or_default();
                let input = if multiline {
                    UiSurfaceInputEntity::Multi(cx.new(|cx| {
                        let mut state = TextareaState::new(window, cx)
                            .auto_grow(2, 6)
                            .placeholder(placeholder_text);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        state
                    }))
                } else {
                    UiSurfaceInputEntity::Single(cx.new(|cx| {
                        let mut state = InputState::new(window, cx).placeholder(placeholder_text);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        state
                    }))
                };
                self.ui_surface_inputs.insert(key, input);
            }
        }
    }

    pub(super) fn submit_ui_surface(
        &mut self,
        surface: UiSurfacePayload,
        action_id: Option<String>,
        label: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        let surface_id = surface.surface_id.to_string();
        // Sync current text inputs into the shared form state.
        let mut live_text_values: Vec<(String, String)> = Vec::new();
        if let Some(spec) = &surface.spec {
            let mut text_inputs = Vec::new();
            collect_text_inputs(&spec.root, &mut text_inputs);
            for (state_key, _, _) in text_inputs {
                let key = Self::ui_surface_input_key(&surface_id, &state_key);
                if let Some(input) = self.ui_surface_inputs.get(&key) {
                    let value = match input {
                        UiSurfaceInputEntity::Single(entity) => entity.read(cx).value().to_string(),
                        UiSurfaceInputEntity::Multi(entity) => entity.read(cx).value().to_string(),
                    };
                    live_text_values.push((state_key, value));
                }
            }
        }
        let form = self
            .ui_surface_forms
            .entry(surface_id.clone())
            .or_insert_with(|| UiSurfaceFormState::from_spec(surface.spec.as_ref()));
        for (state_key, value) in live_text_values {
            form.set_string(state_key, value);
        }
        if let Some(spec) = &surface.spec
            && let Err(message) = form.validate(spec)
        {
            self.agent_error = Some(message);
            cx.notify();
            return;
        }
        let request = form.build_submit_request(session_id, &surface, action_id, label, None);
        form.submitting = true;
        self.agent_action_pending = true;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .submit_ui_surface(MutationRequest::new(request))
                .await
        });
        self.agent_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if let Some(form) = this.ui_surface_forms.get_mut(&surface_id) {
                        form.submitting = false;
                    }
                    if this.session_generation != generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(_)) => {
                            let prefix = format!("{surface_id}:");
                            this.ui_surface_inputs
                                .retain(|key, _| !key.starts_with(&prefix));
                        }
                        Ok(Err(error)) => {
                            let message = format!("{}: {}", error.code, error.message);
                            if let Some(form) = this.ui_surface_forms.get_mut(&surface_id) {
                                form.submit_error = Some(message.clone());
                            }
                            this.agent_error = Some(message);
                        }
                        Err(error) => {
                            this.agent_error = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(super) fn dismiss_ui_surface(
        &mut self,
        surface: UiSurfacePayload,
        reason: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        let surface_id = surface.surface_id.to_string();
        let request = DismissUiSurfaceRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: surface.revision,
            reason,
            actor_device_id: None,
        };
        self.agent_action_pending = true;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .dismiss_ui_surface(MutationRequest::new(request))
                .await
        });
        self.agent_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if this.session_generation != generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(_)) => {
                            let prefix = format!("{surface_id}:");
                            this.ui_surface_inputs
                                .retain(|key, _| !key.starts_with(&prefix));
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(super) fn render_ui_surface_card(
        &mut self,
        row: &TimelineRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(resolved) = self.ui_surface_for_row(row) else {
            return self.render_fallback_process_row(row, cx);
        };
        let surface = resolved.payload.clone();
        let surface_id = surface.surface_id.to_string();
        let is_waiting = resolved.is_waiting();
        let is_settled = resolved.collapsed_by_default();

        if is_waiting {
            self.ensure_ui_surface_form(&surface, window, cx);
        }

        let expanded_after_settled = self
            .ui_surface_forms
            .get(&surface_id)
            .is_some_and(|form| form.expanded_after_settled);
        let show_raw_json = self
            .ui_surface_forms
            .get(&surface_id)
            .is_some_and(|form| form.show_raw_json);
        let submit_error = self
            .ui_surface_forms
            .get(&surface_id)
            .and_then(|form| form.submit_error.clone());

        if is_settled && !expanded_after_settled {
            return self.render_collapsed_ui_surface_row(row, &resolved, cx);
        }

        let border_color = if is_waiting {
            cx.theme().info.opacity(0.55)
        } else {
            cx.theme().border
        };
        let card_bg = if is_waiting {
            cx.theme()
                .info
                .opacity(if cx.theme().is_dark() { 0.06 } else { 0.035 })
        } else {
            cx.theme().secondary.opacity(0.35)
        };

        let status_color = match resolved.effective_status {
            UiSurfaceStatus::Waiting => cx.theme().info,
            UiSurfaceStatus::Settled => cx.theme().success,
            UiSurfaceStatus::Error => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let origin_label = if surface.origin_label.trim().is_empty() {
            "Agent UI".to_string()
        } else {
            surface.origin_label.clone()
        };

        let copy_markdown = surface.fallback_markdown.clone();
        let toggle_json_id = surface_id.clone();
        let collapse_id = surface_id.clone();

        let header = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .rounded_full()
                            .px_2()
                            .py(px(1.0))
                            .text_xs()
                            .font_medium()
                            .bg(cx.theme().info.opacity(0.16))
                            .text_color(cx.theme().info)
                            .child(origin_label),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(surface.title.clone()),
                    )
                    .when(
                        is_waiting || is_settled || resolved.effective_status == UiSurfaceStatus::Streaming,
                        |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .rounded_full()
                                    .px_2()
                                    .py(px(1.0))
                                    .text_xs()
                                    .font_medium()
                                    .bg(status_color.opacity(0.14))
                                    .text_color(status_color)
                                    .child(resolved.status_badge()),
                            )
                        },
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(format!("ui-surface-copy-md:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Copy)
                            .tooltip(locale::text(
                                "Copy Markdown",
                                "复制 Markdown",
                                "複製 Markdown",
                            ))
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_markdown.clone(),
                                ));
                            })),
                    )
                    .when(surface.spec.is_some(), |this| {
                        this.child(
                            Button::new(format!("ui-surface-toggle-json:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .label(if show_raw_json {
                                    locale::text("Card", "卡片", "卡片")
                                } else {
                                    "JSON"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let entry = this
                                        .ui_surface_forms
                                        .entry(toggle_json_id.clone())
                                        .or_default();
                                    entry.show_raw_json = !entry.show_raw_json;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(is_settled, |this| {
                        this.child(
                            Button::new(format!("ui-surface-collapse:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronUp)
                                .tooltip(locale::text("Collapse", "收起", "收起"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let entry = this
                                        .ui_surface_forms
                                        .entry(collapse_id.clone())
                                        .or_default();
                                    entry.expanded_after_settled = false;
                                    cx.notify();
                                })),
                        )
                    }),
            );

        let body: AnyElement = if show_raw_json {
            let pretty = surface
                .spec
                .as_ref()
                .and_then(|spec| serde_json::to_string_pretty(spec).ok())
                .unwrap_or_else(|| surface.fallback_markdown.clone());
            div()
                .w_full()
                .min_w_0()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .p_2()
                .text_xs()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(cx.theme().foreground)
                .child(pretty)
                .into_any_element()
        } else if let Some(spec) = &surface.spec {
            self.render_ui_node(
                &surface,
                &spec.root,
                is_waiting,
                resolved.action.as_ref(),
                window,
                cx,
            )
        } else {
            div()
                .w_full()
                .min_w_0()
                .text_sm()
                .line_height(relative(1.5))
                .text_color(cx.theme().foreground)
                .child(surface.fallback_markdown.clone())
                .into_any_element()
        };

        let has_explicit_submit = surface
            .spec
            .as_ref()
            .is_some_and(|spec| !spec.buttons().is_empty());
        let has_inputs = surface
            .spec
            .as_ref()
            .is_some_and(|spec| spec.input_field_count() > 0);
        let needs_default_submit = is_waiting && has_inputs && !has_explicit_submit;

        let dismiss_surface = surface.clone();
        let default_submit_surface = surface.clone();
        let footer = is_waiting.then(|| {
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().border.opacity(0.6))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if surface.interaction == UiInteractionMode::Blocking {
                            locale::text(
                                "Agent is waiting for your input",
                                "Agent 正在等待你的输入",
                                "Agent 正在等待你的輸入",
                            )
                        } else {
                            locale::text(
                                "Interactive card",
                                "交互卡片",
                                "互動卡片",
                            )
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new(format!("ui-surface-dismiss:{surface_id}"))
                                .small()
                                .ghost()
                                .icon(IconName::Close)
                                .label(locale::text("Dismiss", "关闭", "關閉"))
                                .disabled(self.agent_action_pending)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dismiss_ui_surface(
                                        dismiss_surface.clone(),
                                        Some("user_dismissed".to_string()),
                                        cx,
                                    );
                                })),
                        )
                        .when(needs_default_submit, |this| {
                            this.child(
                                Button::new(format!("ui-surface-default-submit:{surface_id}"))
                                    .small()
                                    .primary()
                                    .icon(IconName::Check)
                                    .label(locale::text("Submit", "提交", "提交"))
                                    .disabled(self.agent_action_pending)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.submit_ui_surface(
                                            default_submit_surface.clone(),
                                            Some("submit".to_string()),
                                            Some("Submit".to_string()),
                                            cx,
                                        );
                                    })),
                            )
                        }),
                )
        });

        v_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(border_color)
            .bg(card_bg)
            .p_3()
            .child(header)
            .when_some(surface.subtitle.clone(), |this, subtitle| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .line_height(relative(1.45))
                        .text_color(cx.theme().muted_foreground)
                        .child(subtitle),
                )
            })
            .child(body)
            .when_some(submit_error, |this, err| {
                this.child(
                    div()
                        .w_full()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.45))
                        .bg(cx.theme().danger.opacity(0.08))
                        .px_2p5()
                        .py_1p5()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(err),
                )
            })
            .when_some(footer, |this, footer| this.child(footer))
            .into_any_element()
    }

    fn render_collapsed_ui_surface_row(
        &mut self,
        row: &TimelineRow,
        resolved: &ResolvedUiSurface,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface_id = resolved.payload.surface_id.to_string();
        let status_color = match resolved.effective_status {
            UiSurfaceStatus::Settled => cx.theme().success,
            UiSurfaceStatus::Error => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let status_icon = match resolved.effective_status {
            UiSurfaceStatus::Settled => IconName::CircleCheck,
            UiSurfaceStatus::Error => IconName::CircleX,
            _ => IconName::Dash,
        };
        let summary = resolved.summary_line();
        let expand_id = surface_id.clone();

        h_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border.opacity(0.75))
            .bg(cx.theme().secondary.opacity(0.32))
            .px_2p5()
            .py_1p5()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                let entry = this
                    .ui_surface_forms
                    .entry(expand_id.clone())
                    .or_default();
                entry.expanded_after_settled = true;
                cx.notify();
            }))
            .child(
                Icon::new(status_icon)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(status_color),
            )
            .child(
                div()
                    .flex_none()
                    .rounded_full()
                    .px_1p5()
                    .py(px(1.0))
                    .text_xs()
                    .bg(cx.theme().info.opacity(0.14))
                    .text_color(cx.theme().info)
                    .child(resolved.payload.origin_label.clone()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .text_color(cx.theme().foreground)
                    .child(resolved.payload.title.clone()),
            )
            .when(!summary.is_empty(), |this| {
                this.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("· {summary}")),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_medium()
                    .text_color(status_color)
                    .child(resolved.status_badge()),
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(cx.theme().muted_foreground),
            )
            .into_any_element()
    }

    fn render_ui_node(
        &mut self,
        surface: &UiSurfacePayload,
        node: &UiNode,
        interactive: bool,
        settled_action: Option<&UiSurfaceActionPayload>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface_id = surface.surface_id.as_str();
        match &node.kind {
            UiNodeKind::Stack {
                direction,
                gap,
                children,
            } => {
                let rendered: Vec<AnyElement> = children
                    .iter()
                    .map(|child| {
                        self.render_ui_node(surface, child, interactive, settled_action, window, cx)
                    })
                    .collect();
                let spacing = ui_gap_px(*gap);
                match direction {
                    UiStackDirection::Vertical => v_flex()
                        .w_full()
                        .min_w_0()
                        .gap(px(spacing))
                        .children(rendered)
                        .into_any_element(),
                    UiStackDirection::Horizontal => h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .gap(px(spacing))
                        .children(rendered)
                        .into_any_element(),
                }
            }
            UiNodeKind::Grid {
                columns,
                gap,
                children,
            } => {
                let cols = usize::from((*columns).clamp(1, 4));
                let spacing = ui_gap_px(*gap);
                let mut rows = Vec::new();
                for chunk in children.chunks(cols) {
                    let row_items: Vec<AnyElement> = chunk
                        .iter()
                        .map(|child| {
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(self.render_ui_node(
                                    surface,
                                    child,
                                    interactive,
                                    settled_action,
                                    window,
                                    cx,
                                ))
                                .into_any_element()
                        })
                        .collect();
                    rows.push(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_stretch()
                            .gap(px(spacing))
                            .children(row_items)
                            .into_any_element(),
                    );
                }
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(spacing))
                    .children(rows)
                    .into_any_element()
            }
            UiNodeKind::Section {
                title,
                subtitle,
                children,
            } => {
                let rendered: Vec<AnyElement> = children
                    .iter()
                    .map(|child| {
                        self.render_ui_node(surface, child, interactive, settled_action, window, cx)
                    })
                    .collect();
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.7))
                    .bg(cx.theme().background.opacity(0.55))
                    .p_2p5()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(title.clone()),
                            )
                            .when_some(subtitle.clone(), |this, sub| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(sub),
                                )
                            }),
                    )
                    .children(rendered)
                    .into_any_element()
            }
            UiNodeKind::Divider => div()
                .w_full()
                .h(px(1.0))
                .bg(cx.theme().border.opacity(0.8))
                .into_any_element(),
            UiNodeKind::Text {
                text,
                tone,
                emphasis,
                monospace,
            } => {
                let color = ui_tone_color(*tone, cx);
                let mut el = div()
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .line_height(relative(1.5))
                    .text_color(color);
                if *emphasis {
                    el = el.font_semibold();
                }
                if *monospace {
                    el = el
                        .font_family(cx.theme().mono_font_family.clone())
                        .rounded_md()
                        .bg(cx.theme().secondary)
                        .px_2()
                        .py_1()
                        .text_xs();
                }
                el.child(text.clone()).into_any_element()
            }
            UiNodeKind::Metric {
                label,
                value,
                delta,
                tone,
            } => {
                let tone_color = ui_tone_color(*tone, cx);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .bg(cx.theme().background.opacity(0.65))
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(label.clone()),
                    )
                    .child(
                        h_flex()
                            .items_baseline()
                            .gap_2()
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(value.clone()),
                            )
                            .when_some(delta.clone(), |this, delta_text| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(tone_color)
                                        .child(delta_text),
                                )
                            }),
                    )
                    .into_any_element()
            }
            UiNodeKind::Badge { label, tone } => {
                let tone_color = ui_tone_color(*tone, cx);
                div()
                    .flex_none()
                    .rounded_full()
                    .px_2()
                    .py(px(2.0))
                    .text_xs()
                    .font_medium()
                    .bg(tone_color.opacity(0.14))
                    .text_color(tone_color)
                    .child(label.clone())
                    .into_any_element()
            }
            UiNodeKind::Kv { items } => v_flex()
                .w_full()
                .min_w_0()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border.opacity(0.7))
                .bg(cx.theme().background.opacity(0.5))
                .children(items.iter().enumerate().map(|(idx, item)| {
                    let value_color = item
                        .tone
                        .map(|tone| ui_tone_color(tone, cx))
                        .unwrap_or_else(|| cx.theme().foreground);
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_start()
                        .justify_between()
                        .gap_3()
                        .px_2p5()
                        .py_1p5()
                        .when(idx > 0, |this| {
                            this.border_t_1()
                                .border_color(cx.theme().border.opacity(0.5))
                        })
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(item.key.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_right()
                                .text_xs()
                                .font_medium()
                                .text_color(value_color)
                                .child(item.value.clone()),
                        )
                }))
                .into_any_element(),
            UiNodeKind::Table { columns, rows } => v_flex()
                .w_full()
                .min_w_0()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border.opacity(0.75))
                .overflow_hidden()
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .bg(cx.theme().secondary.opacity(0.75))
                        .px_2p5()
                        .py_1p5()
                        .gap_2()
                        .children(columns.iter().map(|col| {
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().muted_foreground)
                                .child(col.label.clone())
                        })),
                )
                .children(rows.iter().map(|row_cells| {
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .border_t_1()
                        .border_color(cx.theme().border.opacity(0.55))
                        .px_2p5()
                        .py_1p5()
                        .gap_2()
                        .children(columns.iter().enumerate().map(|(col_idx, _)| {
                            let cell = row_cells.get(col_idx).cloned().unwrap_or_default();
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child(cell)
                        }))
                }))
                .into_any_element(),
            UiNodeKind::Callout { title, text, tone } => {
                let tone_color = ui_tone_color(*tone, cx);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(tone_color.opacity(0.35))
                    .border_l_2()
                    .bg(tone_color.opacity(0.08))
                    .px_3()
                    .py_2()
                    .when_some(title.clone(), |this, heading| {
                        this.child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(tone_color)
                                .child(heading),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_sm()
                            .line_height(relative(1.45))
                            .text_color(cx.theme().foreground)
                            .child(text.clone()),
                    )
                    .into_any_element()
            }
            UiNodeKind::FileLink {
                path,
                line,
                end_line,
                label,
            } => {
                let display = label.clone().unwrap_or_else(|| match (line, end_line) {
                    (Some(start), Some(end)) if end > start => format!("{path}:{start}-{end}"),
                    (Some(start), _) => format!("{path}:{start}"),
                    _ => path.clone(),
                });
                let open_path = path.clone();
                Button::new(format!("ui-surface-file:{surface_id}:{}", node.id))
                    .xsmall()
                    .secondary()
                    .icon(IconName::File)
                    .label(display)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_code_file(open_path.clone(), window, cx);
                    }))
                    .into_any_element()
            }
            UiNodeKind::TextInput {
                state_key,
                label,
                description,
                required,
                ..
            } => {
                let key = Self::ui_surface_input_key(surface_id, state_key);
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let recorded_value = settled_action
                    .and_then(|a| a.values.get(state_key))
                    .map(format_json_value)
                    .or_else(|| {
                        self.ui_surface_forms
                            .get(surface_id)
                            .map(|f| f.string_value(state_key))
                    })
                    .unwrap_or_default();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(render_field_label(label, *required, cx))
                    .when_some(description.clone(), |this, desc| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(desc),
                        )
                    })
                    .child(if interactive {
                        if let Some(input_entity) = self.ui_surface_inputs.get(&key) {
                            match input_entity {
                                UiSurfaceInputEntity::Single(entity) => {
                                    Input::new(entity).small().into_any_element()
                                }
                                UiSurfaceInputEntity::Multi(entity) => Textarea::new(entity)
                                    .small()
                                    .w_full()
                                    .h(px(72.0))
                                    .into_any_element(),
                            }
                        } else {
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(recorded_value)
                                .into_any_element()
                        }
                    } else {
                        div()
                            .w_full()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.6))
                            .bg(cx.theme().secondary.opacity(0.4))
                            .px_2p5()
                            .py_1p5()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(if recorded_value.is_empty() {
                                "—".to_string()
                            } else {
                                recorded_value
                            })
                            .into_any_element()
                    })
                    .when_some(field_error, |this, err| {
                        this.child(div().text_xs().text_color(cx.theme().danger).child(err))
                    })
                    .into_any_element()
            }
            UiNodeKind::Select {
                state_key,
                label,
                description,
                options,
                required,
                ..
            } => {
                let selected_val = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.string_value(state_key))
                        .unwrap_or_default()
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .map(format_json_value)
                        .unwrap_or_default()
                };
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let surface_id_owned = surface_id.to_string();
                let key_owned = state_key.clone();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(render_field_label(label, *required, cx))
                    .when_some(description.clone(), |this, desc| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(desc),
                        )
                    })
                    .child(h_flex().w_full().min_w_0().flex_wrap().gap_1p5().children(
                        options.iter().enumerate().map(|(idx, opt)| {
                            let is_selected = selected_val == opt.value;
                            let sid = surface_id_owned.clone();
                            let sk = key_owned.clone();
                            let val = opt.value.clone();
                            let btn = Button::new(format!(
                                "ui-surface-select:{surface_id}:{state_key}:{idx}"
                            ))
                            .small()
                            .disabled(!interactive || self.agent_action_pending)
                            .label(opt.label.clone());
                            let btn = if is_selected {
                                btn.primary().icon(IconName::Check)
                            } else {
                                btn.secondary()
                            };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                let form = this
                                    .ui_surface_forms
                                    .entry(sid.clone())
                                    .or_default();
                                form.set_string(sk.clone(), val.clone());
                                cx.notify();
                            }))
                        }),
                    ))
                    .when_some(field_error, |this, err| {
                        this.child(div().text_xs().text_color(cx.theme().danger).child(err))
                    })
                    .into_any_element()
            }
            UiNodeKind::CheckboxGroup {
                state_key,
                label,
                description,
                options,
                required,
                ..
            } => {
                let checked_values: Vec<String> = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.selected_array(state_key))
                        .unwrap_or_default()
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let surface_id_owned = surface_id.to_string();
                let key_owned = state_key.clone();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(render_field_label(label, *required, cx))
                    .when_some(description.clone(), |this, desc| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(desc),
                        )
                    })
                    .child(h_flex().w_full().min_w_0().flex_wrap().gap_1p5().children(
                        options.iter().enumerate().map(|(idx, opt)| {
                            let is_checked = checked_values.iter().any(|v| v == &opt.value);
                            let sid = surface_id_owned.clone();
                            let sk = key_owned.clone();
                            let val = opt.value.clone();
                            let btn = Button::new(format!(
                                "ui-surface-check:{surface_id}:{state_key}:{idx}"
                            ))
                            .small()
                            .disabled(!interactive || self.agent_action_pending)
                            .label(opt.label.clone());
                            let btn = if is_checked {
                                btn.primary().icon(IconName::Check)
                            } else {
                                btn.secondary()
                            };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                let form = this
                                    .ui_surface_forms
                                    .entry(sid.clone())
                                    .or_default();
                                form.toggle_checkbox(&sk, &val);
                                cx.notify();
                            }))
                        }),
                    ))
                    .when_some(field_error, |this, err| {
                        this.child(div().text_xs().text_color(cx.theme().danger).child(err))
                    })
                    .into_any_element()
            }
            UiNodeKind::Button {
                action_id,
                label,
                kind,
                ..
            } => {
                let surface_clone = surface.clone();
                let aid = action_id.clone();
                let lbl = label.clone();
                let btn = Button::new(format!(
                    "ui-surface-btn:{surface_id}:{}:{action_id}",
                    node.id
                ))
                .small()
                .label(label.clone())
                .disabled(!interactive || self.agent_action_pending);
                let btn = match kind {
                    UiButtonKind::Primary => btn.primary(),
                    UiButtonKind::Secondary => btn.secondary(),
                    UiButtonKind::Danger => btn.danger(),
                    UiButtonKind::Ghost => btn.ghost(),
                };
                btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.submit_ui_surface(
                        surface_clone.clone(),
                        Some(aid.clone()),
                        Some(lbl.clone()),
                        cx,
                    );
                }))
                .into_any_element()
            }
        }
    }
}

fn collect_text_inputs(node: &UiNode, out: &mut Vec<(String, Option<String>, bool)>) {
    match &node.kind {
        UiNodeKind::Stack { children, .. }
        | UiNodeKind::Grid { children, .. }
        | UiNodeKind::Section { children, .. } => {
            for child in children {
                collect_text_inputs(child, out);
            }
        }
        UiNodeKind::TextInput {
            state_key,
            placeholder,
            multiline,
            ..
        } => {
            out.push((state_key.clone(), placeholder.clone(), *multiline));
        }
        _ => {}
    }
}

fn ui_gap_px(gap: UiGap) -> f32 {
    match gap {
        UiGap::Xs => 4.0,
        UiGap::Sm => 8.0,
        UiGap::Md => 12.0,
        UiGap::Lg => 16.0,
    }
}

fn ui_tone_color(tone: UiSemanticTone, cx: &Context<VibexWorkbench>) -> gpui::Hsla {
    match tone {
        UiSemanticTone::Neutral => cx.theme().foreground,
        UiSemanticTone::Accent => cx.theme().info,
        UiSemanticTone::Success => cx.theme().success,
        UiSemanticTone::Warning => cx.theme().warning,
        UiSemanticTone::Danger => cx.theme().danger,
    }
}

fn render_field_label(label: &str, required: bool, cx: &Context<VibexWorkbench>) -> AnyElement {
    h_flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(SharedString::from(label.to_string())),
        )
        .when(required, |this| {
            this.child(div().text_xs().text_color(cx.theme().danger).child("*"))
        })
        .into_any_element()
}

fn format_json_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(format_json_value)
            .collect::<Vec<_>>()
            .join(", "),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[allow(dead_code)]
fn _unused_map_guard(_: &BTreeMap<String, serde_json::Value>) {}
