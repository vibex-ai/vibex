//! Native mobile renderer for declarative Agent UI surfaces.
//!
//! Renders structured declarative cards with `nsh` platform controls and the
//! shared mobile design tokens. Wide tables (`> 3` columns) and dense forms
//! (`> 5` inputs) open in a bottom sheet so narrow viewports never clip or
//! force horizontal zooming.

use std::collections::BTreeMap;
use std::rc::Rc;

use nsh_base::button;
use nsh_core::prelude::*;

use crate::{
    copy, theme,
    ui::{action, field, markdown, sheet},
};

/// Callback fired when the user submits or dismisses a declarative UI surface.
pub type SmartCardAction = Rc<dyn Fn(SmartCardActionEvent)>;

/// Callback fired when the user taps a `FileLink` inside a declarative card.
pub type SmartCardOpenFile = Rc<dyn Fn(&str)>;

/// User interaction emitted by a declarative UI surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SmartCardActionEvent {
    Submit {
        surface_id: String,
        revision: u32,
        action_id: Option<String>,
        label: Option<String>,
        values: BTreeMap<String, serde_json::Value>,
    },
    Dismiss {
        surface_id: String,
        revision: u32,
    },
    OpenHtml {
        surface_id: String,
        revision: u32,
        title: String,
        origin_label: String,
    },
    TogglePin {
        surface_id: String,
        pinned: bool,
    },
    Quote {
        surface_id: String,
        revision: u32,
        title: String,
        origin_label: String,
        summary: Option<String>,
        selected_values: BTreeMap<String, serde_json::Value>,
    },
    /// Raw JSON bridge message posted from an inline mobile WebView canvas (e.g. `vibex:mcp_request`).
    HtmlBridgeMessage {
        surface_id: String,
        revision: u32,
        payload: String,
    },
}

/// Visual status of a declarative UI surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmartCardStatus {
    Streaming,
    Waiting,
    Active,
    Settled,
    Dismissed,
    Error,
}

impl SmartCardStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Settled | Self::Dismissed | Self::Error)
    }

    pub fn is_interactive(self) -> bool {
        matches!(self, Self::Waiting | Self::Active)
    }
}

/// Semantic accent tone mapped to mobile theme tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SmartCardTone {
    #[default]
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SmartCardButtonKind {
    Primary,
    #[default]
    Secondary,
    Danger,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartCardOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartCardKvItem {
    pub key: String,
    pub value: String,
    pub monospace: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartCardTableColumn {
    pub key: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug)]
pub struct SmartCardNumber(f64);

impl SmartCardNumber {
    pub fn new(value: f64) -> Self {
        if !value.is_finite() || value == 0.0 {
            Self(0.0)
        } else {
            Self(value)
        }
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

impl PartialEq for SmartCardNumber {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for SmartCardNumber {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmartCardChartKind {
    Bar,
    Line,
    Area,
    Pie,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartCardChartSeries {
    pub name: String,
    pub values: Vec<SmartCardNumber>,
    pub color_slot: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartCardTabItem {
    pub id: String,
    pub label: String,
    pub content: SmartCardNode,
}

/// Pure-UI representation of the declarative node vocabulary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SmartCardNode {
    Stack {
        horizontal: bool,
        children: Vec<SmartCardNode>,
    },
    Grid {
        columns: u8,
        children: Vec<SmartCardNode>,
    },
    Section {
        title: String,
        subtitle: Option<String>,
        children: Vec<SmartCardNode>,
    },
    Tabs {
        id: String,
        default_tab: Option<String>,
        tabs: Vec<SmartCardTabItem>,
    },
    Divider,
    Text {
        text: String,
        tone: SmartCardTone,
        emphasis: bool,
        monospace: bool,
    },
    Metric {
        label: String,
        value: String,
        delta: Option<String>,
        tone: SmartCardTone,
    },
    Badge {
        label: String,
        tone: SmartCardTone,
    },
    Kv {
        items: Vec<SmartCardKvItem>,
    },
    Table {
        columns: Vec<SmartCardTableColumn>,
        rows: Vec<Vec<String>>,
    },
    Chart {
        kind: SmartCardChartKind,
        title: Option<String>,
        labels: Vec<String>,
        series: Vec<SmartCardChartSeries>,
        unit: Option<String>,
    },
    Progress {
        label: Option<String>,
        value: SmartCardNumber,
        max: SmartCardNumber,
        tone: SmartCardTone,
    },
    DiffSnippet {
        path: String,
        hunk_header: Option<String>,
        lines: Vec<String>,
        start_line: Option<u32>,
    },
    Callout {
        title: Option<String>,
        text: String,
        tone: SmartCardTone,
    },
    Select {
        state_key: String,
        label: String,
        description: Option<String>,
        options: Vec<SmartCardOption>,
        default: Option<String>,
        required: bool,
    },
    TextInput {
        state_key: String,
        label: String,
        description: Option<String>,
        placeholder: Option<String>,
        default: Option<String>,
        multiline: bool,
        required: bool,
    },
    CheckboxGroup {
        state_key: String,
        label: String,
        description: Option<String>,
        options: Vec<SmartCardOption>,
        default: Vec<String>,
        required: bool,
    },
    Slider {
        state_key: String,
        label: String,
        description: Option<String>,
        min: SmartCardNumber,
        max: SmartCardNumber,
        step: SmartCardNumber,
        default: SmartCardNumber,
        unit: Option<String>,
    },
    Switch {
        state_key: String,
        label: String,
        description: Option<String>,
        default: bool,
    },
    NumberInput {
        state_key: String,
        label: String,
        description: Option<String>,
        placeholder: Option<String>,
        min: Option<SmartCardNumber>,
        max: Option<SmartCardNumber>,
        step: Option<SmartCardNumber>,
        default: Option<SmartCardNumber>,
        unit: Option<String>,
        required: bool,
    },
    Button {
        action_id: String,
        label: String,
        kind: SmartCardButtonKind,
        submit: bool,
    },
    FileLink {
        path: String,
        line: Option<u32>,
        end_line: Option<u32>,
        label: Option<String>,
    },
}

/// Pure-UI projection of a single declarative UI surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartCardModel {
    pub surface_id: String,
    pub revision: u32,
    pub title: String,
    pub status: SmartCardStatus,
    pub blocking: bool,
    pub is_html: bool,
    pub is_mcp_app: bool,
    pub pinned: bool,
    pub origin_label: String,
    pub summary: String,
    pub fallback_markdown: String,
    pub root: Option<SmartCardNode>,
    pub submitted_values: BTreeMap<String, serde_json::Value>,
    pub has_wide_table: bool,
    pub input_field_count: usize,
    /// Optional preferred viewport height declared by HTML / MCP App surfaces.
    pub preferred_height_px: Option<u32>,
    /// Prefetched sandboxed HTML document rendered directly inline in the mobile timeline.
    pub inline_html: Option<String>,
}

impl SmartCardModel {
    /// Wide tables (`> 3` columns) and dense forms (`> 5` inputs) expand into a
    /// bottom sheet on mobile instead of crowding the timeline stream.
    pub fn prefers_sheet(&self) -> bool {
        self.has_wide_table || self.input_field_count > 5
    }

    pub fn is_waiting_interactive(&self) -> bool {
        self.status == SmartCardStatus::Waiting && self.blocking
    }

    pub fn is_rich_surface(&self) -> bool {
        self.is_html || self.is_mcp_app
    }

    pub fn effective_origin_label(&self) -> String {
        if !self.origin_label.trim().is_empty() {
            return self.origin_label.clone();
        }
        if self.is_mcp_app {
            copy::text("MCP App", "MCP 应用", "MCP 應用").to_owned()
        } else if self.is_html {
            copy::text("Agent Canvas", "智能画布", "智慧畫布").to_owned()
        } else {
            copy::text("Agent UI", "智能界面", "智慧介面").to_owned()
        }
    }

    pub fn quote_event(&self) -> SmartCardActionEvent {
        let summary = if !self.summary.trim().is_empty() {
            Some(self.summary.clone())
        } else {
            self.fallback_markdown
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_owned)
        };
        SmartCardActionEvent::Quote {
            surface_id: self.surface_id.clone(),
            revision: self.revision,
            title: self.title.clone(),
            origin_label: self.effective_origin_label(),
            summary,
            selected_values: self.submitted_values.clone(),
        }
    }
}

/// Inline timeline representation of a declarative or sandboxed HTML / MCP App UI surface.
pub fn timeline_smart_card(
    model: SmartCardModel,
    resolving: Signal<bool>,
    on_action: SmartCardAction,
    on_open_file: SmartCardOpenFile,
    on_open_sheet: Rc<dyn Fn(SmartCardModel)>,
) -> impl IntoElement {
    if model.is_rich_surface() {
        return html_entry_card(model, resolving, on_action).into_element();
    }
    if model.status.is_terminal() || model.prefers_sheet() {
        return compact_summary_card(model, on_action, on_open_sheet).into_element();
    }

    let interactive = model.is_waiting_interactive();
    let card_for_sheet = model.clone();
    let open_sheet = on_open_sheet.clone();
    let on_expand: Rc<dyn Fn()> = Rc::new(move || open_sheet(card_for_sheet.clone()));
    view()
        .w_full()
        .min_w(px(0.0))
        .pt(px(theme::SPACING_SM))
        .child(
            view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_col()
                .gap(px(theme::SPACING_SM))
                .p(px(theme::SPACING_MD))
                .rounded(px(theme::RADIUS_CARD))
                .bg(theme::background_card)
                .border(px(1.0))
                .border_color(if interactive {
                    theme::accent_blue
                } else {
                    theme::border_default
                })
                .child(card_header(&model, on_action.clone(), on_expand))
                .child(smart_card_body(
                    model,
                    interactive,
                    resolving,
                    on_action,
                    on_open_file,
                )),
        )
        .into_element()
}

/// Compact horizontal strip of pinned UI surfaces shown at the top of the session timeline.
pub fn pinned_smart_cards_strip(
    pinned: Vec<SmartCardModel>,
    on_action: SmartCardAction,
    on_open_sheet: Rc<dyn Fn(SmartCardModel)>,
) -> impl IntoElement {
    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_XS))
        .px(px(theme::SPACING_MD))
        .py(px(6.0))
        .child(
            text(copy::text("Pinned", "已置顶", "已釘選"))
                .flex_shrink_0()
                .text_size(px(theme::font_micro()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_muted),
        );

    for card in pinned {
        let open_card = card.clone();
        let open_action = on_action.clone();
        let open_sheet = on_open_sheet.clone();
        let unpin_action = on_action.clone();
        let unpin_id = card.surface_id.clone();
        let origin = card.effective_origin_label();
        let title = card.title.clone();
        let is_mcp_app = card.is_mcp_app;
        row = row.child(
            view()
                .flex_shrink_0()
                .max_w(px(260.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .pl(px(8.0))
                .pr(px(4.0))
                .py(px(4.0))
                .rounded(px(999.0))
                .bg(theme::background_card)
                .border(px(1.0))
                .border_color(theme::border_default)
                .child(
                    button()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.65))
                        .on_press(move || {
                            if open_card.is_rich_surface() {
                                open_action(SmartCardActionEvent::OpenHtml {
                                    surface_id: open_card.surface_id.clone(),
                                    revision: open_card.revision,
                                    title: open_card.title.clone(),
                                    origin_label: open_card.effective_origin_label(),
                                });
                            } else {
                                open_sheet(open_card.clone());
                            }
                        })
                        .child(
                            view()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    text(origin)
                                        .flex_shrink_0()
                                        .text_size(px(theme::font_micro()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if is_mcp_app {
                                            theme::accent_purple
                                        } else {
                                            theme::accent_blue
                                        }),
                                )
                                .child(
                                    text(title)
                                        .max_w(px(140.0))
                                        .min_w(px(0.0))
                                        .flex_shrink(1.0)
                                        .truncate()
                                        .text_size(px(theme::font_micro()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::foreground),
                                ),
                        ),
                )
                .child(
                    button()
                        .flex_shrink_0()
                        .px(px(4.0))
                        .py(px(2.0))
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.6))
                        .on_press(move || {
                            unpin_action(SmartCardActionEvent::TogglePin {
                                surface_id: unpin_id.clone(),
                                pinned: false,
                            });
                        })
                        .child(
                            text("×")
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted),
                        ),
                ),
        );
    }

    view()
        .w_full()
        .flex_shrink_0()
        .bg(theme::background_card)
        .border_b(px(1.0))
        .border_color(theme::border_default)
        .child(
            crate::screens::session::pager::guard_horizontal_scroll(scroll().horizontal())
                .scrollbar(false)
                .fading_edge_length(|| nsh_core::FadingEdge::both(px(16.0)))
                .w_full()
                .child(row),
        )
}

/// Pending blocking declarative card shown above the composer.
pub fn pending_smart_card(
    card_signal: Signal<Option<SmartCardModel>>,
    resolving: Signal<bool>,
    on_action: SmartCardAction,
    on_open_file: SmartCardOpenFile,
    on_open_sheet: Rc<dyn Fn(SmartCardModel)>,
) -> impl IntoElement {
    let model = card_signal.get_untracked().expect("shown while waiting");
    if model.prefers_sheet() {
        let model_for_open = model.clone();
        let on_dismiss_action = on_action.clone();
        let dismiss_id = model.surface_id.clone();
        let dismiss_rev = model.revision;
        return view()
            .w_full()
            .flex_shrink_0()
            .px(px(theme::SPACING_MD))
            .pb(px(theme::SPACING_XS))
            .child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .flex_col()
                    .gap(px(theme::SPACING_SM))
                    .p(px(theme::SPACING_MD))
                    .rounded(px(theme::RADIUS_CARD))
                    .bg(theme::background_card)
                    .border(px(1.0))
                    .border_color(theme::accent_blue)
                    .child(header_title_row(&model))
                    .child(
                        text(copy::text(
                            "This interactive card has multiple fields or a wide table. Open it in full view to complete.",
                            "此交互卡片包含较多字段或宽表格，点击打开完整表单视图。",
                            "此互動卡片包含較多欄位或寬表格，點擊開啟完整表單檢視。",
                        ))
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_caption()))
                        .line_height(theme::line_height_for(theme::font_caption()))
                        .text_color(theme::text_secondary),
                    )
                    .child(
                        view()
                            .flex_row()
                            .w_full()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                action::tonal(
                                    copy::text("Dismiss", "关闭", "關閉"),
                                    move || {
                                        on_dismiss_action(SmartCardActionEvent::Dismiss {
                                            surface_id: dismiss_id.clone(),
                                            revision: dismiss_rev,
                                        });
                                    },
                                )
                                .flex_1()
                                .min_w(px(0.0))
                                .disabled(move || resolving.get()),
                            )
                            .child(
                                action::solid(
                                    copy::text("Open", "打开", "開啟"),
                                    move || on_open_sheet(model_for_open.clone()),
                                )
                                .flex_1()
                                .min_w(px(0.0))
                                .disabled(move || resolving.get()),
                            ),
                    ),
            )
            .into_element();
    }

    let model_for_sheet = model.clone();
    let on_expand: Rc<dyn Fn()> = Rc::new(move || on_open_sheet(model_for_sheet.clone()));
    view()
        .w_full()
        .flex_shrink_0()
        .px(px(theme::SPACING_MD))
        .pb(px(theme::SPACING_XS))
        .child(
            view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_col()
                .gap(px(theme::SPACING_SM))
                .p(px(theme::SPACING_MD))
                .rounded(px(theme::RADIUS_CARD))
                .bg(theme::background_card)
                .border(px(1.0))
                .border_color(theme::accent_blue)
                .child(card_header(&model, on_action.clone(), on_expand))
                .child(scroll().max_h(px(280.0)).child(smart_card_body(
                    model,
                    true,
                    resolving,
                    on_action,
                    on_open_file,
                ))),
        )
        .into_element()
}

fn should_close_sheet_on_action(event: &SmartCardActionEvent) -> bool {
    !matches!(
        event,
        SmartCardActionEvent::TogglePin { .. } | SmartCardActionEvent::HtmlBridgeMessage { .. }
    )
}

/// Full modal sheet for inspecting or completing declarative Agent UI surfaces.
pub fn smart_card_sheet(
    active_sheet: Signal<Option<SmartCardModel>>,
    resolving: Signal<bool>,
    on_action: SmartCardAction,
    on_open_file: SmartCardOpenFile,
) -> impl IntoElement {
    let close = move || active_sheet.set(None);
    sheet::bottom_sheet(
        move || active_sheet.get().is_some(),
        close,
        when(
            move || active_sheet.get().is_some(),
            move || {
                let Some(model) = active_sheet.get_untracked() else {
                    return view().into_element();
                };
                let interactive = model.is_waiting_interactive();
                let sheet_pinned = signal(model.pinned);
                let on_action_wrapped: SmartCardAction = {
                    let on_action = on_action.clone();
                    Rc::new(move |event| {
                        if let SmartCardActionEvent::TogglePin {
                            ref surface_id,
                            pinned,
                        } = event
                        {
                            sheet_pinned.set(pinned);
                            active_sheet.update(|slot| {
                                if let Some(card) = slot.as_mut()
                                    && card.surface_id == *surface_id
                                {
                                    card.pinned = pinned;
                                }
                            });
                        } else if should_close_sheet_on_action(&event) {
                            active_sheet.set(None);
                        }
                        on_action(event);
                    })
                };
                view()
                    .test_id("smart-card-sheet")
                    .w_full()
                    .max_h(move || px((window().height.0 * 0.86).max(420.0)))
                    .min_h(px(0.0))
                    .flex_col()
                    .child(smart_card_sheet_header(
                        &model,
                        sheet_pinned,
                        on_action_wrapped.clone(),
                        close,
                    ))
                    .child(scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                        sheet::sheet_body().child(smart_card_body(
                            model,
                            interactive,
                            resolving,
                            on_action_wrapped,
                            on_open_file.clone(),
                        )),
                    ))
                    .into_element()
            },
        ),
    )
}

fn smart_card_sheet_header(
    model: &SmartCardModel,
    sheet_pinned: Signal<bool>,
    on_action: SmartCardAction,
    on_close: impl Fn() + 'static,
) -> View {
    let pin_id = model.surface_id.clone();
    let pin_action = on_action.clone();
    let quote_event = model.quote_event();
    let quote_action = on_action;
    let status = model.status;

    let mut header = view()
        .w_full()
        .flex_shrink_0()
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .px(px(theme::SPACING_MD))
        .pt(px(theme::SPACING_XS))
        .pb(px(theme::SPACING_SM))
        .border_b(px(1.0))
        .border_color(theme::hairline)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(theme::SPACING_XS))
                        .child(origin_badge(model))
                        .when(status != SmartCardStatus::Active, |row| {
                            row.child(status_pill(status))
                        }),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_XS))
                        .child(
                            button()
                                .min_h(px(30.0))
                                .px(px(10.0))
                                .rounded(px(999.0))
                                .bg(move || {
                                    if sheet_pinned.get() {
                                        theme::tint(theme::accent_blue())
                                    } else {
                                        theme::fill()
                                    }
                                })
                                .items_center()
                                .justify_center()
                                .active(|style| style.opacity(0.65))
                                .on_press(move || {
                                    let next_pinned = !sheet_pinned.get_untracked();
                                    pin_action(SmartCardActionEvent::TogglePin {
                                        surface_id: pin_id.clone(),
                                        pinned: next_pinned,
                                    });
                                })
                                .child(
                                    text(move || {
                                        if sheet_pinned.get() {
                                            copy::text("Pinned", "已置顶", "已釘選")
                                        } else {
                                            copy::text("Pin", "置顶", "釘選")
                                        }
                                    })
                                    .text_size(px(theme::font_hint()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || {
                                        if sheet_pinned.get() {
                                            theme::accent_blue()
                                        } else {
                                            theme::text_secondary()
                                        }
                                    }),
                                ),
                        )
                        .child(header_chip_button(
                            copy::text("Quote", "引用", "引用"),
                            false,
                            move || quote_action(quote_event.clone()),
                        ))
                        .child(
                            button()
                                .size(px(32.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(theme::fill)
                                .items_center()
                                .justify_center()
                                .hit_slop(px(6.0))
                                .active(|style| style.opacity(0.6))
                                .accessibility_label(copy::text("Close", "关闭", "關閉"))
                                .on_press(on_close)
                                .child(
                                    svg(icon!("x"))
                                        .size(px(14.0))
                                        .text_color(theme::text_secondary),
                                ),
                        ),
                ),
        );

    if !model.title.trim().is_empty() {
        header = header.child(
            text(model.title.clone())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(theme::font_heading()))
                .line_height(theme::line_height_for(theme::font_heading()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        );
    }

    header
}

const MOBILE_INLINE_HTML_MIN_HEIGHT_PX: f32 = 220.0;
const MOBILE_INLINE_HTML_DEFAULT_HEIGHT_PX: f32 = 380.0;
const MOBILE_INLINE_HTML_MAX_HEIGHT_PX: f32 = 520.0;

/// Injected before page scripts so both newly generated and already-persisted
/// sandboxed HTML canvases forward `window.__vibexBridge(...)` to `nsh`'s
/// native `window.nsh.postMessage(...)` handler.
const MOBILE_INLINE_BRIDGE_SHIM: &str = r#"(function(){
  if (typeof window.__vibexBridge !== "function") {
    window.__vibexBridge = function(payload) {
      try {
        if (window.nsh && typeof window.nsh.postMessage === "function") {
          window.nsh.postMessage(typeof payload === "string" ? payload : JSON.stringify(payload));
        }
      } catch (_) {}
    };
  }
})();"#;

#[derive(Debug, PartialEq)]
enum MobileInlineBridgeMessage {
    Resize(f32),
    Action {
        action_id: Option<String>,
        label: Option<String>,
        values: BTreeMap<String, serde_json::Value>,
    },
    McpRequest,
}

fn clamp_mobile_inline_html_height(height_px: f32) -> f32 {
    if !height_px.is_finite() || height_px <= 0.0 {
        return MOBILE_INLINE_HTML_DEFAULT_HEIGHT_PX;
    }
    height_px.clamp(
        MOBILE_INLINE_HTML_MIN_HEIGHT_PX,
        MOBILE_INLINE_HTML_MAX_HEIGHT_PX,
    )
}

fn parse_mobile_inline_bridge_message(payload: &str) -> Option<MobileInlineBridgeMessage> {
    let value = serde_json::from_str::<serde_json::Value>(payload).ok()?;
    let msg_type = value.get("type").and_then(serde_json::Value::as_str)?;
    match msg_type {
        "vibex:resize" => {
            let raw = value.get("height").and_then(serde_json::Value::as_f64)?;
            if !raw.is_finite() || raw < 80.0 {
                return None;
            }
            Some(MobileInlineBridgeMessage::Resize(
                clamp_mobile_inline_html_height(raw as f32),
            ))
        }
        "vibex:action" => {
            let action_id = value
                .get("actionId")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let label = value
                .get("label")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let values = value
                .get("values")
                .or_else(|| value.get("payload"))
                .and_then(serde_json::Value::as_object)
                .map(|obj| {
                    obj.iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect::<BTreeMap<String, serde_json::Value>>()
                })
                .unwrap_or_default();
            Some(MobileInlineBridgeMessage::Action {
                action_id,
                label,
                values,
            })
        }
        "vibex:mcp_request" => Some(MobileInlineBridgeMessage::McpRequest),
        _ => None,
    }
}

fn html_entry_card(
    model: SmartCardModel,
    resolving: Signal<bool>,
    on_action: SmartCardAction,
) -> impl IntoElement {
    let origin = model.effective_origin_label();
    let excerpt = markdown::preview_excerpt(&model.fallback_markdown, 4, 280).text;
    let surface_id = model.surface_id.clone();
    let revision = model.revision;
    let open_title = model.title.clone();
    let open_origin = origin.clone();
    let is_mcp_app = model.is_mcp_app;
    let is_pinned = model.pinned;
    let pin_id = model.surface_id.clone();
    let pin_action = on_action.clone();
    let quote_event = model.quote_event();
    let quote_action = on_action.clone();
    let inline_html = model.inline_html.clone();
    let has_inline_html = inline_html.is_some();
    let initial_height = clamp_mobile_inline_html_height(
        model
            .preferred_height_px
            .map(|h| h as f32)
            .unwrap_or(MOBILE_INLINE_HTML_DEFAULT_HEIGHT_PX),
    );
    let canvas_height = signal(initial_height);
    let webview_unavailable = signal(false);

    let msg_surface_id = surface_id.clone();
    let msg_action = on_action.clone();

    view().w_full().pt(px(theme::SPACING_SM)).child(
        view()
            .w_full()
            .flex_col()
            .gap(px(theme::SPACING_SM))
            .p(px(theme::SPACING_MD))
            .rounded(px(theme::RADIUS_CARD))
            .bg(theme::background_card)
            .border(px(1.0))
            .border_color(if is_mcp_app {
                theme::primary
            } else {
                theme::border_default
            })
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(theme::SPACING_XS))
                    .child(
                        text(origin)
                            .text_size(px(theme::font_micro()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::primary),
                    )
                    .child(
                        text(if is_mcp_app {
                            copy::text("MCP App · Sandboxed", "MCP App · 沙箱", "MCP App · 沙箱")
                        } else {
                            copy::text("Sandboxed HTML", "沙箱 HTML", "沙箱 HTML")
                        })
                        .text_size(px(theme::font_micro()))
                        .text_color(theme::text_muted),
                    ),
            )
            .child(
                text(model.title.clone())
                    .text_size(px(theme::font_body()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground),
            )
            .when_some(inline_html, |card, html| {
                let fallback_excerpt = excerpt.clone();
                card.child(
                    view()
                        .w_full()
                        .rounded(px(theme::RADIUS_CONTROL))
                        .overflow_hidden()
                        .border(px(1.0))
                        .border_color(theme::border_default)
                        .child(when(
                            move || !webview_unavailable.get(),
                            move || {
                                let msg_surface_id = msg_surface_id.clone();
                                let msg_action = msg_action.clone();
                                nsh_core::element::web_view_html(html.clone(), None)
                                    .w_full()
                                    .h(move || px(canvas_height.get()))
                                    .incognito(true)
                                    .java_script_enabled(true)
                                    .scrollable(true)
                                    .injected_java_script_before_content(
                                        MOBILE_INLINE_BRIDGE_SHIM.to_owned(),
                                    )
                                    .on_message(move |payload: &str| {
                                        let Some(parsed) =
                                            parse_mobile_inline_bridge_message(payload)
                                        else {
                                            return;
                                        };
                                        match parsed {
                                            MobileInlineBridgeMessage::Resize(next_height) => {
                                                let current = canvas_height.get_untracked();
                                                if (next_height - current).abs() >= 6.0 {
                                                    canvas_height.set(next_height);
                                                }
                                            }
                                            MobileInlineBridgeMessage::Action {
                                                action_id,
                                                label,
                                                values,
                                            } => {
                                                msg_action(SmartCardActionEvent::Submit {
                                                    surface_id: msg_surface_id.clone(),
                                                    revision,
                                                    action_id,
                                                    label,
                                                    values,
                                                });
                                            }
                                            MobileInlineBridgeMessage::McpRequest => {
                                                msg_action(
                                                    SmartCardActionEvent::HtmlBridgeMessage {
                                                        surface_id: msg_surface_id.clone(),
                                                        revision,
                                                        payload: payload.to_owned(),
                                                    },
                                                );
                                            }
                                        }
                                    })
                                    .on_unavailable(move |_: &str| {
                                        webview_unavailable.set(true);
                                    })
                            },
                        ))
                        .child(when(
                            move || webview_unavailable.get() && !fallback_excerpt.is_empty(),
                            {
                                let fallback_excerpt = excerpt.clone();
                                move || {
                                    view()
                                        .p(px(theme::SPACING_SM))
                                        .child(markdown::static_block(
                                            fallback_excerpt.clone(),
                                            theme::font_caption(),
                                            theme::text_secondary,
                                        ))
                                }
                            },
                        )),
                )
            })
            .when(!has_inline_html && !excerpt.is_empty(), |card| {
                card.child(markdown::static_block(
                    excerpt.clone(),
                    theme::font_caption(),
                    theme::text_secondary,
                ))
            })
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACING_XS))
                    .child(
                        action::solid(
                            if has_inline_html {
                                copy::text("Full Screen", "全屏画布", "全螢幕畫布")
                            } else {
                                copy::text("Open Canvas", "打开画布", "開啟畫布")
                            },
                            move || {
                                on_action(SmartCardActionEvent::OpenHtml {
                                    surface_id: surface_id.clone(),
                                    revision,
                                    title: open_title.clone(),
                                    origin_label: open_origin.clone(),
                                });
                            },
                        )
                        .flex_1()
                        .min_w(px(0.0))
                        .disabled(move || resolving.get()),
                    )
                    .child(
                        action::tonal(copy::text("Quote", "引用", "引用"), move || {
                            quote_action(quote_event.clone())
                        })
                        .disabled(move || resolving.get()),
                    )
                    .child(
                        action::tonal(
                            if is_pinned {
                                copy::text("Unpin", "取消置顶", "取消釘選")
                            } else {
                                copy::text("Pin", "置顶", "釘選")
                            },
                            move || {
                                pin_action(SmartCardActionEvent::TogglePin {
                                    surface_id: pin_id.clone(),
                                    pinned: !is_pinned,
                                });
                            },
                        )
                        .disabled(move || resolving.get()),
                    ),
            ),
    )
}

fn compact_summary_card(
    model: SmartCardModel,
    on_action: SmartCardAction,
    on_open_sheet: Rc<dyn Fn(SmartCardModel)>,
) -> View {
    let status_text = status_label(model.status);
    let summary_text = if model.summary.is_empty() {
        status_text.to_owned()
    } else {
        model.summary.clone()
    };
    let title = model.title.clone();
    let is_waiting = model.is_waiting_interactive();
    let is_pinned = model.pinned;
    let status = model.status;
    let pin_id = model.surface_id.clone();
    let pin_action = on_action.clone();
    let quote_event = model.quote_event();
    let quote_action = on_action;
    let open_model = model.clone();
    let open_model_for_chip = model.clone();
    let open_sheet_for_chip = on_open_sheet.clone();

    view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .mt(px(theme::SPACING_SM))
        .flex_col()
        .gap(px(theme::SPACING_SM))
        .px(px(theme::SPACING_MD))
        .py(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_CARD))
        .bg(theme::background_card)
        .border(px(1.0))
        .border_color(if is_waiting {
            theme::accent_blue
        } else {
            theme::border_default
        })
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_XS))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(theme::SPACING_XS))
                        .child(origin_badge(&model))
                        .when(status != SmartCardStatus::Active, |row| {
                            row.child(status_pill(status))
                        }),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_XS))
                        .child(header_chip_button(
                            if is_pinned {
                                copy::text("Pinned", "已置顶", "已釘選")
                            } else {
                                copy::text("Pin", "置顶", "釘選")
                            },
                            is_pinned,
                            move || {
                                pin_action(SmartCardActionEvent::TogglePin {
                                    surface_id: pin_id.clone(),
                                    pinned: !is_pinned,
                                });
                            },
                        ))
                        .child(header_chip_button(
                            copy::text("Quote", "引用", "引用"),
                            false,
                            move || quote_action(quote_event.clone()),
                        ))
                        .child(header_chip_button(
                            if is_waiting {
                                copy::text("Open", "打开", "開啟")
                            } else {
                                copy::text("Popup", "弹窗", "彈窗")
                            },
                            is_waiting,
                            move || open_sheet_for_chip(open_model_for_chip.clone()),
                        )),
                ),
        )
        .child(
            button()
                .w_full()
                .min_h(px(36.0))
                .active(|style| style.opacity(0.75))
                .on_press(move || on_open_sheet(open_model.clone()))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    text(title)
                                        .w_full()
                                        .min_w(px(0.0))
                                        .text_size(px(theme::font_detail()))
                                        .line_height(theme::line_height_for(theme::font_detail()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    text(summary_text)
                                        .w_full()
                                        .min_w(px(0.0))
                                        .text_size(px(theme::font_caption()))
                                        .line_height(theme::line_height_for(theme::font_caption()))
                                        .text_color(theme::text_muted),
                                ),
                        )
                        .child(
                            svg(icon!("chevron-right"))
                                .size(px(theme::ICON_SM))
                                .flex_shrink_0()
                                .text_color(theme::text_muted),
                        ),
                ),
        )
}

fn origin_badge(model: &SmartCardModel) -> View {
    let accent: fn() -> Hsla = if model.is_mcp_app {
        theme::accent_purple
    } else {
        theme::accent_blue
    };
    view()
        .flex_shrink_0()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(999.0))
        .bg(move || theme::tint(accent()))
        .border(px(1.0))
        .border_color(move || accent().opacity(0.28))
        .child(
            text(model.effective_origin_label())
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent),
        )
}

fn status_pill(status: SmartCardStatus) -> View {
    let tone = match status {
        SmartCardStatus::Streaming | SmartCardStatus::Waiting => SmartCardTone::Accent,
        SmartCardStatus::Settled => SmartCardTone::Success,
        SmartCardStatus::Error => SmartCardTone::Danger,
        SmartCardStatus::Active | SmartCardStatus::Dismissed => SmartCardTone::Neutral,
    };
    view()
        .flex_shrink_0()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(999.0))
        .bg(tone_bg_tint(tone))
        .border(px(1.0))
        .border_color(tone_border_tint(tone))
        .child(
            text(status_label(status))
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tone_color(tone)),
        )
}

fn header_chip_button(
    label: &'static str,
    highlighted: bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .min_h(px(28.0))
        .px(px(9.0))
        .rounded(px(999.0))
        .bg(move || {
            if highlighted {
                theme::tint(theme::accent_blue())
            } else {
                theme::fill()
            }
        })
        .items_center()
        .justify_center()
        .active(|style| style.opacity(0.65))
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if highlighted {
                    theme::accent_blue
                } else {
                    theme::text_secondary
                }),
        )
}

fn header_title_row(model: &SmartCardModel) -> View {
    view()
        .w_full()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(theme::SPACING_XS))
                .child(origin_badge(model))
                .when(model.status != SmartCardStatus::Active, |row| {
                    row.child(status_pill(model.status))
                }),
        )
        .when(!model.title.trim().is_empty(), |col| {
            col.child(
                text(model.title.clone())
                    .w_full()
                    .min_w(px(0.0))
                    .text_size(px(theme::font_detail()))
                    .line_height(theme::line_height_for(theme::font_detail()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground),
            )
        })
}

fn card_header(
    model: &SmartCardModel,
    on_action: SmartCardAction,
    on_expand: Rc<dyn Fn()>,
) -> View {
    let is_pinned = model.pinned;
    let status = model.status;
    let pin_id = model.surface_id.clone();
    let pin_action = on_action.clone();
    let quote_event = model.quote_event();
    let quote_action = on_action;
    let expand_from_button = on_expand.clone();
    let expand_from_title = on_expand;

    let mut col = view()
        .w_full()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .pb(px(theme::SPACING_XS))
        .border_b(px(1.0))
        .border_color(theme::hairline)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_XS))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(theme::SPACING_XS))
                        .child(origin_badge(model))
                        .when(status != SmartCardStatus::Active, |row| {
                            row.child(status_pill(status))
                        }),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(header_chip_button(
                            if is_pinned {
                                copy::text("Pinned", "已置顶", "已釘選")
                            } else {
                                copy::text("Pin", "置顶", "釘選")
                            },
                            is_pinned,
                            move || {
                                pin_action(SmartCardActionEvent::TogglePin {
                                    surface_id: pin_id.clone(),
                                    pinned: !is_pinned,
                                });
                            },
                        ))
                        .child(header_chip_button(
                            copy::text("Quote", "引用", "引用"),
                            false,
                            move || quote_action(quote_event.clone()),
                        ))
                        .child(header_chip_button(
                            copy::text("Popup", "弹窗", "彈窗"),
                            false,
                            move || expand_from_button(),
                        )),
                ),
        );

    if !model.title.trim().is_empty() {
        col = col.child(
            button()
                .w_full()
                .active(|style| style.opacity(0.75))
                .on_press(move || expand_from_title())
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_XS))
                        .child(
                            text(model.title.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(theme::font_detail()))
                                .line_height(theme::line_height_for(theme::font_detail()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(
                            svg(icon!("chevron-right"))
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme::text_muted),
                        ),
                ),
        );
    }

    col
}

type NumberFieldEntry = (Signal<String>, Option<f64>, Option<f64>, bool);

struct FormCollector {
    texts: BTreeMap<String, (Signal<String>, bool)>,
    selects: BTreeMap<String, (Signal<Option<String>>, bool)>,
    checkboxes: BTreeMap<String, (Signal<Vec<String>>, bool)>,
    sliders: BTreeMap<String, Signal<f64>>,
    switches: BTreeMap<String, Signal<bool>>,
    numbers: BTreeMap<String, NumberFieldEntry>,
    has_submit_button: bool,
}

impl FormCollector {
    fn new() -> Self {
        Self {
            texts: BTreeMap::new(),
            selects: BTreeMap::new(),
            checkboxes: BTreeMap::new(),
            sliders: BTreeMap::new(),
            switches: BTreeMap::new(),
            numbers: BTreeMap::new(),
            has_submit_button: false,
        }
    }

    fn seed_from_node(
        &mut self,
        node: &SmartCardNode,
        submitted: &BTreeMap<String, serde_json::Value>,
    ) {
        match node {
            SmartCardNode::Stack { children, .. }
            | SmartCardNode::Grid { children, .. }
            | SmartCardNode::Section { children, .. } => {
                for child in children {
                    self.seed_from_node(child, submitted);
                }
            }
            SmartCardNode::Tabs { tabs, .. } => {
                for tab in tabs {
                    self.seed_from_node(&tab.content, submitted);
                }
            }
            SmartCardNode::TextInput {
                state_key,
                default,
                required,
                ..
            } => {
                self.texts.entry(state_key.clone()).or_insert_with(|| {
                    let initial = submitted
                        .get(state_key)
                        .and_then(|v| v.as_str().map(ToOwned::to_owned))
                        .or_else(|| default.clone())
                        .unwrap_or_default();
                    (signal(initial), *required)
                });
            }
            SmartCardNode::Select {
                state_key,
                default,
                required,
                ..
            } => {
                self.selects.entry(state_key.clone()).or_insert_with(|| {
                    let initial = submitted
                        .get(state_key)
                        .and_then(|v| v.as_str().map(ToOwned::to_owned))
                        .or_else(|| default.clone());
                    (signal(initial), *required)
                });
            }
            SmartCardNode::CheckboxGroup {
                state_key,
                default,
                required,
                ..
            } => {
                self.checkboxes.entry(state_key.clone()).or_insert_with(|| {
                    let initial = submitted
                        .get(state_key)
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_str().map(ToOwned::to_owned))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_else(|| default.clone());
                    (signal(initial), *required)
                });
            }
            SmartCardNode::Slider {
                state_key,
                min,
                max,
                default,
                ..
            } => {
                self.sliders.entry(state_key.clone()).or_insert_with(|| {
                    let initial = submitted
                        .get(state_key)
                        .and_then(|v| v.as_f64())
                        .unwrap_or_else(|| default.get())
                        .clamp(min.get(), max.get());
                    signal(initial)
                });
            }
            SmartCardNode::Switch {
                state_key, default, ..
            } => {
                self.switches.entry(state_key.clone()).or_insert_with(|| {
                    let initial = submitted
                        .get(state_key)
                        .and_then(|v| v.as_bool())
                        .unwrap_or(*default);
                    signal(initial)
                });
            }
            SmartCardNode::NumberInput {
                state_key,
                min,
                max,
                default,
                required,
                ..
            } => {
                self.numbers.entry(state_key.clone()).or_insert_with(|| {
                    let initial = submitted
                        .get(state_key)
                        .and_then(|v| v.as_f64())
                        .or_else(|| default.map(SmartCardNumber::get))
                        .map(format_compact_number)
                        .unwrap_or_default();
                    (
                        signal(initial),
                        min.map(SmartCardNumber::get),
                        max.map(SmartCardNumber::get),
                        *required,
                    )
                });
            }
            SmartCardNode::Button { submit: true, .. } => {
                self.has_submit_button = true;
            }
            _ => {}
        }
    }

    fn collect_values(&self) -> Result<BTreeMap<String, serde_json::Value>, &'static str> {
        let mut out = BTreeMap::new();
        for (key, (sig, required)) in &self.texts {
            let val = sig.get_untracked();
            if *required && val.trim().is_empty() {
                return Err(copy::text(
                    "Fill in the required fields.",
                    "请填写必填项。",
                    "請填寫必填項目。",
                ));
            }
            out.insert(key.clone(), serde_json::Value::String(val));
        }
        for (key, (sig, required)) in &self.selects {
            match sig.get_untracked() {
                Some(val) => {
                    out.insert(key.clone(), serde_json::Value::String(val));
                }
                None if *required => {
                    return Err(copy::text(
                        "Select an option for each required field.",
                        "请为每个必填项选择一个选项。",
                        "請為每個必填項目選擇一個選項。",
                    ));
                }
                None => {}
            }
        }
        for (key, (sig, required)) in &self.checkboxes {
            let vals = sig.get_untracked();
            if *required && vals.is_empty() {
                return Err(copy::text(
                    "Choose at least one option for each required field.",
                    "请为每个必填项至少选择一个选项。",
                    "請為每個必填項目至少選擇一個選項。",
                ));
            }
            out.insert(
                key.clone(),
                serde_json::Value::Array(vals.into_iter().map(serde_json::Value::String).collect()),
            );
        }
        for (key, sig) in &self.sliders {
            let val = sig.get_untracked();
            out.insert(key.clone(), serde_json::json!(val));
        }
        for (key, sig) in &self.switches {
            out.insert(key.clone(), serde_json::Value::Bool(sig.get_untracked()));
        }
        for (key, (sig, min, max, required)) in &self.numbers {
            let raw = sig.get_untracked();
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                if *required {
                    return Err(copy::text(
                        "Fill in the required numeric fields.",
                        "请填写必填的数字项。",
                        "請填寫必填的數字項目。",
                    ));
                }
                continue;
            }
            let parsed = trimmed
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    copy::text(
                        "Enter a valid number.",
                        "请输入有效的数字。",
                        "請輸入有效的數字。",
                    )
                })?;
            if let Some(lo) = min
                && parsed < *lo
            {
                return Err(copy::text(
                    "Value is below the allowed minimum.",
                    "数值低于允许的最小值。",
                    "數值低於允許的最小值。",
                ));
            }
            if let Some(hi) = max
                && parsed > *hi
            {
                return Err(copy::text(
                    "Value exceeds the allowed maximum.",
                    "数值超过允许的最大值。",
                    "數值超過允許的最大值。",
                ));
            }
            out.insert(key.clone(), serde_json::json!(parsed));
        }
        Ok(out)
    }
}

fn smart_card_body(
    model: SmartCardModel,
    interactive: bool,
    resolving: Signal<bool>,
    on_action: SmartCardAction,
    on_open_file: SmartCardOpenFile,
) -> View {
    let collector = Rc::new(std::cell::RefCell::new(FormCollector::new()));
    if let Some(root) = &model.root {
        collector
            .borrow_mut()
            .seed_from_node(root, &model.submitted_values);
    }
    let error = signal(None::<&'static str>);

    let content = if let Some(root) = &model.root {
        render_node(
            root,
            &model,
            interactive,
            resolving,
            error,
            collector.clone(),
            on_action.clone(),
            on_open_file,
        )
    } else if model.fallback_markdown.trim().is_empty() {
        view().into_element()
    } else {
        markdown::static_block(
            model.fallback_markdown.clone(),
            theme::font_caption(),
            theme::text_secondary,
        )
        .into_element()
    };

    let needs_default_footer = interactive && !collector.borrow().has_submit_button;
    let surface_id = model.surface_id.clone();
    let revision = model.revision;
    let submit_collector = collector.clone();
    let submit_action = on_action.clone();
    let dismiss_action = on_action;
    let dismiss_id = surface_id.clone();

    let mut container = view()
        .w_full()
        .flex_col()
        .gap(px(theme::SPACING_SM))
        .child(content)
        .child(when(
            move || error.get().is_some(),
            move || {
                text(move || error.get().unwrap_or_default())
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::accent_red)
            },
        ));

    if needs_default_footer {
        let submit_id = surface_id.clone();
        container = container.child(
            view()
                .flex_row()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .pt(px(theme::SPACING_XS))
                .child(
                    action::tonal(copy::text("Dismiss", "关闭", "關閉"), move || {
                        dismiss_action(SmartCardActionEvent::Dismiss {
                            surface_id: dismiss_id.clone(),
                            revision,
                        });
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .disabled(move || resolving.get()),
                )
                .child(
                    action::solid(copy::text("Submit", "提交", "提交"), move || {
                        match submit_collector.borrow().collect_values() {
                            Ok(values) => {
                                error.set(None);
                                submit_action(SmartCardActionEvent::Submit {
                                    surface_id: submit_id.clone(),
                                    revision,
                                    action_id: Some("submit".to_string()),
                                    label: Some("Submit".to_string()),
                                    values,
                                });
                            }
                            Err(msg) => error.set(Some(msg)),
                        }
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .disabled(move || resolving.get()),
                ),
        );
    }

    container
}

#[allow(clippy::too_many_arguments)]
fn render_node(
    node: &SmartCardNode,
    model: &SmartCardModel,
    interactive: bool,
    resolving: Signal<bool>,
    error: Signal<Option<&'static str>>,
    collector: Rc<std::cell::RefCell<FormCollector>>,
    on_action: SmartCardAction,
    on_open_file: SmartCardOpenFile,
) -> AnyElement {
    match node {
        SmartCardNode::Stack {
            horizontal,
            children,
        } => {
            let mut box_view = if *horizontal {
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(theme::SPACING_SM))
            } else {
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(theme::SPACING_SM))
            };
            for child in children {
                box_view = box_view.child(render_node(
                    child,
                    model,
                    interactive,
                    resolving,
                    error,
                    collector.clone(),
                    on_action.clone(),
                    on_open_file.clone(),
                ));
            }
            box_view.into_element()
        }
        SmartCardNode::Grid { columns, children } => {
            let effective_cols = mobile_grid_columns(*columns, children);
            let mut box_view = view()
                .w_full()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(theme::SPACING_SM));
            if effective_cols == 2 {
                for pair in children.chunks(2) {
                    let mut row = view()
                        .w_full()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_stretch()
                        .gap(px(theme::SPACING_SM));
                    for child in pair {
                        row = row.child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_stretch()
                                .overflow_hidden()
                                .child(render_node(
                                    child,
                                    model,
                                    interactive,
                                    resolving,
                                    error,
                                    collector.clone(),
                                    on_action.clone(),
                                    on_open_file.clone(),
                                )),
                        );
                    }
                    box_view = box_view.child(row);
                }
            } else {
                for child in children {
                    box_view = box_view.child(render_node(
                        child,
                        model,
                        interactive,
                        resolving,
                        error,
                        collector.clone(),
                        on_action.clone(),
                        on_open_file.clone(),
                    ));
                }
            }
            box_view.into_element()
        }
        SmartCardNode::Section {
            title,
            subtitle,
            children,
        } => {
            let mut header = view()
                .w_full()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(title.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_caption()))
                        .line_height(theme::line_height_for(theme::font_caption()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground),
                );
            if let Some(sub) = subtitle {
                header = header.child(
                    text(sub.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_hint()))
                        .line_height(theme::line_height_for(theme::font_hint()))
                        .text_color(theme::text_muted),
                );
            }
            let mut col = view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_col()
                .gap(px(theme::SPACING_SM))
                .p(px(10.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::background_card)
                .border(px(1.0))
                .border_color(theme::hairline)
                .child(header);
            for child in children {
                col = col.child(render_node(
                    child,
                    model,
                    interactive,
                    resolving,
                    error,
                    collector.clone(),
                    on_action.clone(),
                    on_open_file.clone(),
                ));
            }
            col.into_element()
        }
        SmartCardNode::Tabs {
            default_tab, tabs, ..
        } => {
            if tabs.is_empty() {
                return view().into_element();
            }
            let initial_id = default_tab
                .as_ref()
                .filter(|id| tabs.iter().any(|t| &t.id == *id))
                .cloned()
                .unwrap_or_else(|| tabs[0].id.clone());
            let active_tab = signal(initial_id);

            let mut tab_bar = view()
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .flex_wrap()
                .gap(px(theme::SPACING_XS));
            for tab in tabs {
                let id_check = tab.id.clone();
                let id_press = tab.id.clone();
                let tab_label = tab.label.clone();
                let is_active = computed(move || active_tab.with(|cur| cur == &id_check));
                tab_bar = tab_bar.child(
                    button()
                        .min_h(px(36.0))
                        .px(px(theme::SPACING_SM))
                        .py(px(6.0))
                        .rounded(px(theme::RADIUS_CONTROL))
                        .bg(move || {
                            if is_active.get() {
                                theme::action_primary()
                            } else {
                                theme::fill()
                            }
                        })
                        .on_press(move || active_tab.set(id_press.clone()))
                        .child(
                            text(tab_label)
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || {
                                    if is_active.get() {
                                        theme::action_primary_label()
                                    } else {
                                        theme::foreground()
                                    }
                                }),
                        ),
                );
            }

            let mut col = view()
                .w_full()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(theme::SPACING_SM))
                .child(tab_bar);

            for tab in tabs {
                let id_check = tab.id.clone();
                let tab_content = tab.content.clone();
                let model_clone = model.clone();
                let collector_clone = collector.clone();
                let on_action_clone = on_action.clone();
                let on_open_file_clone = on_open_file.clone();
                col = col.child(when(
                    move || active_tab.with(|cur| cur == &id_check),
                    move || {
                        render_node(
                            &tab_content,
                            &model_clone,
                            interactive,
                            resolving,
                            error,
                            collector_clone.clone(),
                            on_action_clone.clone(),
                            on_open_file_clone.clone(),
                        )
                    },
                ));
            }

            col.into_element()
        }
        SmartCardNode::Divider => view()
            .w_full()
            .h(px(1.0))
            .bg(theme::hairline)
            .into_element(),
        SmartCardNode::Text {
            text: body,
            tone,
            emphasis,
            monospace,
        } => {
            let mut t = text(body.clone())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(theme::font_caption()))
                .line_height(theme::line_height_for(theme::font_caption()))
                .text_color(tone_color(*tone));
            if *emphasis {
                t = t.font_weight(FontWeight::SEMIBOLD);
            }
            if *monospace {
                t = t.font_family("monospace");
            }
            t.into_element()
        }
        SmartCardNode::Metric {
            label,
            value,
            delta,
            tone,
        } => {
            let mut card = view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_col()
                .justify_between()
                .gap(px(4.0))
                .p(px(10.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .border(px(1.0))
                .border_color(theme::hairline)
                .child(
                    text(label.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_hint()))
                        .line_height(theme::line_height_for(theme::font_hint()))
                        .text_color(theme::text_muted),
                )
                .child(
                    text(value.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_detail()))
                        .line_height(theme::line_height_for(theme::font_detail()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tone_color(*tone)),
                );
            if let Some(delta) = delta {
                card = card.child(
                    text(delta.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_secondary),
                );
            }
            card.into_element()
        }
        SmartCardNode::Badge { label, tone } => view()
            .self_start()
            .max_w(relative(1.0))
            .overflow_hidden()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(999.0))
            .bg(tone_bg_tint(*tone))
            .border(px(1.0))
            .border_color(tone_border_tint(*tone))
            .child(
                text(label.clone())
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tone_color(*tone)),
            )
            .into_element(),
        SmartCardNode::Kv { items } => {
            let mut col = view()
                .w_full()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(theme::SPACING_XS));
            for item in items {
                col = col.child(render_key_value_entry(
                    &item.key,
                    &item.value,
                    false,
                    item.monospace,
                ));
            }
            col.into_element()
        }
        SmartCardNode::Table { columns, rows } => {
            let mut col = view()
                .w_full()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(theme::SPACING_SM));
            if rows.is_empty() {
                col = col.child(
                    view()
                        .w_full()
                        .p(px(theme::SPACING_SM))
                        .rounded(px(theme::RADIUS_CONTROL))
                        .bg(theme::fill)
                        .border(px(1.0))
                        .border_color(theme::hairline)
                        .child(
                            text(copy::text("No rows", "暂无数据", "暫無資料"))
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted),
                        ),
                );
                return col.into_element();
            }
            for row in rows {
                let mut row_card = view()
                    .w_full()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .flex_col()
                    .gap(px(6.0))
                    .p(px(10.0))
                    .rounded(px(theme::RADIUS_CONTROL))
                    .bg(theme::fill)
                    .border(px(1.0))
                    .border_color(theme::hairline);
                for (i, col_def) in columns.iter().enumerate() {
                    let cell = row.get(i).map(String::as_str).unwrap_or("");
                    row_card =
                        row_card.child(render_key_value_entry(&col_def.label, cell, i == 0, false));
                }
                col = col.child(row_card);
            }
            col.into_element()
        }
        SmartCardNode::Chart {
            kind,
            title,
            labels,
            series,
            unit,
        } => render_mobile_chart(*kind, title.as_deref(), labels, series, unit.as_deref()),
        SmartCardNode::Progress {
            label,
            value,
            max,
            tone,
        } => {
            let max_val = if max.get() > 0.0 { max.get() } else { 100.0 };
            let ratio = (value.get() / max_val).clamp(0.0, 1.0);
            let pct = (ratio * 100.0).round() as i64;
            let header_label = label
                .clone()
                .unwrap_or_else(|| copy::text("Progress", "进度", "進度").to_string());
            view()
                .w_full()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            text(header_label)
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground),
                        )
                        .child(
                            text(format!(
                                "{}/{} ({pct}%)",
                                format_compact_number(value.get()),
                                format_compact_number(max_val)
                            ))
                            .flex_shrink_0()
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_muted),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(8.0))
                        .overflow_hidden()
                        .rounded(px(999.0))
                        .bg(theme::fill)
                        .child(
                            view()
                                .w(relative(ratio as f32))
                                .h(px(8.0))
                                .rounded(px(999.0))
                                .bg(tone_color(*tone)),
                        ),
                )
                .into_element()
        }
        SmartCardNode::DiffSnippet {
            path,
            hunk_header,
            lines,
            start_line,
        } => {
            let path_to_open = path.clone();
            let header_text = match start_line {
                Some(line) => format!("{path}:{line}"),
                None => path.clone(),
            };
            let mut card = view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_col()
                .gap(px(4.0))
                .p(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .border(px(1.0))
                .border_color(theme::hairline)
                .child(
                    button()
                        .w_full()
                        .min_h(px(32.0))
                        .items_center()
                        .justify_between()
                        .flex_row()
                        .active(|style| style.opacity(0.7))
                        .on_press(move || on_open_file(&path_to_open))
                        .child(
                            text(format!("↗ {header_text}"))
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .font_family("monospace")
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::accent_blue),
                        ),
                );
            if let Some(hunk) = hunk_header {
                card = card.child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(theme::diff_hunk_bg)
                        .child(
                            text(hunk.clone())
                                .w_full()
                                .min_w(px(0.0))
                                .truncate()
                                .font_family("monospace")
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        ),
                );
            }
            type ColorFn = fn() -> Hsla;
            let mut diff_lines = view().min_w(relative(1.0)).flex_col().gap(px(1.0));
            for line in lines {
                let (row_bg, txt_color): (ColorFn, ColorFn) =
                    if line.starts_with('+') && !line.starts_with("+++") {
                        (theme::diff_added_bg, theme::accent_success)
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        (theme::diff_removed_bg, theme::accent_red)
                    } else if line.starts_with("@@") {
                        (theme::diff_hunk_bg, theme::accent_blue)
                    } else {
                        (theme::fill, theme::foreground)
                    };
                diff_lines = diff_lines.child(
                    view().w_full().px(px(6.0)).py(px(1.0)).bg(row_bg).child(
                        text(line.clone())
                            .font_family("monospace")
                            .text_size(px(theme::font_hint()))
                            .text_color(txt_color),
                    ),
                );
            }
            card = card.child(
                crate::screens::session::pager::guard_horizontal_scroll(scroll().horizontal())
                    .w_full()
                    .child(diff_lines),
            );
            card.into_element()
        }
        SmartCardNode::Callout {
            title,
            text: body,
            tone,
        } => {
            let mut content = view().flex_1().min_w(px(0.0)).flex_col().gap(px(4.0));
            if let Some(title) = title {
                content = content.child(
                    text(title.clone())
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(theme::font_caption()))
                        .line_height(theme::line_height_for(theme::font_caption()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tone_color(*tone)),
                );
            }
            content = content.child(
                text(body.clone())
                    .w_full()
                    .min_w(px(0.0))
                    .text_size(px(theme::font_caption()))
                    .line_height(theme::line_height_for(theme::font_caption()))
                    .text_color(theme::foreground),
            );
            view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_stretch()
                .gap(px(theme::SPACING_SM))
                .p(px(10.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(tone_bg_tint(*tone))
                .border(px(1.0))
                .border_color(tone_border_tint(*tone))
                .child(
                    view()
                        .w(px(3.0))
                        .flex_shrink_0()
                        .rounded(px(999.0))
                        .bg(tone_color(*tone)),
                )
                .child(content)
                .into_element()
        }
        SmartCardNode::Select {
            state_key,
            label,
            description,
            options,
            default,
            required,
        } => {
            let selected = {
                let mut col_mut = collector.borrow_mut();
                col_mut
                    .selects
                    .entry(state_key.clone())
                    .or_insert_with(|| {
                        let initial = model
                            .submitted_values
                            .get(state_key)
                            .and_then(|v| v.as_str().map(ToOwned::to_owned))
                            .or_else(|| default.clone());
                        (signal(initial), *required)
                    })
                    .0
            };
            let mut col = field_header(label, description.as_deref(), *required);
            for opt in options {
                let value = opt.value.clone();
                let pressed_value = opt.value.clone();
                let label_text = opt.label.clone();
                let is_chosen =
                    computed(move || selected.with(|cur| cur.as_deref() == Some(&value)));
                col = col.child(
                    button()
                        .w_full()
                        .min_h(px(theme::TOUCH_TARGET))
                        .px(px(theme::SPACING_MD))
                        .py(px(theme::SPACING_SM))
                        .rounded(px(theme::RADIUS_CONTROL))
                        .bg(move || {
                            if is_chosen.get() {
                                theme::action_primary()
                            } else {
                                theme::fill()
                            }
                        })
                        .disabled(move || !interactive || resolving.get())
                        .on_press(move || selected.set(Some(pressed_value.clone())))
                        .child(
                            text(label_text)
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || {
                                    if is_chosen.get() {
                                        theme::action_primary_label()
                                    } else {
                                        theme::foreground()
                                    }
                                }),
                        ),
                );
            }
            col.into_element()
        }
        SmartCardNode::TextInput {
            state_key,
            label,
            description,
            placeholder,
            default,
            required,
            ..
        } => {
            let value_sig = {
                let mut col_mut = collector.borrow_mut();
                col_mut
                    .texts
                    .entry(state_key.clone())
                    .or_insert_with(|| {
                        let initial = model
                            .submitted_values
                            .get(state_key)
                            .and_then(|v| v.as_str().map(ToOwned::to_owned))
                            .or_else(|| default.clone())
                            .unwrap_or_default();
                        (signal(initial), *required)
                    })
                    .0
            };
            let initial = value_sig.get_untracked();
            let placeholder_text = placeholder.clone().unwrap_or_else(|| label.clone());
            let mut col = field_header(label, description.as_deref(), *required);
            if interactive {
                col = col.child(field::text_field_well(value_sig, move || {
                    placeholder_text.clone()
                }));
            } else {
                col = col.child(
                    view()
                        .w_full()
                        .p(px(theme::SPACING_SM))
                        .rounded(px(theme::RADIUS_CONTROL))
                        .bg(theme::fill)
                        .child(
                            text(if initial.is_empty() {
                                "—".to_string()
                            } else {
                                initial
                            })
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::foreground),
                        ),
                );
            }
            col.into_element()
        }
        SmartCardNode::CheckboxGroup {
            state_key,
            label,
            description,
            options,
            default,
            required,
        } => {
            let chosen = {
                let mut col_mut = collector.borrow_mut();
                col_mut
                    .checkboxes
                    .entry(state_key.clone())
                    .or_insert_with(|| {
                        let initial = model
                            .submitted_values
                            .get(state_key)
                            .and_then(|v| v.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|x| x.as_str().map(ToOwned::to_owned))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_else(|| default.clone());
                        (signal(initial), *required)
                    })
                    .0
            };
            let mut col = field_header(label, description.as_deref(), *required);
            for opt in options {
                let value = opt.value.clone();
                let pressed_value = opt.value.clone();
                let label_text = opt.label.clone();
                let is_checked =
                    computed(move || chosen.with(|list| list.iter().any(|item| item == &value)));
                col = col.child(
                    button()
                        .w_full()
                        .min_h(px(theme::TOUCH_TARGET))
                        .px(px(theme::SPACING_MD))
                        .py(px(theme::SPACING_SM))
                        .rounded(px(theme::RADIUS_CONTROL))
                        .bg(move || {
                            if is_checked.get() {
                                theme::action_primary()
                            } else {
                                theme::fill()
                            }
                        })
                        .disabled(move || !interactive || resolving.get())
                        .on_press(move || {
                            let mut next = chosen.get_untracked();
                            if let Some(pos) = next.iter().position(|item| item == &pressed_value) {
                                next.remove(pos);
                            } else {
                                next.push(pressed_value.clone());
                            }
                            chosen.set(next);
                        })
                        .child(
                            text(label_text)
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || {
                                    if is_checked.get() {
                                        theme::action_primary_label()
                                    } else {
                                        theme::foreground()
                                    }
                                }),
                        ),
                );
            }
            col.into_element()
        }
        SmartCardNode::Slider {
            state_key,
            label,
            description,
            min,
            max,
            step,
            default,
            unit,
        } => {
            let min_v = min.get();
            let max_v = max.get();
            let step_v = if step.get() > 0.0 { step.get() } else { 1.0 };
            let val_sig = {
                let mut col_mut = collector.borrow_mut();
                *col_mut.sliders.entry(state_key.clone()).or_insert_with(|| {
                    let initial = model
                        .submitted_values
                        .get(state_key)
                        .and_then(|v| v.as_f64())
                        .unwrap_or_else(|| default.get())
                        .clamp(min_v, max_v);
                    signal(initial)
                })
            };
            let unit_suffix = unit.clone().unwrap_or_default();
            let mut col = field_header(label, description.as_deref(), false);
            col = col.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(theme::SPACING_SM))
                    .child(
                        button()
                            .min_h(px(theme::TOUCH_TARGET))
                            .px(px(14.0))
                            .rounded(px(theme::RADIUS_CONTROL))
                            .bg(theme::fill)
                            .items_center()
                            .justify_center()
                            .disabled(move || !interactive || resolving.get())
                            .on_press(move || {
                                let next = snap_step(
                                    val_sig.get_untracked() - step_v,
                                    min_v,
                                    max_v,
                                    step_v,
                                );
                                val_sig.set(next);
                            })
                            .child(
                                text("−")
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                            ),
                    )
                    .child(
                        text(move || {
                            format!("{}{}", format_compact_number(val_sig.get()), unit_suffix)
                        })
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::primary),
                    )
                    .child(
                        button()
                            .min_h(px(theme::TOUCH_TARGET))
                            .px(px(14.0))
                            .rounded(px(theme::RADIUS_CONTROL))
                            .bg(theme::fill)
                            .items_center()
                            .justify_center()
                            .disabled(move || !interactive || resolving.get())
                            .on_press(move || {
                                let next = snap_step(
                                    val_sig.get_untracked() + step_v,
                                    min_v,
                                    max_v,
                                    step_v,
                                );
                                val_sig.set(next);
                            })
                            .child(
                                text("+")
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                            ),
                    ),
            );
            // Preset quick-tap percentages for fast touch adjustment.
            let mut ticks = view().w_full().flex_row().gap(px(4.0));
            for pct in [0u8, 25, 50, 75, 100] {
                let target = snap_step(
                    min_v + (max_v - min_v) * (pct as f64 / 100.0),
                    min_v,
                    max_v,
                    step_v,
                );
                ticks = ticks.child(
                    button()
                        .flex_1()
                        .min_h(px(30.0))
                        .rounded(px(6.0))
                        .bg(theme::fill)
                        .items_center()
                        .justify_center()
                        .disabled(move || !interactive || resolving.get())
                        .on_press(move || val_sig.set(target))
                        .child(
                            text(format!("{pct}%"))
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        ),
                );
            }
            col.child(ticks).into_element()
        }
        SmartCardNode::Switch {
            state_key,
            label,
            description,
            default,
        } => {
            let checked = {
                let mut col_mut = collector.borrow_mut();
                *col_mut
                    .switches
                    .entry(state_key.clone())
                    .or_insert_with(|| {
                        let initial = model
                            .submitted_values
                            .get(state_key)
                            .and_then(|v| v.as_bool())
                            .unwrap_or(*default);
                        signal(initial)
                    })
            };
            let mut left = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(label.clone())
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                );
            if let Some(desc) = description {
                left = left.child(
                    text(desc.clone())
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_muted),
                );
            }
            button()
                .w_full()
                .min_h(px(theme::TOUCH_TARGET))
                .px(px(theme::SPACING_MD))
                .py(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .disabled(move || !interactive || resolving.get())
                .on_press(move || checked.set(!checked.get_untracked()))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(left)
                        .child(
                            view()
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(999.0))
                                .bg(move || {
                                    if checked.get() {
                                        theme::action_primary()
                                    } else {
                                        theme::border_default()
                                    }
                                })
                                .child(
                                    text(move || {
                                        if checked.get() {
                                            copy::text("ON", "开", "開")
                                        } else {
                                            copy::text("OFF", "关", "關")
                                        }
                                    })
                                    .text_size(px(theme::font_hint()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || {
                                        if checked.get() {
                                            theme::action_primary_label()
                                        } else {
                                            theme::text_secondary()
                                        }
                                    }),
                                ),
                        ),
                )
                .into_element()
        }
        SmartCardNode::NumberInput {
            state_key,
            label,
            description,
            placeholder,
            min,
            max,
            step,
            default,
            unit,
            required,
        } => {
            let min_v = min.map(SmartCardNumber::get);
            let max_v = max.map(SmartCardNumber::get);
            let step_v = step
                .map(SmartCardNumber::get)
                .filter(|v| *v > 0.0)
                .unwrap_or(1.0);
            let value_sig = {
                let mut col_mut = collector.borrow_mut();
                col_mut
                    .numbers
                    .entry(state_key.clone())
                    .or_insert_with(|| {
                        let initial = model
                            .submitted_values
                            .get(state_key)
                            .and_then(|v| v.as_f64())
                            .or_else(|| default.map(SmartCardNumber::get))
                            .map(format_compact_number)
                            .unwrap_or_default();
                        (signal(initial), min_v, max_v, *required)
                    })
                    .0
            };
            let initial = value_sig.get_untracked();
            let placeholder_text = placeholder.clone().unwrap_or_else(|| {
                unit.as_deref()
                    .map(|u| format!("0 ({u})"))
                    .unwrap_or_else(|| "0".to_string())
            });
            let mut col = field_header(label, description.as_deref(), *required);
            if interactive {
                let mut row = view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACING_XS))
                    .child(
                        button()
                            .min_h(px(theme::TOUCH_TARGET))
                            .px(px(12.0))
                            .rounded(px(theme::RADIUS_CONTROL))
                            .bg(theme::fill)
                            .items_center()
                            .justify_center()
                            .disabled(move || resolving.get())
                            .on_press(move || {
                                let cur = value_sig
                                    .get_untracked()
                                    .trim()
                                    .parse::<f64>()
                                    .unwrap_or(0.0);
                                let mut next = cur - step_v;
                                if let Some(lo) = min_v {
                                    next = next.max(lo);
                                }
                                if let Some(hi) = max_v {
                                    next = next.min(hi);
                                }
                                value_sig.set(format_compact_number(next));
                            })
                            .child(
                                text("−")
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                            ),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(field::text_field_well(value_sig, move || {
                                placeholder_text.clone()
                            })),
                    )
                    .child(
                        button()
                            .min_h(px(theme::TOUCH_TARGET))
                            .px(px(12.0))
                            .rounded(px(theme::RADIUS_CONTROL))
                            .bg(theme::fill)
                            .items_center()
                            .justify_center()
                            .disabled(move || resolving.get())
                            .on_press(move || {
                                let cur = value_sig
                                    .get_untracked()
                                    .trim()
                                    .parse::<f64>()
                                    .unwrap_or(0.0);
                                let mut next = cur + step_v;
                                if let Some(lo) = min_v {
                                    next = next.max(lo);
                                }
                                if let Some(hi) = max_v {
                                    next = next.min(hi);
                                }
                                value_sig.set(format_compact_number(next));
                            })
                            .child(
                                text("+")
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                            ),
                    );
                if let Some(u) = unit {
                    row = row.child(
                        text(u.clone())
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::text_muted),
                    );
                }
                col = col.child(row);
            } else {
                let display = if initial.is_empty() {
                    "—".to_string()
                } else if let Some(u) = unit {
                    format!("{initial}{u}")
                } else {
                    initial
                };
                col = col.child(
                    view()
                        .w_full()
                        .p(px(theme::SPACING_SM))
                        .rounded(px(theme::RADIUS_CONTROL))
                        .bg(theme::fill)
                        .child(
                            text(display)
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::foreground),
                        ),
                );
            }
            col.into_element()
        }
        SmartCardNode::Button {
            action_id,
            label,
            kind,
            submit,
        } => {
            if *submit {
                collector.borrow_mut().has_submit_button = true;
            }
            let surface_id = model.surface_id.clone();
            let revision = model.revision;
            let action_id_owned = action_id.clone();
            let label_owned = label.clone();
            let press = move || match collector.borrow().collect_values() {
                Ok(values) => {
                    error.set(None);
                    on_action(SmartCardActionEvent::Submit {
                        surface_id: surface_id.clone(),
                        revision,
                        action_id: Some(action_id_owned.clone()),
                        label: Some(label_owned.clone()),
                        values,
                    });
                }
                Err(msg) => error.set(Some(msg)),
            };
            let btn = match kind {
                SmartCardButtonKind::Primary => action::solid(label.clone(), press),
                SmartCardButtonKind::Secondary => action::tonal(label.clone(), press),
                SmartCardButtonKind::Danger => action::tonal_danger(label.clone(), press),
            };
            btn.disabled(move || !interactive || resolving.get())
                .into_element()
        }
        SmartCardNode::FileLink {
            path,
            line,
            end_line,
            label,
        } => {
            let display = label.clone().unwrap_or_else(|| match (line, end_line) {
                (Some(s), Some(e)) if e > s => format!("{path}:{s}-{e}"),
                (Some(s), _) => format!("{path}:{s}"),
                _ => path.clone(),
            });
            let path_to_open = path.clone();
            button()
                .max_w(relative(1.0))
                .overflow_hidden()
                .min_h(px(theme::TOUCH_TARGET))
                .px(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .border(px(1.0))
                .border_color(theme::hairline)
                .items_center()
                .justify_center()
                .active(|style| style.opacity(0.65))
                .on_press(move || on_open_file(&path_to_open))
                .child(
                    text(format!("↗ {display}"))
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::accent_blue),
                )
                .into_element()
        }
    }
}

fn is_compact_grid_child(node: &SmartCardNode) -> bool {
    match node {
        SmartCardNode::Metric { .. }
        | SmartCardNode::Badge { .. }
        | SmartCardNode::Button { .. }
        | SmartCardNode::FileLink { .. } => true,
        SmartCardNode::Text { text, .. } => {
            approx_display_width(text) <= 28 && !text.contains('\n')
        }
        _ => false,
    }
}

fn mobile_grid_columns(requested: u8, children: &[SmartCardNode]) -> usize {
    if requested <= 1 || children.len() <= 1 {
        return 1;
    }
    if children.iter().all(is_compact_grid_child) {
        2
    } else {
        1
    }
}

fn approx_display_width(value: &str) -> usize {
    value
        .chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

fn should_stack_key_value(label: &str, value: &str) -> bool {
    if value.contains('\n') {
        return true;
    }
    let val_width = approx_display_width(value.trim());
    let key_width = approx_display_width(label.trim());
    val_width > 22 || key_width + val_width > 30
}

fn render_key_value_entry(
    label: &str,
    value: &str,
    emphasize_value: bool,
    monospace: bool,
) -> View {
    let display_value = if value.is_empty() { "—" } else { value };
    if should_stack_key_value(label, display_value) {
        let mut val_text = text(display_value.to_owned())
            .w_full()
            .min_w(px(0.0))
            .text_size(px(theme::font_caption()))
            .line_height(theme::line_height_for(theme::font_caption()))
            .text_color(theme::foreground);
        if emphasize_value {
            val_text = val_text.font_weight(FontWeight::SEMIBOLD);
        }
        if monospace {
            val_text = val_text.font_family("monospace");
        }
        view()
            .w_full()
            .min_w(px(0.0))
            .flex_col()
            .gap(px(2.0))
            .child(
                text(label.to_owned())
                    .w_full()
                    .min_w(px(0.0))
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
            )
            .child(val_text)
    } else {
        let mut val_text = text(display_value.to_owned())
            .flex_1()
            .min_w(px(0.0))
            .text_right()
            .text_size(px(theme::font_caption()))
            .line_height(theme::line_height_for(theme::font_caption()))
            .text_color(theme::foreground);
        if emphasize_value {
            val_text = val_text.font_weight(FontWeight::SEMIBOLD);
        } else {
            val_text = val_text.font_weight(FontWeight::MEDIUM);
        }
        if monospace {
            val_text = val_text.font_family("monospace");
        }
        view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(theme::SPACING_SM))
            .child(
                text(label.to_owned())
                    .flex_shrink_0()
                    .text_size(px(theme::font_hint()))
                    .line_height(theme::line_height_for(theme::font_caption()))
                    .text_color(theme::text_muted),
            )
            .child(val_text)
    }
}

fn render_mobile_chart(
    kind: SmartCardChartKind,
    title: Option<&str>,
    labels: &[String],
    series: &[SmartCardChartSeries],
    unit: Option<&str>,
) -> AnyElement {
    let mut card = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .p(px(10.0))
        .rounded(px(theme::RADIUS_CONTROL))
        .bg(theme::fill)
        .border(px(1.0))
        .border_color(theme::hairline);

    if let Some(title) = title {
        card = card.child(
            text(title.to_owned())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        );
    }

    let has_points = series.iter().any(|s| !s.values.is_empty());
    if series.is_empty() || !has_points {
        return card
            .child(
                text(copy::text("No chart data", "暂无图表数据", "暫無圖表資料"))
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::text_muted),
            )
            .into_element();
    }

    let unit_suffix = unit.unwrap_or("");
    if kind == SmartCardChartKind::Pie {
        let first = &series[0];
        let total: f64 = first.values.iter().map(|v| v.get().abs()).sum();
        for (idx, val) in first.values.iter().enumerate() {
            let v = val.get();
            let ratio = if total > 0.0 {
                (v.abs() / total).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let pct = (ratio * 100.0).round() as i64;
            let bar_ratio = if ratio > 0.0 {
                (ratio as f32).clamp(0.02, 1.0)
            } else {
                0.0
            };
            let lbl = labels
                .get(idx)
                .cloned()
                .unwrap_or_else(|| format!("#{}", idx + 1));
            let color_fn = chart_slot_color((idx as u8) + 1);
            card = card.child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                text(lbl)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(format!(
                                    "{}{unit_suffix} ({pct}%)",
                                    format_compact_number(v)
                                ))
                                .flex_shrink_0()
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_muted),
                            ),
                    )
                    .child(
                        view()
                            .w_full()
                            .h(px(6.0))
                            .overflow_hidden()
                            .rounded(px(999.0))
                            .bg(theme::background_card)
                            .child(
                                view()
                                    .w(relative(bar_ratio))
                                    .h(px(6.0))
                                    .rounded(px(999.0))
                                    .bg(color_fn),
                            ),
                    ),
            );
        }
        return card.into_element();
    }

    let max_abs = series
        .iter()
        .flat_map(|s| s.values.iter().map(|v| v.get().abs()))
        .fold(0.0_f64, f64::max);

    for (s_idx, s) in series.iter().enumerate() {
        let color_fn = chart_slot_color(s.color_slot.unwrap_or((s_idx as u8) + 1));
        if series.len() > 1 {
            card = card.child(
                text(s.name.clone())
                    .w_full()
                    .min_w(px(0.0))
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color_fn),
            );
        }
        for (idx, val) in s.values.iter().enumerate() {
            let v = val.get();
            let ratio = if max_abs > 0.0 {
                (v.abs() / max_abs).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let bar_ratio = if ratio > 0.0 {
                (ratio as f32).clamp(0.02, 1.0)
            } else {
                0.0
            };
            let lbl = labels
                .get(idx)
                .cloned()
                .unwrap_or_else(|| format!("#{}", idx + 1));
            let bar_color = if v < 0.0 { theme::accent_red } else { color_fn };
            card = card.child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                text(lbl)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(format!("{}{unit_suffix}", format_compact_number(v)))
                                    .flex_shrink_0()
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::text_muted),
                            ),
                    )
                    .child(
                        view()
                            .w_full()
                            .h(px(6.0))
                            .overflow_hidden()
                            .rounded(px(999.0))
                            .bg(theme::background_card)
                            .child(
                                view()
                                    .w(relative(bar_ratio))
                                    .h(px(6.0))
                                    .rounded(px(999.0))
                                    .bg(bar_color),
                            ),
                    ),
            );
        }
    }

    card.into_element()
}

fn chart_slot_color(slot: u8) -> fn() -> Hsla {
    match ((slot.saturating_sub(1)) % 6) + 1 {
        1 => theme::accent_blue,
        2 => theme::accent_success,
        3 => theme::accent_yellow,
        4 => theme::accent_purple,
        5 => theme::accent_green,
        _ => theme::accent_red,
    }
}

fn snap_step(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let clamped = value.clamp(min, max);
    if step <= 0.0 {
        return clamped;
    }
    let steps = ((clamped - min) / step).round();
    (min + steps * step).clamp(min, max)
}

fn format_compact_number(value: f64) -> String {
    if !value.is_finite() || value == 0.0 {
        return "0".to_string();
    }
    if (value - value.round()).abs() < 1e-9 && value.abs() < 1e15 {
        format!("{}", value.round() as i64)
    } else {
        let formatted = format!("{value:.4}");
        formatted
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

fn field_header(label: &str, description: Option<&str>, required: bool) -> View {
    let title = if required {
        format!("{label} *")
    } else {
        label.to_string()
    };
    let mut col = view()
        .w_full()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .child(
            text(title)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        );
    if let Some(desc) = description {
        col = col.child(
            text(desc.to_owned())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(theme::font_caption()))
                .line_height(theme::line_height_for(theme::font_caption()))
                .text_color(theme::text_muted),
        );
    }
    col
}

fn tone_color(tone: SmartCardTone) -> fn() -> Hsla {
    match tone {
        SmartCardTone::Neutral => theme::foreground,
        SmartCardTone::Accent => theme::accent_blue,
        SmartCardTone::Success => theme::accent_success,
        SmartCardTone::Warning => theme::accent_yellow,
        SmartCardTone::Danger => theme::accent_red,
    }
}

fn tone_bg_tint(tone: SmartCardTone) -> fn() -> Hsla {
    match tone {
        SmartCardTone::Neutral => theme::fill,
        SmartCardTone::Accent => accent_tint_bg,
        SmartCardTone::Success => success_tint_bg,
        SmartCardTone::Warning => warning_tint_bg,
        SmartCardTone::Danger => danger_tint_bg,
    }
}

fn tone_border_tint(tone: SmartCardTone) -> fn() -> Hsla {
    match tone {
        SmartCardTone::Neutral => theme::hairline,
        SmartCardTone::Accent => accent_tint_border,
        SmartCardTone::Success => success_tint_border,
        SmartCardTone::Warning => warning_tint_border,
        SmartCardTone::Danger => danger_tint_border,
    }
}

fn accent_tint_bg() -> Hsla {
    theme::tint(theme::accent_blue())
}

fn success_tint_bg() -> Hsla {
    theme::tint(theme::accent_success())
}

fn warning_tint_bg() -> Hsla {
    theme::tint(theme::accent_yellow())
}

fn danger_tint_bg() -> Hsla {
    theme::tint(theme::accent_red())
}

fn accent_tint_border() -> Hsla {
    theme::accent_blue().opacity(0.32)
}

fn success_tint_border() -> Hsla {
    theme::accent_success().opacity(0.32)
}

fn warning_tint_border() -> Hsla {
    theme::accent_yellow().opacity(0.35)
}

fn danger_tint_border() -> Hsla {
    theme::accent_red().opacity(0.32)
}

fn status_label(status: SmartCardStatus) -> &'static str {
    match status {
        SmartCardStatus::Streaming => copy::text("Updating", "更新中", "更新中"),
        SmartCardStatus::Waiting => copy::text("Waiting for input", "等待输入", "等待輸入"),
        SmartCardStatus::Active => copy::text("Active", "活跃", "活躍"),
        SmartCardStatus::Settled => copy::text("Submitted", "已提交", "已提交"),
        SmartCardStatus::Dismissed => copy::text("Dismissed", "已关闭", "已關閉"),
        SmartCardStatus::Error => copy::text("Error", "错误", "錯誤"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_inline_html_height_clamps_within_bounds() {
        assert_eq!(clamp_mobile_inline_html_height(100.0), 220.0);
        assert_eq!(clamp_mobile_inline_html_height(360.0), 360.0);
        assert_eq!(clamp_mobile_inline_html_height(980.0), 520.0);
        assert_eq!(clamp_mobile_inline_html_height(f32::NAN), 380.0);
    }

    #[test]
    fn mobile_inline_bridge_message_parses_resize_action_and_mcp() {
        assert_eq!(
            parse_mobile_inline_bridge_message(r#"{"type":"vibex:resize","height":440}"#),
            Some(MobileInlineBridgeMessage::Resize(440.0))
        );
        assert_eq!(
            parse_mobile_inline_bridge_message(r#"{"type":"vibex:resize","height":900}"#),
            Some(MobileInlineBridgeMessage::Resize(520.0))
        );
        assert_eq!(
            parse_mobile_inline_bridge_message(r#"{"type":"vibex:resize","height":20}"#),
            None
        );

        let parsed_action = parse_mobile_inline_bridge_message(
            r#"{"type":"vibex:action","actionId":"apply","payload":{"preset":"fast"}}"#,
        );
        let mut expected_values = BTreeMap::new();
        expected_values.insert("preset".to_owned(), serde_json::json!("fast"));
        assert_eq!(
            parsed_action,
            Some(MobileInlineBridgeMessage::Action {
                action_id: Some("apply".to_owned()),
                label: None,
                values: expected_values,
            })
        );

        assert_eq!(
            parse_mobile_inline_bridge_message(
                r#"{"type":"vibex:mcp_request","requestId":"mcp_1","method":"ui/open-link"}"#
            ),
            Some(MobileInlineBridgeMessage::McpRequest)
        );
    }

    #[test]
    fn smart_card_grid_uses_two_columns_for_compact_metrics_and_one_for_wide_nodes() {
        let metrics = vec![
            SmartCardNode::Metric {
                label: "Committed".to_owned(),
                value: "2 commits".to_owned(),
                delta: None,
                tone: SmartCardTone::Neutral,
            },
            SmartCardNode::Metric {
                label: "Clippy".to_owned(),
                value: "Pass".to_owned(),
                delta: None,
                tone: SmartCardTone::Success,
            },
            SmartCardNode::Metric {
                label: "Crates".to_owned(),
                value: "39 / 42".to_owned(),
                delta: None,
                tone: SmartCardTone::Success,
            },
            SmartCardNode::Metric {
                label: "Failures".to_owned(),
                value: "15 cases".to_owned(),
                delta: None,
                tone: SmartCardTone::Danger,
            },
        ];
        assert_eq!(mobile_grid_columns(4, &metrics), 2);
        assert_eq!(mobile_grid_columns(2, &metrics), 2);
        assert_eq!(mobile_grid_columns(1, &metrics), 1);
        assert_eq!(mobile_grid_columns(4, &metrics[..1]), 1);

        let mixed = vec![
            metrics[0].clone(),
            SmartCardNode::Callout {
                title: Some("Note".to_owned()),
                text: "Wide callout".to_owned(),
                tone: SmartCardTone::Warning,
            },
        ];
        assert_eq!(mobile_grid_columns(2, &mixed), 1);
    }

    #[test]
    fn key_value_stacking_keeps_short_cells_inline_and_stacks_long_cells() {
        assert!(!should_stack_key_value("提交", "026df6d1"));
        assert!(!should_stack_key_value("Crate", "vibex-desktop"));
        assert!(!should_stack_key_value("失败数", "7 / 2322"));
        assert!(should_stack_key_value(
            "修复内容",
            "补齐 DELEGATION_TASK_COLUMNS 缺失的 wake_mode / collaboration_kind"
        ));
        assert!(should_stack_key_value(
            "失败用例与原因摘要",
            "6 个 app.rs 源码字面量契约断言过时 + 1 个 team_tests.rs 测试失败"
        ));
        assert!(should_stack_key_value("Notes", "line 1\nline 2"));
    }

    #[test]
    fn sheet_stays_open_on_toggle_pin_and_closes_on_quote_submit_dismiss() {
        assert!(!should_close_sheet_on_action(
            &SmartCardActionEvent::TogglePin {
                surface_id: "s1".to_owned(),
                pinned: true,
            }
        ));
        assert!(should_close_sheet_on_action(&SmartCardActionEvent::Quote {
            surface_id: "s1".to_owned(),
            revision: 1,
            title: "Report".to_owned(),
            origin_label: "Agent UI".to_owned(),
            summary: None,
            selected_values: BTreeMap::new(),
        }));
        assert!(should_close_sheet_on_action(
            &SmartCardActionEvent::Dismiss {
                surface_id: "s1".to_owned(),
                revision: 1,
            }
        ));
        assert!(should_close_sheet_on_action(
            &SmartCardActionEvent::Submit {
                surface_id: "s1".to_owned(),
                revision: 1,
                action_id: Some("submit".to_owned()),
                label: None,
                values: BTreeMap::new(),
            }
        ));
    }

    #[test]
    fn all_semantic_tones_resolve_to_distinct_theme_functions() {
        // Guard against falling back to an undefined token like "success" which
        // previously resolved to TRANSPARENT when the theme is loaded.
        assert!(std::ptr::fn_addr_eq(
            tone_color(SmartCardTone::Success),
            theme::accent_success as fn() -> Hsla,
        ));
        assert!(std::ptr::fn_addr_eq(
            tone_color(SmartCardTone::Warning),
            theme::accent_yellow as fn() -> Hsla,
        ));
        assert!(std::ptr::fn_addr_eq(
            tone_color(SmartCardTone::Accent),
            theme::accent_blue as fn() -> Hsla,
        ));
        assert!(std::ptr::fn_addr_eq(
            tone_color(SmartCardTone::Danger),
            theme::accent_red as fn() -> Hsla,
        ));
        assert!(std::ptr::fn_addr_eq(
            tone_color(SmartCardTone::Neutral),
            theme::foreground as fn() -> Hsla,
        ));
    }

    #[component]
    fn SmartCardFallbackMarkdownRoot() -> impl IntoElement {
        let model = SmartCardModel {
            surface_id: "surf-md-fallback".to_owned(),
            revision: 1,
            title: "Build Summary".to_owned(),
            status: SmartCardStatus::Active,
            blocking: false,
            is_html: false,
            is_mcp_app: false,
            pinned: false,
            origin_label: "Agent UI".to_owned(),
            summary: String::new(),
            fallback_markdown: "All **checks** passed with `clippy`.".to_owned(),
            root: None,
            submitted_values: BTreeMap::new(),
            has_wide_table: false,
            input_field_count: 0,
            preferred_height_px: None,
            inline_html: None,
        };
        view().size_full().child(timeline_smart_card(
            model,
            signal(false),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
        ))
    }

    #[test]
    fn smart_card_fallback_body_renders_markdown_natively() {
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        let mut config = EngineConfig::new(Root::of::<SmartCardFallbackMarkdownRoot>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("Build Summary").unwrap();
        app.wait_for("All checks passed with clippy.").unwrap();
    }
}
