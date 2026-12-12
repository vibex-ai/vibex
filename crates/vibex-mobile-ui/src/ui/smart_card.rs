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
    ui::{action, field, sheet},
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
            "MCP App".to_owned()
        } else if self.is_html {
            "Agent Canvas".to_owned()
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
    view()
        .w_full()
        .pt(px(theme::SPACING_SM))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(theme::SPACING_SM))
                .p(px(theme::SPACING_MD))
                .rounded(px(theme::RADIUS_CARD))
                .bg(theme::background_card)
                .border(px(1.0))
                .border_color(if interactive {
                    theme::primary
                } else {
                    theme::border_default
                })
                .child(card_header(&model, on_action.clone(), move || {
                    open_sheet(card_for_sheet.clone())
                }))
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
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_XS))
        .px(px(theme::SPACING_MD))
        .py(px(6.0))
        .child(
            text(copy::text("Pinned", "已置顶", "已釘選"))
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
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    text(origin)
                                        .text_size(px(theme::font_micro()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if is_mcp_app {
                                            theme::primary
                                        } else {
                                            theme::text_secondary
                                        }),
                                )
                                .child(
                                    text(title)
                                        .max_w(px(140.0))
                                        .truncate()
                                        .text_size(px(theme::font_micro()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::foreground),
                                ),
                        ),
                )
                .child(
                    button()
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
        .bg(theme::background_card)
        .border_b(px(1.0))
        .border_color(theme::border_default)
        .child(scroll().horizontal().child(row))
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
                    .flex_col()
                    .gap(px(theme::SPACING_SM))
                    .p(px(theme::SPACING_MD))
                    .rounded(px(theme::RADIUS_CARD))
                    .bg(theme::background_card)
                    .border(px(1.0))
                    .border_color(theme::primary)
                    .child(header_title_row(&model))
                    .child(
                        text(copy::text(
                            "This interactive card has multiple fields or a wide table. Open it in full view to complete.",
                            "此交互卡片包含较多字段或宽表格，点击打开完整表单视图。",
                            "此互動卡片包含較多欄位或寬表格，點擊開啟完整表單檢視。",
                        ))
                        .text_size(px(theme::font_caption()))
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
    view()
        .w_full()
        .flex_shrink_0()
        .px(px(theme::SPACING_MD))
        .pb(px(theme::SPACING_XS))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(theme::SPACING_SM))
                .p(px(theme::SPACING_MD))
                .rounded(px(theme::RADIUS_CARD))
                .bg(theme::background_card)
                .border(px(1.0))
                .border_color(theme::primary)
                .child(card_header(&model, on_action.clone(), move || {
                    on_open_sheet(model_for_sheet.clone());
                }))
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

/// Full bottom sheet for complex/wide or expanded declarative UI surfaces.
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
                let title = model.title.clone();
                let on_action_wrapped: SmartCardAction = {
                    let on_action = on_action.clone();
                    Rc::new(move |event| {
                        active_sheet.set(None);
                        on_action(event);
                    })
                };
                view()
                    .w_full()
                    .flex_col()
                    .child(sheet::sheet_header(title, close))
                    .child(scroll().max_h(px(460.0)).child(sheet::sheet_body().child(
                        smart_card_body(
                            model,
                            interactive,
                            resolving,
                            on_action_wrapped,
                            on_open_file.clone(),
                        ),
                    )))
                    .into_element()
            },
        ),
    )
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
    let excerpt: String = model
        .fallback_markdown
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join("\n");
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
                                    view().p(px(theme::SPACING_SM)).child(
                                        text(fallback_excerpt.clone())
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::text_secondary),
                                    )
                                }
                            },
                        )),
                )
            })
            .when(!has_inline_html && !excerpt.is_empty(), |card| {
                card.child(
                    text(excerpt.clone())
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_secondary),
                )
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
                                copy::text("Full Screen", "全屏预览", "全螢幕預覽")
                            } else {
                                copy::text("Open Preview", "打开预览", "開啟預覽")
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
    let pin_id = model.surface_id.clone();
    let pin_action = on_action.clone();
    let quote_event = model.quote_event();
    let quote_action = on_action;
    let open_model = model.clone();

    view()
        .w_full()
        .mt(px(theme::SPACING_SM))
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .px(px(theme::SPACING_MD))
        .py(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_CARD))
        .bg(theme::background_card)
        .border(px(1.0))
        .border_color(if is_waiting {
            theme::primary
        } else {
            theme::border_default
        })
        .child(
            button()
                .w_full()
                .min_h(px(36.0))
                .active(|style| style.opacity(0.8))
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
                                .gap(px(2.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_XS))
                                        .child(origin_badge(&model))
                                        .child(
                                            text(title)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme::font_detail()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::foreground),
                                        ),
                                )
                                .child(
                                    text(summary_text)
                                        .truncate()
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_muted),
                                ),
                        )
                        .child(
                            text(if is_waiting {
                                copy::text("Open", "打开", "開啟")
                            } else {
                                copy::text("View", "查看", "檢視")
                            })
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::primary),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(theme::SPACING_XS))
                .child(
                    button()
                        .min_h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme::fill)
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.65))
                        .on_press(move || quote_action(quote_event.clone()))
                        .child(
                            text(copy::text("Quote", "引用", "引用"))
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        ),
                )
                .child(
                    button()
                        .min_h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme::fill)
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.65))
                        .on_press(move || {
                            pin_action(SmartCardActionEvent::TogglePin {
                                surface_id: pin_id.clone(),
                                pinned: !is_pinned,
                            });
                        })
                        .child(
                            text(if is_pinned {
                                copy::text("Unpin", "取消置顶", "取消釘選")
                            } else {
                                copy::text("Pin", "置顶", "釘選")
                            })
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_secondary),
                        ),
                ),
        )
}

fn origin_badge(model: &SmartCardModel) -> View {
    view()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(theme::fill)
        .child(
            text(model.effective_origin_label())
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if model.is_mcp_app {
                    theme::primary
                } else {
                    theme::text_secondary
                }),
        )
}

fn header_title_row(model: &SmartCardModel) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_XS))
        .child(origin_badge(model))
        .child(
            text(model.title.clone())
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        )
}

fn card_header(
    model: &SmartCardModel,
    on_action: SmartCardAction,
    on_expand: impl Fn() + 'static,
) -> View {
    let is_pinned = model.pinned;
    let pin_id = model.surface_id.clone();
    let pin_action = on_action.clone();
    let quote_event = model.quote_event();
    let quote_action = on_action;

    view()
        .w_full()
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .child(header_title_row(model))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(theme::SPACING_XS))
                .child(
                    button()
                        .min_h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme::fill)
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.65))
                        .on_press(move || {
                            pin_action(SmartCardActionEvent::TogglePin {
                                surface_id: pin_id.clone(),
                                pinned: !is_pinned,
                            });
                        })
                        .child(
                            text(if is_pinned {
                                copy::text("Unpin", "取消置顶", "取消釘選")
                            } else {
                                copy::text("Pin", "置顶", "釘選")
                            })
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_secondary),
                        ),
                )
                .child(
                    button()
                        .min_h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme::fill)
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.65))
                        .on_press(move || quote_action(quote_event.clone()))
                        .child(
                            text(copy::text("Quote", "引用", "引用"))
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        ),
                )
                .child(
                    button()
                        .min_h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme::fill)
                        .items_center()
                        .justify_center()
                        .active(|style| style.opacity(0.65))
                        .on_press(on_expand)
                        .child(
                            text(copy::text("Expand", "展开", "展開"))
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        ),
                ),
        )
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
                return Err("Fill in the required fields.");
            }
            out.insert(key.clone(), serde_json::Value::String(val));
        }
        for (key, (sig, required)) in &self.selects {
            match sig.get_untracked() {
                Some(val) => {
                    out.insert(key.clone(), serde_json::Value::String(val));
                }
                None if *required => return Err("Select an option for each required field."),
                None => {}
            }
        }
        for (key, (sig, required)) in &self.checkboxes {
            let vals = sig.get_untracked();
            if *required && vals.is_empty() {
                return Err("Choose at least one option for each required field.");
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
                    return Err("Fill in the required numeric fields.");
                }
                continue;
            }
            let parsed = trimmed
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or("Enter a valid number.")?;
            if let Some(lo) = min
                && parsed < *lo
            {
                return Err("Value is below the allowed minimum.");
            }
            if let Some(hi) = max
                && parsed > *hi
            {
                return Err("Value exceeds the allowed maximum.");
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
    } else {
        text(model.fallback_markdown.clone())
            .text_size(px(theme::font_caption()))
            .text_color(theme::text_secondary)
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
                    .flex_row()
                    .flex_wrap()
                    .gap(px(theme::SPACING_SM))
            } else {
                view().w_full().flex_col().gap(px(theme::SPACING_SM))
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
        SmartCardNode::Grid { children, .. } => {
            // Mobile adapts grids into a clean vertical flow with breathing room.
            let mut box_view = view().w_full().flex_col().gap(px(theme::SPACING_SM));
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
        SmartCardNode::Section {
            title,
            subtitle,
            children,
        } => {
            let mut col = view().w_full().flex_col().gap(px(theme::SPACING_XS)).child(
                text(title.clone())
                    .text_size(px(theme::font_detail()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground),
            );
            if let Some(sub) = subtitle {
                col = col.child(
                    text(sub.clone())
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_muted),
                );
            }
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
            .bg(theme::border_default)
            .into_element(),
        SmartCardNode::Text {
            text: body,
            tone,
            emphasis,
            ..
        } => {
            let mut t = text(body.clone())
                .text_size(px(theme::font_caption()))
                .line_height(theme::line_height_for(theme::font_caption()))
                .text_color(tone_color(*tone));
            if *emphasis {
                t = t.font_weight(FontWeight::SEMIBOLD);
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
                .flex_col()
                .gap(px(2.0))
                .p(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .child(
                    text(label.clone())
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_muted),
                )
                .child(
                    text(value.clone())
                        .text_size(px(theme::font_heading()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tone_color(*tone)),
                );
            if let Some(delta) = delta {
                card = card.child(
                    text(delta.clone())
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_secondary),
                );
            }
            card.into_element()
        }
        SmartCardNode::Badge { label, tone } => view()
            .self_start()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(999.0))
            .bg(theme::fill)
            .child(
                text(label.clone())
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tone_color(*tone)),
            )
            .into_element(),
        SmartCardNode::Kv { items } => {
            let mut col = view().w_full().flex_col().gap(px(theme::SPACING_XS));
            for item in items {
                col = col.child(
                    view()
                        .w_full()
                        .flex_row()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            text(item.key.clone())
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted),
                        )
                        .child(
                            text(item.value.clone())
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground),
                        ),
                );
            }
            col.into_element()
        }
        SmartCardNode::Table { columns, rows } => {
            let mut col = view().w_full().flex_col().gap(px(theme::SPACING_XS));
            for row in rows {
                let mut row_card = view()
                    .w_full()
                    .flex_col()
                    .gap(px(2.0))
                    .p(px(theme::SPACING_SM))
                    .rounded(px(theme::RADIUS_CONTROL))
                    .bg(theme::fill);
                for (i, col_def) in columns.iter().enumerate() {
                    let cell = row.get(i).cloned().unwrap_or_default();
                    row_card = row_card.child(
                        view()
                            .w_full()
                            .flex_row()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                text(col_def.label.clone())
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::text_muted),
                            )
                            .child(
                                text(cell)
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::foreground),
                            ),
                    );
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
            let bar_px = (ratio as f32 * 220.0).clamp(0.0, 220.0);
            let header_label = label
                .clone()
                .unwrap_or_else(|| copy::text("Progress", "进度", "進度").to_string());
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .justify_between()
                        .child(
                            text(header_label)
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
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_muted),
                        ),
                )
                .child(
                    view()
                        .w(px(220.0))
                        .h(px(8.0))
                        .rounded(px(999.0))
                        .bg(theme::fill)
                        .child(
                            view()
                                .w(px(bar_px))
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
                .flex_col()
                .gap(px(2.0))
                .p(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .border(px(1.0))
                .border_color(theme::border_default)
                .child(
                    button()
                        .w_full()
                        .min_h(px(32.0))
                        .items_center()
                        .justify_between()
                        .flex_row()
                        .on_press(move || on_open_file(&path_to_open))
                        .child(
                            text(format!("↗ {header_text}"))
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::primary),
                        ),
                );
            if let Some(hunk) = hunk_header {
                card = card.child(
                    view()
                        .w_full()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(theme::diff_hunk_bg)
                        .child(
                            text(hunk.clone())
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_secondary),
                        ),
                );
            }
            type ColorFn = fn() -> Hsla;
            for line in lines {
                let (row_bg, txt_color): (ColorFn, ColorFn) =
                    if line.starts_with('+') && !line.starts_with("+++") {
                        (theme::diff_added_bg, success_color)
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        (theme::diff_removed_bg, theme::accent_red)
                    } else if line.starts_with("@@") {
                        (theme::diff_hunk_bg, theme::primary)
                    } else {
                        (theme::fill, theme::foreground)
                    };
                card = card.child(
                    view().w_full().px(px(6.0)).py(px(1.0)).bg(row_bg).child(
                        text(line.clone())
                            .text_size(px(theme::font_hint()))
                            .text_color(txt_color),
                    ),
                );
            }
            card.into_element()
        }
        SmartCardNode::Callout {
            title,
            text: body,
            tone,
        } => {
            let mut card = view()
                .w_full()
                .flex_col()
                .gap(px(2.0))
                .p(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .border(px(1.0))
                .border_color(tone_color(*tone));
            if let Some(title) = title {
                card = card.child(
                    text(title.clone())
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tone_color(*tone)),
                );
            }
            card.child(
                text(body.clone())
                    .text_size(px(theme::font_caption()))
                    .text_color(theme::foreground),
            )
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
                .min_h(px(theme::TOUCH_TARGET))
                .px(px(theme::SPACING_SM))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .items_center()
                .justify_center()
                .active(|style| style.opacity(0.65))
                .on_press(move || on_open_file(&path_to_open))
                .child(
                    text(format!("↗ {display}"))
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::primary),
                )
                .into_element()
        }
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
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .p(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_CONTROL))
        .bg(theme::fill);

    if let Some(title) = title {
        card = card.child(
            text(title.to_owned())
                .text_size(px(theme::font_detail()))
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
            let bar_px = (ratio as f32 * 200.0).clamp(2.0, 200.0);
            let lbl = labels
                .get(idx)
                .cloned()
                .unwrap_or_else(|| format!("#{}", idx + 1));
            let color_fn = chart_slot_color((idx as u8) + 1);
            card = card.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .justify_between()
                            .child(
                                text(lbl)
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(format!(
                                    "{}{unit_suffix} ({pct}%)",
                                    format_compact_number(v)
                                ))
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_muted),
                            ),
                    )
                    .child(
                        view()
                            .w(px(200.0))
                            .h(px(6.0))
                            .rounded(px(999.0))
                            .bg(theme::background_card)
                            .child(
                                view()
                                    .w(px(bar_px))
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
            let bar_px = (ratio as f32 * 200.0).clamp(2.0, 200.0);
            let lbl = labels
                .get(idx)
                .cloned()
                .unwrap_or_else(|| format!("#{}", idx + 1));
            let bar_color = if v < 0.0 { theme::accent_red } else { color_fn };
            card = card.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .justify_between()
                            .child(
                                text(lbl)
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(format!("{}{unit_suffix}", format_compact_number(v)))
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::text_muted),
                            ),
                    )
                    .child(
                        view()
                            .w(px(200.0))
                            .h(px(6.0))
                            .rounded(px(999.0))
                            .bg(theme::background_card)
                            .child(
                                view()
                                    .w(px(bar_px))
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
        1 => theme::primary,
        2 => theme::accent_green,
        3 => theme::accent_yellow,
        4 => theme::accent_purple,
        5 => theme::accent_blue,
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
    let mut col = view().w_full().flex_col().gap(px(theme::SPACING_XS)).child(
        text(title)
            .text_size(px(theme::font_detail()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::foreground),
    );
    if let Some(desc) = description {
        col = col.child(
            text(desc.to_owned())
                .text_size(px(theme::font_caption()))
                .text_color(theme::text_muted),
        );
    }
    col
}

fn tone_color(tone: SmartCardTone) -> fn() -> Hsla {
    match tone {
        SmartCardTone::Neutral => theme::foreground,
        SmartCardTone::Accent => theme::primary,
        SmartCardTone::Success => success_color,
        SmartCardTone::Warning => warning_color,
        SmartCardTone::Danger => theme::accent_red,
    }
}

fn success_color() -> Hsla {
    theme::color_token("success")
}

fn warning_color() -> Hsla {
    theme::color_token("warning")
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
}
