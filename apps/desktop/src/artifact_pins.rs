//! Figma-style 7-state spatial comment pins, version history switcher, and
//! batch review comments tray for Vibex Artifacts (`UiSurface`).
//!
//! Pairs the framework-neutral domain model in [`vibex_ui::artifact_review`]
//! with GPUI overlays, [`crate::glide_fill`] row tracking, and
//! [`crate::undo_toast`] optimistic deletion recovery.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Context, ElementId, Entity, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, ElementExt as _, Icon, IconName, Sizable as _,
    StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use vibex_core::{UiSurfacePayload, unix_timestamp_ms};
use vibex_ui::{
    ArtifactCommentPin, ArtifactPinDisplayItem, ArtifactPinState, DEFAULT_PIN_CLUSTER_RADIUS_PCT,
    UiSurfaceRevisionEntry, cluster_artifact_pins, format_artifact_pin_batch_prompt,
    mark_pins_working_for_dispatch, reconcile_pins_on_new_revision,
    summarize_ui_surface_revision_delta,
};

use crate::{glide_fill, locale};

/// Active interaction mode for an opened Agent Canvas (`Preview`, `Comment`, or `Edit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CanvasViewMode {
    #[default]
    Preview,
    Comment,
    Edit,
}

/// Responsive viewport width preset for Agent Canvas previews.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CanvasViewportPreset {
    #[default]
    Fill,
    Desktop,
    Tablet,
    Mobile,
}

impl CanvasViewportPreset {
    pub(crate) const ALL: [Self; 4] = [Self::Fill, Self::Desktop, Self::Tablet, Self::Mobile];

    pub(crate) const fn width_px(self) -> Option<f32> {
        match self {
            Self::Fill => None,
            Self::Desktop => Some(1280.0),
            Self::Tablet => Some(768.0),
            Self::Mobile => Some(390.0),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Fill => locale::text("Fill", "自适应", "自適應"),
            Self::Desktop => locale::text("Desktop", "桌面", "桌面"),
            Self::Tablet => locale::text("Tablet", "平板", "平板"),
            Self::Mobile => locale::text("Mobile", "手机", "手機"),
        }
    }

    pub(crate) fn menu_label(self) -> &'static str {
        match self {
            Self::Fill => locale::text("Fill Width", "自适应宽度", "自適應寬度"),
            Self::Desktop => locale::text("Desktop · 1280px", "桌面端 · 1280px", "桌面端 · 1280px"),
            Self::Tablet => locale::text("Tablet · 768px", "平板端 · 768px", "平板端 · 768px"),
            Self::Mobile => locale::text("Mobile · 390px", "手机端 · 390px", "手機端 · 390px"),
        }
    }

    pub(crate) const fn icon_path(self) -> &'static str {
        match self {
            Self::Fill | Self::Desktop => "icons/vibex/monitor.svg",
            Self::Tablet => "icons/vibex/laptop.svg",
            Self::Mobile => "icons/vibex/smartphone.svg",
        }
    }
}

/// User-controlled height setting for an inline Agent Canvas viewport.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) enum CanvasHeightPreset {
    #[default]
    Auto,
    Compact,
    Balanced,
    Tall,
    Custom(f32),
}

impl CanvasHeightPreset {
    pub(crate) const MIN_PX: f32 = 240.0;
    pub(crate) const MAX_PX: f32 = 960.0;
    pub(crate) const STEP_PX: f32 = 80.0;

    pub(crate) fn resolve(self, auto_height_px: f32) -> f32 {
        match self {
            Self::Auto => auto_height_px.clamp(Self::MIN_PX, Self::MAX_PX),
            Self::Compact => 340.0,
            Self::Balanced => 520.0,
            Self::Tall => 720.0,
            Self::Custom(h) => h.clamp(Self::MIN_PX, Self::MAX_PX),
        }
    }

    pub(crate) fn step_up(current_px: f32) -> Self {
        Self::Custom((current_px + Self::STEP_PX).clamp(Self::MIN_PX, Self::MAX_PX))
    }

    pub(crate) fn step_down(current_px: f32) -> Self {
        Self::Custom((current_px - Self::STEP_PX).clamp(Self::MIN_PX, Self::MAX_PX))
    }

    pub(crate) fn label(self, resolved_px: f32) -> String {
        match self {
            Self::Auto => locale::text("Auto", "自动", "自動").to_string(),
            _ => format!("{}px", resolved_px.round() as u32),
        }
    }
}

/// Preview color-scheme override for inspecting Agent Canvas light/dark adaptation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CanvasThemeOverride {
    #[default]
    Auto,
    Light,
    Dark,
}

impl CanvasThemeOverride {
    pub(crate) const fn resolve_is_dark(self, host_is_dark: bool) -> bool {
        match self {
            Self::Auto => host_is_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }

    pub(crate) const fn next(self) -> Self {
        match self {
            Self::Auto => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::Auto,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Auto => locale::text("Theme: Auto", "主题：跟随", "主題：跟隨"),
            Self::Light => locale::text("Theme: Light", "主题：浅色", "主題：淺色"),
            Self::Dark => locale::text("Theme: Dark", "主题：深色", "主題：深色"),
        }
    }
}

/// Per-surface live HTML edit session state.
#[derive(Debug, Clone, Default)]
pub(crate) struct CanvasEditSession {
    pub revision: u32,
    pub original_html: String,
    pub applied_html: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
}

/// Per-surface Agent Canvas studio controls (mode, viewport sizing, theme
/// preview override, and live HTML editing state).
#[derive(Debug, Clone, Default)]
pub(crate) struct CanvasStudioState {
    pub mode: CanvasViewMode,
    pub viewport: CanvasViewportPreset,
    pub height: CanvasHeightPreset,
    pub theme_override: CanvasThemeOverride,
    pub edit: Option<CanvasEditSession>,
}

/// Stateful per-surface store of spatial comment pins, last-painted card
/// bounds used to convert click coordinates into normalized `(x_pct, y_pct)`,
/// and per-surface Agent Canvas studio controls.
#[derive(Debug, Default)]
pub(crate) struct ArtifactPinStore {
    pins_by_surface: BTreeMap<String, Vec<ArtifactCommentPin>>,
    next_number_by_surface: BTreeMap<String, u32>,
    next_id_seq: u64,
    surface_bounds: Rc<RefCell<BTreeMap<String, Bounds<Pixels>>>>,
    studio_by_surface: BTreeMap<String, CanvasStudioState>,
}

impl ArtifactPinStore {
    pub(crate) fn studio(&self, surface_id: &str) -> CanvasStudioState {
        self.studio_by_surface
            .get(surface_id)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn studio_mut(&mut self, surface_id: &str) -> &mut CanvasStudioState {
        self.studio_by_surface
            .entry(surface_id.to_string())
            .or_default()
    }

    pub(crate) fn applied_html_override(&self, surface_id: &str, revision: u32) -> Option<&str> {
        let edit = self.studio_by_surface.get(surface_id)?.edit.as_ref()?;
        if edit.revision == revision {
            edit.applied_html.as_deref()
        } else {
            None
        }
    }

    pub(crate) fn pins(&self, surface_id: &str) -> &[ArtifactCommentPin] {
        self.pins_by_surface
            .get(surface_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(crate) fn open_count(&self, surface_id: &str) -> usize {
        self.pins(surface_id)
            .iter()
            .filter(|pin| pin.state.is_open())
            .count()
    }

    #[cfg(test)]
    pub(crate) fn sendable_count(&self, surface_id: &str) -> usize {
        self.pins(surface_id)
            .iter()
            .filter(|pin| pin.state.is_sendable() && !pin.comment.trim().is_empty())
            .count()
    }

    pub(crate) fn bounds_cell(&self) -> Rc<RefCell<BTreeMap<String, Bounds<Pixels>>>> {
        self.surface_bounds.clone()
    }

    pub(crate) fn bounds(&self, surface_id: &str) -> Option<Bounds<Pixels>> {
        self.surface_bounds.borrow().get(surface_id).copied()
    }

    pub(crate) fn drop_pin(
        &mut self,
        surface_id: &str,
        revision: u32,
        x_pct: f32,
        y_pct: f32,
        region_label: Option<String>,
        now_ms: i64,
    ) -> ArtifactCommentPin {
        let (x_pct, y_pct) = ArtifactCommentPin::clamped_coords(x_pct, y_pct);
        let num_slot = self
            .next_number_by_surface
            .entry(surface_id.to_string())
            .or_insert(0);
        *num_slot = num_slot.saturating_add(1);
        let number = *num_slot;

        self.next_id_seq = self.next_id_seq.saturating_add(1);
        let pin = ArtifactCommentPin {
            id: format!("pin-{}-{}", surface_id, self.next_id_seq),
            number,
            surface_id: surface_id.to_string(),
            anchor_revision: revision,
            x_pct,
            y_pct,
            region_label,
            comment: String::new(),
            state: ArtifactPinState::Draft,
            agent_label: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        self.pins_by_surface
            .entry(surface_id.to_string())
            .or_default()
            .push(pin.clone());
        pin
    }

    pub(crate) fn pin(&self, surface_id: &str, pin_id: &str) -> Option<&ArtifactCommentPin> {
        self.pins(surface_id).iter().find(|pin| pin.id == pin_id)
    }

    pub(crate) fn update_comment(
        &mut self,
        surface_id: &str,
        pin_id: &str,
        comment: String,
        now_ms: i64,
    ) -> bool {
        let Some(pins) = self.pins_by_surface.get_mut(surface_id) else {
            return false;
        };
        let Some(pin) = pins.iter_mut().find(|pin| pin.id == pin_id) else {
            return false;
        };
        let trimmed = comment.trim().to_string();
        pin.comment = trimmed;
        if !pin.comment.is_empty() && pin.state == ArtifactPinState::Outdated {
            pin.state = ArtifactPinState::Draft;
        }
        pin.updated_at_ms = now_ms;
        true
    }

    pub(crate) fn toggle_resolved(
        &mut self,
        surface_id: &str,
        pin_id: &str,
        now_ms: i64,
    ) -> Option<ArtifactPinState> {
        let pins = self.pins_by_surface.get_mut(surface_id)?;
        let pin = pins.iter_mut().find(|pin| pin.id == pin_id)?;
        pin.state = if pin.state == ArtifactPinState::Resolved {
            ArtifactPinState::Draft
        } else {
            ArtifactPinState::Resolved
        };
        pin.updated_at_ms = now_ms;
        Some(pin.state)
    }

    pub(crate) fn remove_pin(
        &mut self,
        surface_id: &str,
        pin_id: &str,
    ) -> Option<(usize, ArtifactCommentPin)> {
        let pins = self.pins_by_surface.get_mut(surface_id)?;
        let idx = pins.iter().position(|pin| pin.id == pin_id)?;
        let removed = pins.remove(idx);
        Some((idx, removed))
    }

    pub(crate) fn restore_pin(&mut self, index: usize, pin: ArtifactCommentPin) {
        let pins = self
            .pins_by_surface
            .entry(pin.surface_id.clone())
            .or_default();
        if pins.iter().any(|existing| existing.id == pin.id) {
            return;
        }
        let insert_at = index.min(pins.len());
        pins.insert(insert_at, pin);
    }

    pub(crate) fn reconcile_revision(
        &mut self,
        surface_id: &str,
        latest_revision: u32,
        now_ms: i64,
    ) -> usize {
        let Some(pins) = self.pins_by_surface.get_mut(surface_id) else {
            return 0;
        };
        reconcile_pins_on_new_revision(pins, latest_revision, now_ms)
    }

    pub(crate) fn dispatch_pending_pins(
        &mut self,
        surface_id: &str,
        surface_title: &str,
        revision: u32,
        agent_label: Option<String>,
        now_ms: i64,
    ) -> Option<(usize, String)> {
        let pins = self.pins_by_surface.get_mut(surface_id)?;
        let dispatched = mark_pins_working_for_dispatch(pins, agent_label, now_ms);
        if dispatched.is_empty() {
            return None;
        }
        let prompt =
            format_artifact_pin_batch_prompt(surface_title, surface_id, revision, &dispatched);
        Some((dispatched.len(), prompt))
    }
}

pub(crate) fn localized_pin_state_label(state: ArtifactPinState) -> &'static str {
    locale::text(state.label_en(), state.label_zh_cn(), state.label_zh_tw())
}

pub(crate) fn pin_state_colors<V>(state: ArtifactPinState, cx: &Context<V>) -> (Hsla, Hsla) {
    match state {
        ArtifactPinState::Draft | ArtifactPinState::Queued => {
            (cx.theme().primary, cx.theme().primary_foreground)
        }
        ArtifactPinState::Working => (cx.theme().info, cx.theme().background),
        ArtifactPinState::Changed => (cx.theme().success, cx.theme().background),
        ArtifactPinState::NeedsReply => (cx.theme().warning, cx.theme().background),
        ArtifactPinState::Resolved => (cx.theme().muted, cx.theme().muted_foreground),
        ArtifactPinState::Outdated => (cx.theme().secondary, cx.theme().muted_foreground),
    }
}

/// Renders the compact version switcher bar (`v1 | v2 | ...`), optional
/// read-only history banner, and toggleable revision delta summary.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_version_switcher_bar<V: 'static>(
    surface_id: &str,
    revisions: &[UiSurfaceRevisionEntry],
    viewed_revision: u32,
    show_delta: bool,
    on_select_revision: impl Fn(u32, &mut V, &mut Context<V>) + Clone + 'static,
    on_toggle_delta: impl Fn(&mut V, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if revisions.len() <= 1 {
        return None;
    }
    let latest_rev = revisions
        .last()
        .map(|entry| entry.revision)
        .unwrap_or(viewed_revision);
    let viewing_history = viewed_revision < latest_rev;
    let viewed_idx = revisions
        .iter()
        .position(|entry| entry.revision == viewed_revision)
        .unwrap_or_else(|| revisions.len().saturating_sub(1));
    let delta = if viewed_idx > 0 {
        Some(summarize_ui_surface_revision_delta(
            &revisions[viewed_idx - 1].payload,
            &revisions[viewed_idx].payload,
        ))
    } else {
        None
    };

    let mut pills = h_flex().items_center().gap_1().flex_wrap();
    for entry in revisions {
        let rev = entry.revision;
        let is_selected = rev == viewed_revision;
        let on_select = on_select_revision.clone();
        pills = pills.child(
            div()
                .id(ElementId::Name(
                    format!("artifact-rev-pill:{surface_id}:v{rev}").into(),
                ))
                .cursor_pointer()
                .px_2()
                .py(px(2.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(if is_selected {
                    cx.theme().primary.opacity(0.6)
                } else {
                    cx.theme().border.opacity(0.65)
                })
                .bg(if is_selected {
                    cx.theme().primary.opacity(0.14)
                } else {
                    cx.theme().background.opacity(0.6)
                })
                .text_xs()
                .font_medium()
                .text_color(if is_selected {
                    cx.theme().primary
                } else {
                    cx.theme().muted_foreground
                })
                .child(format!("v{rev}"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_select(rev, this, cx);
                })),
        );
    }

    let on_return_latest = on_select_revision;
    let bar = v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(if viewing_history {
                    cx.theme().warning.opacity(0.45)
                } else {
                    cx.theme().border.opacity(0.6)
                })
                .bg(if viewing_history {
                    cx.theme().warning.opacity(0.08)
                } else {
                    cx.theme().secondary.opacity(0.35)
                })
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::default()
                                .path("icons/vibex/layers.svg")
                                .size(px(13.0))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text("Versions", "版本历史", "版本歷史")),
                        )
                        .child(pills),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .when(delta.is_some(), |this| {
                            let on_toggle = on_toggle_delta.clone();
                            this.child(
                                Button::new(format!("artifact-rev-delta:{surface_id}"))
                                    .xsmall()
                                    .ghost()
                                    .label(if show_delta {
                                        locale::text("Hide changes", "收起变更", "收合變更")
                                    } else {
                                        locale::text("Changes", "变更摘要", "變更摘要")
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        on_toggle(this, cx);
                                    })),
                            )
                        })
                        .when(viewing_history, |this| {
                            let on_latest = on_return_latest.clone();
                            this.child(
                                Button::new(format!("artifact-rev-latest:{surface_id}"))
                                    .xsmall()
                                    .primary()
                                    .label(locale::text(
                                        "Return to latest",
                                        "回到最新版",
                                        "回到最新版",
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        on_latest(latest_rev, this, cx);
                                    })),
                            )
                        }),
                ),
        )
        .when(viewing_history, |this| {
            this.child(
                div()
                    .w_full()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .bg(cx.theme().warning.opacity(0.08))
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(format!(
                        "{} v{viewed_revision} · {}",
                        locale::text(
                            "Viewing historical snapshot",
                            "正在查看历史快照",
                            "正在檢視歷史快照",
                        ),
                        locale::text(
                            "Read-only — switch to latest to drop new pins",
                            "只读模式 — 切回最新版可继续插图钉批注",
                            "唯讀模式 — 切回最新版可繼續插圖釘批註",
                        )
                    )),
            )
        })
        .when(show_delta, |this| {
            this.when_some(delta.clone(), |this, delta| {
                let mut list = v_flex()
                    .w_full()
                    .px_2p5()
                    .py_2()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.6))
                    .bg(cx.theme().background.opacity(0.75))
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(format!(
                                "v{} -> v{}",
                                delta.from_revision, delta.to_revision
                            )),
                    );
                for bullet in delta.bullets {
                    list = list.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("• {bullet}")),
                    );
                }
                this.child(list)
            })
        });

    Some(bar.into_any_element())
}

/// Renders the spatial pin overlay layer over an artifact body.
///
/// When `pin_mode` is active (and not viewing historical snapshots), clicks
/// anywhere on the overlay drop a numbered comment pin at that normalized
/// `(x_pct, y_pct)` point. Existing pins render as crisp numbered badges with
/// 7-state semantic tones (and a green check badge for `Changed`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_pin_overlay<V: 'static>(
    surface_id: &str,
    pins: &[ArtifactCommentPin],
    pin_mode: bool,
    active_pin_id: Option<&str>,
    on_drop_pin: impl Fn(Point<Pixels>, &mut V, &mut Window, &mut Context<V>) + 'static,
    on_select_pin: impl Fn(String, &mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if !pin_mode && pins.is_empty() {
        return None;
    }

    let items = cluster_artifact_pins(pins, DEFAULT_PIN_CLUSTER_RADIUS_PCT);
    let mut overlay = div()
        .id(ElementId::Name(
            format!("artifact-pin-overlay:{surface_id}").into(),
        ))
        .absolute()
        .inset_0()
        .when(pin_mode, |this| {
            this.cursor_crosshair()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().primary.opacity(0.45))
                .bg(cx.theme().primary.opacity(0.03))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        on_drop_pin(event.position, this, window, cx);
                    }),
                )
        });

    if pin_mode {
        overlay = overlay.child(
            div()
                .absolute()
                .top_2()
                .right_2()
                .px_2()
                .py(px(3.0))
                .rounded_full()
                .bg(cx.theme().primary)
                .text_color(cx.theme().primary_foreground)
                .text_xs()
                .font_medium()
                .child(locale::text(
                    "Click canvas to drop a pin",
                    "点击画面任意位置插图钉",
                    "點擊畫面任意位置插圖釘",
                )),
        );
    }

    for item in items {
        match item {
            ArtifactPinDisplayItem::Single(pin) => {
                let is_active = active_pin_id == Some(pin.id.as_str());
                let (bg, fg) = pin_state_colors(pin.state, cx);
                let pin_id = pin.id.clone();
                let on_select = on_select_pin.clone();
                let label = if pin.state == ArtifactPinState::Resolved {
                    "✓".to_string()
                } else {
                    pin.number.to_string()
                };
                overlay = overlay.child(
                    div()
                        .id(ElementId::Name(
                            format!("artifact-pin-badge:{surface_id}:{}", pin.id).into(),
                        ))
                        .absolute()
                        .left(relative(pin.x_pct))
                        .top(relative(pin.y_pct))
                        .ml(px(-12.0))
                        .mt(px(-12.0))
                        .size(px(24.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .bg(bg)
                        .text_color(fg)
                        .text_xs()
                        .font_semibold()
                        .border_2()
                        .border_color(if is_active {
                            cx.theme().ring
                        } else {
                            cx.theme().background
                        })
                        .shadow_sm()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            on_select(pin_id.clone(), this, window, cx);
                        }))
                        .child(label)
                        .when(pin.state == ArtifactPinState::Changed, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .top(px(-3.0))
                                    .right(px(-3.0))
                                    .size(px(10.0))
                                    .rounded_full()
                                    .bg(cx.theme().success)
                                    .border_1()
                                    .border_color(cx.theme().background),
                            )
                        }),
                );
            }
            ArtifactPinDisplayItem::Cluster { x_pct, y_pct, pins } => {
                let first_id = pins.first().map(|p| p.id.clone()).unwrap_or_default();
                let count = pins.len();
                let on_select = on_select_pin.clone();
                overlay = overlay.child(
                    div()
                        .id(ElementId::Name(
                            format!("artifact-pin-cluster:{surface_id}:{first_id}").into(),
                        ))
                        .absolute()
                        .left(relative(x_pct))
                        .top(relative(y_pct))
                        .ml(px(-14.0))
                        .mt(px(-12.0))
                        .px_1p5()
                        .h(px(24.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .bg(cx.theme().primary)
                        .text_color(cx.theme().primary_foreground)
                        .text_xs()
                        .font_semibold()
                        .border_2()
                        .border_color(cx.theme().background)
                        .shadow_sm()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            on_select(first_id.clone(), this, window, cx);
                        }))
                        .child(format!("+{count}")),
                );
            }
        }
    }

    Some(overlay.into_any_element())
}

/// Renders the GlideFill-powered spatial comments tray below the artifact body,
/// including inline comment editing for the active pin, resolve/delete actions
/// (wired to Undo toast by the host), and the batch CTA `"Send N annotations to Agent"`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_pin_comments_tray<V: 'static>(
    surface: &UiSurfacePayload,
    pins: &[ArtifactCommentPin],
    active_pin_id: Option<&str>,
    pin_input: &Entity<InputState>,
    on_select_pin: impl Fn(String, &mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    on_save_active_comment: impl Fn(String, &mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    on_toggle_resolve: impl Fn(String, &mut V, &mut Context<V>) + Clone + 'static,
    on_delete_pin: impl Fn(String, &mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    on_dispatch_batch: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if pins.is_empty() {
        return None;
    }

    let surface_id = surface.surface_id.to_string();
    let track_key = format!("artifact-pin-tray-hover:{surface_id}");
    let owner = cx.entity_id();
    let hover_wash = glide_fill::glide_surface_color(cx);
    let sendable_count = pins
        .iter()
        .filter(|pin| pin.state.is_sendable() && !pin.comment.trim().is_empty())
        .count();

    let mut list = v_flex()
        .id(ElementId::Name(
            format!("artifact-pin-tray-list:{surface_id}").into(),
        ))
        .relative()
        .w_full()
        .min_w_0()
        .gap_1()
        .on_hover(glide_fill::glide_container_listener(
            owner,
            track_key.clone(),
        ))
        .child(glide_fill::glide_backdrop(
            track_key.clone(),
            hover_wash,
            false,
        ));

    for pin in pins {
        let is_active = active_pin_id == Some(pin.id.as_str());
        let (badge_bg, badge_fg) = pin_state_colors(pin.state, cx);
        let row_key = pin.id.clone();
        let select_id = pin.id.clone();
        let save_id = pin.id.clone();
        let resolve_id = pin.id.clone();
        let delete_id = pin.id.clone();
        let on_select = on_select_pin.clone();
        let on_save = on_save_active_comment.clone();
        let on_resolve = on_toggle_resolve.clone();
        let on_delete = on_delete_pin.clone();
        let x_pct = (pin.x_pct * 100.0).round() as u32;
        let y_pct = (pin.y_pct * 100.0).round() as u32;

        let mut row = v_flex()
            .id(ElementId::Name(
                format!("artifact-pin-row:{surface_id}:{}", pin.id).into(),
            ))
            .w_full()
            .min_w_0()
            .gap_1p5()
            .px_2()
            .py_1p5()
            .rounded(px(8.0))
            .when(is_active, |this| {
                this.bg(cx.theme().primary.opacity(0.08))
                    .border_1()
                    .border_color(cx.theme().primary.opacity(0.35))
            })
            .on_hover(glide_fill::glide_row_listener(
                owner,
                track_key.clone(),
                row_key.clone(),
                is_active,
            ))
            .on_prepaint(glide_fill::glide_row_prepaint(
                track_key.clone(),
                row_key,
                8.0,
                is_active,
            ))
            .child(
                h_flex()
                    .id(ElementId::Name(
                        format!("artifact-pin-row-btn:{surface_id}:{}", pin.id).into(),
                    ))
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        on_select(select_id.clone(), this, window, cx);
                    }))
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(20.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(badge_bg)
                                    .text_color(badge_fg)
                                    .text_xs()
                                    .font_semibold()
                                    .child(pin.number.to_string()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_xs()
                                    .text_color(if pin.comment.trim().is_empty() {
                                        cx.theme().muted_foreground
                                    } else {
                                        cx.theme().foreground
                                    })
                                    .child(if pin.comment.trim().is_empty() {
                                        SharedString::from(locale::text(
                                            "Click to write feedback for this pin",
                                            "点击填写这条图钉批注",
                                            "點擊填寫這條圖釘批註",
                                        ))
                                    } else {
                                        SharedString::from(pin.comment.clone())
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(badge_bg.opacity(0.16))
                                    .text_color(if pin.state == ArtifactPinState::Resolved {
                                        cx.theme().muted_foreground
                                    } else {
                                        badge_bg
                                    })
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .child(localized_pin_state_label(pin.state)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{x_pct}%,{y_pct}%")),
                            )
                            .child(
                                Button::new(format!(
                                    "artifact-pin-resolve:{surface_id}:{}",
                                    pin.id
                                ))
                                .xsmall()
                                .ghost()
                                .icon(IconName::Check)
                                .tooltip(if pin.state == ArtifactPinState::Resolved {
                                    locale::text("Reopen pin", "重新打开批注", "重新開啟批註")
                                } else {
                                    locale::text("Resolve pin", "标记已解决", "標記已解決")
                                })
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        on_resolve(resolve_id.clone(), this, cx);
                                    },
                                )),
                            )
                            .child(
                                Button::new(format!("artifact-pin-delete:{surface_id}:{}", pin.id))
                                    .xsmall()
                                    .ghost()
                                    .icon(
                                        Icon::default()
                                            .path("icons/vibex/trash-2.svg")
                                            .size(px(13.0)),
                                    )
                                    .tooltip(locale::text("Remove pin", "删除图钉", "刪除圖釘"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        on_delete(delete_id.clone(), this, window, cx);
                                    })),
                            ),
                    ),
            );

        if is_active {
            row = row.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .pl(px(28.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(pin_input).small()),
                    )
                    .child(
                        Button::new(format!("artifact-pin-save:{surface_id}:{}", pin.id))
                            .xsmall()
                            .primary()
                            .label(locale::text("Save", "保存", "儲存"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                on_save(save_id.clone(), this, window, cx);
                            })),
                    ),
            );
        }

        list = list.child(row);
    }

    let send_label = if sendable_count > 0 {
        format!(
            "{} ({sendable_count})",
            locale::text(
                "Send annotations to Agent",
                "发送批注给 Agent 改稿",
                "傳送批註給 Agent 改稿",
            )
        )
    } else {
        locale::text(
            "Add comment text to send",
            "填写批注内容后可发送",
            "填寫批註內容後可傳送",
        )
        .to_string()
    };

    Some(
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.65))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::default()
                                    .path("icons/vibex/pin-filled.svg")
                                    .size(px(13.0))
                                    .text_color(cx.theme().primary),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(format!(
                                        "{} ({})",
                                        locale::text("Spatial annotations", "画面批注", "畫面批註"),
                                        pins.len()
                                    )),
                            ),
                    )
                    .child(
                        Button::new(format!("artifact-pin-send-batch:{surface_id}"))
                            .xsmall()
                            .primary()
                            .disabled(sendable_count == 0)
                            .icon(Icon::default().path("icons/vibex/send.svg").size(px(12.0)))
                            .label(send_label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                on_dispatch_batch(this, window, cx);
                            })),
                    ),
            )
            .child(list)
            .into_any_element(),
    )
}

/// Converts a mouse click position inside `bounds` into clamped normalized
/// `(x_pct, y_pct)` coordinates.
pub(crate) fn normalized_pin_position(
    position: gpui::Point<Pixels>,
    bounds: Option<Bounds<Pixels>>,
) -> (f32, f32) {
    let Some(bounds) = bounds else {
        return (0.5, 0.5);
    };
    let width = f32::from(bounds.size.width).max(1.0);
    let height = f32::from(bounds.size.height).max(1.0);
    let rel_x = (f32::from(position.x) - f32::from(bounds.origin.x)) / width;
    let rel_y = (f32::from(position.y) - f32::from(bounds.origin.y)) / height;
    ArtifactCommentPin::clamped_coords(rel_x, rel_y)
}

/// Strips Vibex's injected sandbox envelope (`<meta http-equiv="Content-Security-Policy">`,
/// `<style id="vibex-theme-tokens">...</style>`, and `<script id="vibex-bridge">...</script>`)
/// so users edit clean, readable HTML/CSS/JS while re-application wraps it back
/// through the strict sandbox builder.
pub(crate) fn extract_editable_canvas_html(sandboxed_html: &str) -> String {
    let mut cleaned = strip_tagged_block(
        sandboxed_html,
        "<style id=\"vibex-theme-tokens\"",
        "</style>",
    );
    cleaned = strip_tagged_block(&cleaned, "<script id=\"vibex-bridge\"", "</script>");

    // Remove the injected CSP/viewport/charset boilerplate inside `<head>` if present,
    // keeping any author-written `<style>`, `<script>`, or body markup intact.
    let mut filtered_lines = Vec::new();
    for line in cleaned.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("<meta http-equiv=\"content-security-policy\"")
            || lower == "<meta charset=\"utf-8\">"
            || lower == "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">"
        {
            continue;
        }
        filtered_lines.push(line);
    }
    let joined = filtered_lines.join("\n");
    let trimmed = joined.trim();

    // Collapse an empty `<head>\n</head>` block when the author only wrote body markup.
    let lower = trimmed.to_ascii_lowercase();
    if let (Some(h_start), Some(h_end)) = (lower.find("<head>"), lower.find("</head>")) {
        let inner = trimmed[h_start + "<head>".len()..h_end].trim();
        let only_title = inner.to_ascii_lowercase().starts_with("<title>")
            && inner.to_ascii_lowercase().ends_with("</title>")
            && !inner["<title>".len()..inner.len() - "</title>".len()].contains('<');
        if (inner.is_empty() || only_title)
            && let (Some(b_start), Some(b_end)) = (lower.find("<body>"), lower.rfind("</body>"))
        {
            let body_inner = trimmed[b_start + "<body>".len()..b_end].trim();
            if !body_inner.is_empty() {
                return body_inner.to_string();
            }
        }
    }

    trimmed.to_string()
}

fn strip_tagged_block(input: &str, open_prefix: &str, close_tag: &str) -> String {
    let mut out = input.to_string();
    loop {
        let lower = out.to_ascii_lowercase();
        let Some(start) = lower.find(&open_prefix.to_ascii_lowercase()) else {
            break;
        };
        let Some(end_rel) = lower[start..].find(&close_tag.to_ascii_lowercase()) else {
            break;
        };
        let mut remove_end = start + end_rel + close_tag.len();
        if out[remove_end..].starts_with('\n') {
            remove_end += 1;
        }
        out.replace_range(start..remove_end, "");
    }
    out
}

/// Formats a concise unified diff prompt when the user manually edits an Agent
/// Canvas HTML source and asks the Agent to adopt or refine those changes.
pub(crate) fn format_canvas_html_edit_prompt(
    title: &str,
    surface_id: &str,
    revision: u32,
    original_html: &str,
    edited_html: &str,
) -> Option<String> {
    if original_html.trim() == edited_html.trim() || edited_html.trim().is_empty() {
        return None;
    }
    let diff = similar::TextDiff::from_lines(original_html, edited_html);
    let mut unified = diff
        .unified_diff()
        .context_radius(2)
        .header(
            &format!("{surface_id} (v{revision})"),
            &format!("{surface_id} (user-edited)"),
        )
        .to_string();
    const MAX_DIFF_CHARS: usize = 6_000;
    if unified.chars().count() > MAX_DIFF_CHARS {
        let truncated: String = unified.chars().take(MAX_DIFF_CHARS).collect();
        unified = format!("{truncated}\n... [diff truncated]");
    }
    Some(format!(
        "I manually edited the Agent Canvas \"{title}\" (`vibex://ui/{surface_id}`, v{revision}). Please update the canvas with `vibex_update_ui` to persist these changes and keep everything consistent:\n\n```diff\n{}\n```",
        unified.trim_end()
    ))
}

/// Current unix timestamp helper re-exported for call-sites.
pub(crate) fn now_pin_timestamp_ms() -> i64 {
    unix_timestamp_ms()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn canvas_studio_presets_and_editable_html_extraction_round_trip() {
        assert_eq!(CanvasViewportPreset::Fill.width_px(), None);
        assert_eq!(CanvasViewportPreset::Desktop.width_px(), Some(1280.0));
        assert_eq!(CanvasViewportPreset::Tablet.width_px(), Some(768.0));
        assert_eq!(CanvasViewportPreset::Mobile.width_px(), Some(390.0));

        assert_eq!(CanvasHeightPreset::Auto.resolve(480.0), 480.0);
        assert_eq!(CanvasHeightPreset::Compact.resolve(480.0), 340.0);
        assert_eq!(CanvasHeightPreset::Balanced.resolve(480.0), 520.0);
        assert_eq!(CanvasHeightPreset::Tall.resolve(480.0), 720.0);
        assert_eq!(CanvasHeightPreset::step_up(520.0).resolve(480.0), 600.0);
        assert_eq!(CanvasHeightPreset::step_down(280.0).resolve(480.0), 240.0);

        assert!(CanvasThemeOverride::Auto.resolve_is_dark(true));
        assert!(!CanvasThemeOverride::Light.resolve_is_dark(true));
        assert!(CanvasThemeOverride::Dark.resolve_is_dark(false));
        assert_eq!(CanvasThemeOverride::Auto.next(), CanvasThemeOverride::Light);
        assert_eq!(CanvasThemeOverride::Light.next(), CanvasThemeOverride::Dark);
        assert_eq!(CanvasThemeOverride::Dark.next(), CanvasThemeOverride::Auto);

        let wrapped = concat!(
            "<!DOCTYPE html>\n<html lang=\"en\" data-vibex-theme=\"dark\">\n<head>\n",
            "<meta charset=\"utf-8\">\n",
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\">\n",
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n",
            "<title>Demo</title>\n",
            "<style id=\"vibex-theme-tokens\">\n:root { --primary: #fff; }\n</style>\n",
            "<script id=\"vibex-bridge\">\nwindow.vibex = {};\n</script>\n",
            "</head>\n<body>\n<main><h1>Hello</h1></main>\n</body>\n</html>\n"
        );
        let extracted = extract_editable_canvas_html(wrapped);
        assert_eq!(extracted, "<main><h1>Hello</h1></main>");

        let with_custom_style = concat!(
            "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n",
            "<meta charset=\"utf-8\">\n",
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\">\n",
            "<style id=\"vibex-theme-tokens\">\n:root {}\n</style>\n",
            "<script id=\"vibex-bridge\">\nwindow.vibex = {};\n</script>\n",
            "<style>.hero { color: red; }</style>\n",
            "</head>\n<body>\n<div class=\"hero\">Hi</div>\n</body>\n</html>\n"
        );
        let extracted_styled = extract_editable_canvas_html(with_custom_style);
        assert!(extracted_styled.contains("<style>.hero { color: red; }</style>"));
        assert!(extracted_styled.contains("<div class=\"hero\">Hi</div>"));
        assert!(!extracted_styled.contains("vibex-bridge"));
        assert!(!extracted_styled.contains("vibex-theme-tokens"));

        assert!(
            format_canvas_html_edit_prompt("Demo", "uisurf_1", 1, "<p>A</p>", "<p>A</p>").is_none()
        );
        let prompt = format_canvas_html_edit_prompt(
            "Demo",
            "uisurf_1",
            2,
            "<h1>Old</h1>\n",
            "<h1>New</h1>\n",
        )
        .expect("diff prompt");
        assert!(prompt.contains("vibex_update_ui"));
        assert!(prompt.contains("-<h1>Old</h1>"));
        assert!(prompt.contains("+<h1>New</h1>"));
    }

    #[test]
    fn pin_store_drop_edit_dispatch_reconcile_and_undo_round_trip() {
        let mut store = ArtifactPinStore::default();
        let pin = store.drop_pin("surf-1", 1, 0.25, 0.4, Some("Header".to_string()), 1_000);
        assert_eq!(pin.number, 1);
        assert_eq!(pin.state, ArtifactPinState::Draft);
        assert_eq!(store.sendable_count("surf-1"), 0);

        assert!(store.update_comment(
            "surf-1",
            &pin.id,
            "Shorten headline to one line".to_string(),
            1_100
        ));
        assert_eq!(store.sendable_count("surf-1"), 1);

        let (count, prompt) = store
            .dispatch_pending_pins(
                "surf-1",
                "Landing Hero",
                1,
                Some("Claude".to_string()),
                1_200,
            )
            .expect("should dispatch pending pin");
        assert_eq!(count, 1);
        assert!(prompt.contains("Shorten headline to one line"));
        assert_eq!(
            store.pin("surf-1", &pin.id).unwrap().state,
            ArtifactPinState::Working
        );

        let promoted = store.reconcile_revision("surf-1", 2, 1_500);
        assert_eq!(promoted, 1);
        assert_eq!(
            store.pin("surf-1", &pin.id).unwrap().state,
            ArtifactPinState::Changed
        );

        let (idx, removed) = store.remove_pin("surf-1", &pin.id).expect("remove pin");
        assert_eq!(idx, 0);
        assert!(store.pins("surf-1").is_empty());

        store.restore_pin(idx, removed);
        assert_eq!(store.pins("surf-1").len(), 1);
        assert_eq!(store.pins("surf-1")[0].id, pin.id);
    }

    #[test]
    fn normalized_pin_position_clamps_within_bounds() {
        let bounds = Bounds::new(point(px(100.0), px(200.0)), size(px(400.0), px(200.0)));
        let (x, y) = normalized_pin_position(point(px(300.0), px(250.0)), Some(bounds));
        assert!((x - 0.5).abs() < 0.001);
        assert!((y - 0.25).abs() < 0.001);

        let (cx, cy) = normalized_pin_position(point(px(0.0), px(999.0)), Some(bounds));
        assert!((cx - 0.03).abs() < 0.001);
        assert!((cy - 0.96).abs() < 0.001);
    }
}
