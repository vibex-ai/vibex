//! Native mobile renderer for declarative Agent UI surfaces.
//!
//! Renders structured declarative cards with `nsh` platform controls and the
//! shared mobile design tokens. Wide tables (`> 3` columns) and dense forms
//! (`> 5` inputs) open in a bottom sheet so narrow viewports never clip or
//! force horizontal zooming.

use std::collections::BTreeMap;
use std::rc::Rc;

use nsh_base::{ButtonElement, button};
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

/// Pure-UI representation of the Phase-1 declarative node vocabulary.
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
    pub summary: String,
    pub fallback_markdown: String,
    pub root: Option<SmartCardNode>,
    pub submitted_values: BTreeMap<String, serde_json::Value>,
    pub has_wide_table: bool,
    pub input_field_count: usize,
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
}

/// Inline timeline representation of a declarative UI surface.
///
/// - Settled/dismissed/error surfaces collapse to a single summary row that
///   opens the read-only review sheet on tap.
/// - Dense forms / wide tables show a summary card with an "Open" action that
///   launches the interactive bottom sheet.
/// - Compact passive or interactive cards render natively inline.
pub fn timeline_smart_card(
    model: SmartCardModel,
    resolving: Signal<bool>,
    on_action: SmartCardAction,
    on_open_file: SmartCardOpenFile,
    on_open_sheet: Rc<dyn Fn(SmartCardModel)>,
) -> impl IntoElement {
    if model.status.is_terminal() || model.prefers_sheet() {
        return compact_summary_card(model, on_open_sheet).into_element();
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
                .child(card_header(&model, move || open_sheet(card_for_sheet.clone())))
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
                .child(card_header(&model, move || {
                    on_open_sheet(model_for_sheet.clone());
                }))
                .child(
                    scroll().max_h(px(280.0)).child(smart_card_body(
                        model,
                        true,
                        resolving,
                        on_action,
                        on_open_file,
                    )),
                ),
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
                    .child(
                        scroll().max_h(px(460.0)).child(
                            sheet::sheet_body().child(smart_card_body(
                                model,
                                interactive,
                                resolving,
                                on_action_wrapped,
                                on_open_file.clone(),
                            )),
                        ),
                    )
                    .into_element()
            },
        ),
    )
}

fn compact_summary_card(
    model: SmartCardModel,
    on_open_sheet: Rc<dyn Fn(SmartCardModel)>,
) -> ButtonElement {
    let status_text = status_label(model.status);
    let summary_text = if model.summary.is_empty() {
        status_text.to_owned()
    } else {
        model.summary.clone()
    };
    let title = model.title.clone();
    let is_waiting = model.is_waiting_interactive();
    button()
        .w_full()
        .mt(px(theme::SPACING_SM))
        .min_h(px(theme::TOUCH_TARGET))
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
        .active(|style| style.opacity(0.8))
        .on_press(move || on_open_sheet(model.clone()))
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
                                .child(origin_badge())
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
        )
}

fn origin_badge() -> View {
    view()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(theme::fill)
        .child(
            text(copy::text("Agent UI", "智能界面", "智慧介面"))
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_secondary),
        )
}

fn header_title_row(model: &SmartCardModel) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_XS))
        .child(origin_badge())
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

fn card_header(model: &SmartCardModel, on_expand: impl Fn() + 'static) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(theme::SPACING_SM))
        .child(header_title_row(model))
        .child(
            button()
                .min_h(px(32.0))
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
        )
}

struct FormCollector {
    texts: Vec<(String, Signal<String>, bool)>,
    selects: Vec<(String, Signal<Option<String>>, bool)>,
    checkboxes: Vec<(String, Signal<Vec<String>>, bool)>,
    has_submit_button: bool,
}

impl FormCollector {
    fn new() -> Self {
        Self {
            texts: Vec::new(),
            selects: Vec::new(),
            checkboxes: Vec::new(),
            has_submit_button: false,
        }
    }

    fn collect_values(&self) -> Result<BTreeMap<String, serde_json::Value>, &'static str> {
        let mut out = BTreeMap::new();
        for (key, sig, required) in &self.texts {
            let val = sig.get_untracked();
            if *required && val.trim().is_empty() {
                return Err("Fill in the required fields.");
            }
            out.insert(key.clone(), serde_json::Value::String(val));
        }
        for (key, sig, required) in &self.selects {
            match sig.get_untracked() {
                Some(val) => {
                    out.insert(key.clone(), serde_json::Value::String(val));
                }
                None if *required => return Err("Select an option for each required field."),
                None => {}
            }
        }
        for (key, sig, required) in &self.checkboxes {
            let vals = sig.get_untracked();
            if *required && vals.is_empty() {
                return Err("Choose at least one option for each required field.");
            }
            out.insert(
                key.clone(),
                serde_json::Value::Array(
                    vals.into_iter().map(serde_json::Value::String).collect(),
                ),
            );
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
                view().w_full().flex_row().flex_wrap().gap(px(theme::SPACING_SM))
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
        SmartCardNode::Callout { title, text: body, tone } => {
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
            let initial = model
                .submitted_values
                .get(state_key)
                .and_then(|v| v.as_str().map(ToOwned::to_owned))
                .or_else(|| default.clone());
            let selected = signal(initial);
            collector
                .borrow_mut()
                .selects
                .push((state_key.clone(), selected, *required));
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
            let initial = model
                .submitted_values
                .get(state_key)
                .and_then(|v| v.as_str().map(ToOwned::to_owned))
                .or_else(|| default.clone())
                .unwrap_or_default();
            let value_sig = signal(initial.clone());
            collector
                .borrow_mut()
                .texts
                .push((state_key.clone(), value_sig, *required));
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
            let chosen = signal(initial);
            collector
                .borrow_mut()
                .checkboxes
                .push((state_key.clone(), chosen, *required));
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
            let press = move || {
                match collector.borrow().collect_values() {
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
                }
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
