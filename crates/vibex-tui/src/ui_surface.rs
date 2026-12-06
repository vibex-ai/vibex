//! Terminal rendering and interactive form step helpers for declarative UI surfaces.

use vibex_core::{
    UiChartKind, UiNode, UiNodeKind, UiNumber, UiOption, UiSpecDocument, UiSurfacePayload,
};

/// One interactive step inside the TUI UI-surface modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiSurfaceStep {
    Select {
        state_key: String,
        label: String,
        description: Option<String>,
        options: Vec<UiOption>,
        required: bool,
    },
    TextInput {
        state_key: String,
        label: String,
        description: Option<String>,
        placeholder: Option<String>,
        required: bool,
    },
    CheckboxGroup {
        state_key: String,
        label: String,
        description: Option<String>,
        options: Vec<UiOption>,
        required: bool,
    },
    Slider {
        state_key: String,
        label: String,
        description: Option<String>,
        min: UiNumber,
        max: UiNumber,
        step: UiNumber,
        default: UiNumber,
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
        min: Option<UiNumber>,
        max: Option<UiNumber>,
        step: Option<UiNumber>,
        unit: Option<String>,
        required: bool,
    },
    Actions {
        buttons: Vec<UiSurfaceActionChoice>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiSurfaceActionChoice {
    pub action_id: Option<String>,
    pub label: String,
    pub is_dismiss: bool,
}

impl UiSurfaceStep {
    pub fn title(&self) -> &str {
        match self {
            Self::Select { label, .. }
            | Self::TextInput { label, .. }
            | Self::CheckboxGroup { label, .. }
            | Self::Slider { label, .. }
            | Self::Switch { label, .. }
            | Self::NumberInput { label, .. } => label.as_str(),
            Self::Actions { .. } => "Action",
        }
    }

    pub fn is_text_input(&self) -> bool {
        matches!(self, Self::TextInput { .. } | Self::NumberInput { .. })
    }

    pub fn is_slider(&self) -> bool {
        matches!(self, Self::Slider { .. })
    }

    pub fn choice_count(&self) -> usize {
        match self {
            Self::Select { options, .. } | Self::CheckboxGroup { options, .. } => options.len(),
            Self::TextInput { .. }
            | Self::Slider { .. }
            | Self::Switch { .. }
            | Self::NumberInput { .. } => 0,
            Self::Actions { buttons } => buttons.len(),
        }
    }
}

/// Extracts ordered interactive steps (each input field followed by the action
/// buttons step) for keyboard-driven TUI completion.
pub fn extract_steps(surface: &UiSurfacePayload) -> Vec<UiSurfaceStep> {
    let mut steps = Vec::new();
    let mut buttons = Vec::new();
    if let Some(spec) = &surface.spec {
        collect_steps(&spec.root, &mut steps, &mut buttons);
    }
    if buttons.is_empty() && !steps.is_empty() {
        buttons.push(UiSurfaceActionChoice {
            action_id: Some("submit".to_string()),
            label: "Submit".to_string(),
            is_dismiss: false,
        });
    }
    buttons.push(UiSurfaceActionChoice {
        action_id: None,
        label: "Dismiss".to_string(),
        is_dismiss: true,
    });
    steps.push(UiSurfaceStep::Actions { buttons });
    steps
}

fn collect_steps(
    node: &UiNode,
    steps: &mut Vec<UiSurfaceStep>,
    buttons: &mut Vec<UiSurfaceActionChoice>,
) {
    match &node.kind {
        UiNodeKind::Stack { children, .. }
        | UiNodeKind::Grid { children, .. }
        | UiNodeKind::Section { children, .. } => {
            for child in children {
                collect_steps(child, steps, buttons);
            }
        }
        UiNodeKind::Tabs { tabs, .. } => {
            for tab in tabs {
                for child in &tab.children {
                    collect_steps(child, steps, buttons);
                }
            }
        }
        UiNodeKind::Select {
            state_key,
            label,
            description,
            options,
            required,
            ..
        } => steps.push(UiSurfaceStep::Select {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            options: options.clone(),
            required: *required,
        }),
        UiNodeKind::TextInput {
            state_key,
            label,
            description,
            placeholder,
            required,
            ..
        } => steps.push(UiSurfaceStep::TextInput {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            placeholder: placeholder.clone(),
            required: *required,
        }),
        UiNodeKind::CheckboxGroup {
            state_key,
            label,
            description,
            options,
            required,
            ..
        } => steps.push(UiSurfaceStep::CheckboxGroup {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            options: options.clone(),
            required: *required,
        }),
        UiNodeKind::Slider {
            state_key,
            label,
            description,
            min,
            max,
            step,
            default,
            unit,
        } => steps.push(UiSurfaceStep::Slider {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            min: *min,
            max: *max,
            step: *step,
            default: *default,
            unit: unit.clone(),
        }),
        UiNodeKind::Switch {
            state_key,
            label,
            description,
            default,
        } => steps.push(UiSurfaceStep::Switch {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            default: *default,
        }),
        UiNodeKind::NumberInput {
            state_key,
            label,
            description,
            placeholder,
            min,
            max,
            step,
            unit,
            required,
            ..
        } => steps.push(UiSurfaceStep::NumberInput {
            state_key: state_key.clone(),
            label: label.clone(),
            description: description.clone(),
            placeholder: placeholder.clone(),
            min: *min,
            max: *max,
            step: *step,
            unit: unit.clone(),
            required: *required,
        }),
        UiNodeKind::Button {
            action_id, label, ..
        } => buttons.push(UiSurfaceActionChoice {
            action_id: Some(action_id.clone()),
            label: label.clone(),
            is_dismiss: false,
        }),
        _ => {}
    }
}

/// Renders a declarative `UiSpecDocument` into aligned terminal lines for
/// display cards and modal previews.
pub fn render_spec_for_terminal(spec: &UiSpecDocument) -> Vec<String> {
    let mut lines = Vec::new();
    render_node(&spec.root, &mut lines);
    lines
}

fn render_node(node: &UiNode, out: &mut Vec<String>) {
    match &node.kind {
        UiNodeKind::Stack { children, .. } | UiNodeKind::Grid { children, .. } => {
            for child in children {
                render_node(child, out);
            }
        }
        UiNodeKind::Section {
            title,
            subtitle,
            children,
        } => {
            out.push(format!("## {title}"));
            if let Some(sub) = subtitle {
                out.push(sub.clone());
            }
            for child in children {
                render_node(child, out);
            }
        }
        UiNodeKind::Tabs { tabs, .. } => {
            let header = tabs
                .iter()
                .map(|tab| format!("[{}]", tab.label))
                .collect::<Vec<_>>()
                .join(" ");
            if !header.is_empty() {
                out.push(header);
            }
            for tab in tabs {
                out.push(format!("▸ {}", tab.label));
                for child in &tab.children {
                    render_node(child, out);
                }
            }
        }
        UiNodeKind::Divider => out.push("────────────────────────".to_string()),
        UiNodeKind::Text { text, .. } => out.push(text.clone()),
        UiNodeKind::Metric {
            label,
            value,
            delta,
            ..
        } => match delta {
            Some(d) => out.push(format!("{label}: {value} ({d})")),
            None => out.push(format!("{label}: {value}")),
        },
        UiNodeKind::Badge { label, .. } => out.push(format!("[{label}]")),
        UiNodeKind::Kv { items } => {
            let max_key = items
                .iter()
                .map(|item| item.key.chars().count())
                .max()
                .unwrap_or(0)
                .min(28);
            for item in items {
                out.push(format!(
                    "{:<width$} : {}",
                    item.key,
                    item.value,
                    width = max_key
                ));
            }
        }
        UiNodeKind::Table { columns, rows } => {
            if columns.is_empty() {
                return;
            }
            let mut widths: Vec<usize> = columns
                .iter()
                .map(|c| c.label.chars().count().min(28))
                .collect();
            for row in rows {
                for (i, w) in widths.iter_mut().enumerate() {
                    if let Some(cell) = row.get(i) {
                        *w = (*w).max(cell.chars().count().min(28));
                    }
                }
            }
            let header = columns
                .iter()
                .enumerate()
                .map(|(i, col)| {
                    format!(
                        "{:<width$}",
                        truncate(&col.label, widths[i]),
                        width = widths[i]
                    )
                })
                .collect::<Vec<_>>()
                .join(" | ");
            let sep = widths
                .iter()
                .map(|w| "─".repeat(*w))
                .collect::<Vec<_>>()
                .join("─┼─");
            out.push(header);
            out.push(sep);
            for row in rows {
                let line = widths
                    .iter()
                    .enumerate()
                    .map(|(i, w)| {
                        let cell = row.get(i).map(String::as_str).unwrap_or("");
                        format!("{:<width$}", truncate(cell, *w), width = *w)
                    })
                    .collect::<Vec<_>>()
                    .join(" | ");
                out.push(line);
            }
        }
        UiNodeKind::Chart {
            kind,
            title,
            labels,
            series,
            unit,
        } => {
            if let Some(title) = title {
                out.push(format!("📊 {title}"));
            }
            let has_points = series.iter().any(|s| !s.values.is_empty());
            if series.is_empty() || !has_points {
                out.push("  (no chart data)".to_string());
                return;
            }
            let unit_suffix = unit.as_deref().unwrap_or("");
            let label_width = labels
                .iter()
                .map(|l| l.chars().count())
                .max()
                .unwrap_or(6)
                .clamp(4, 18);
            const BAR_WIDTH: usize = 20;

            if *kind == UiChartKind::Pie {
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
                    let filled = (ratio * BAR_WIDTH as f64).round() as usize;
                    let bar = format!(
                        "{}{}",
                        "█".repeat(filled.min(BAR_WIDTH)),
                        "░".repeat(BAR_WIDTH.saturating_sub(filled))
                    );
                    let lbl = labels
                        .get(idx)
                        .map(|s| truncate(s, label_width))
                        .unwrap_or_else(|| format!("#{}", idx + 1));
                    out.push(format!(
                        "  {lbl:<width$} {bar} {}{unit_suffix} ({pct}%)",
                        format_compact_number(v),
                        width = label_width
                    ));
                }
                return;
            }

            let max_abs = series
                .iter()
                .flat_map(|s| s.values.iter().map(|v| v.get().abs()))
                .fold(0.0_f64, f64::max);
            for s in series {
                if series.len() > 1 {
                    out.push(format!("  [{}]", s.name));
                }
                for (idx, val) in s.values.iter().enumerate() {
                    let v = val.get();
                    let ratio = if max_abs > 0.0 {
                        (v.abs() / max_abs).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let filled = (ratio * BAR_WIDTH as f64).round() as usize;
                    let glyph = if v < 0.0 { "▓" } else { "█" };
                    let bar = format!(
                        "{}{}",
                        glyph.repeat(filled.min(BAR_WIDTH)),
                        "░".repeat(BAR_WIDTH.saturating_sub(filled))
                    );
                    let lbl = labels
                        .get(idx)
                        .map(|s| truncate(s, label_width))
                        .unwrap_or_else(|| format!("#{}", idx + 1));
                    out.push(format!(
                        "  {lbl:<width$} {bar} {}{unit_suffix}",
                        format_compact_number(v),
                        width = label_width
                    ));
                }
            }
        }
        UiNodeKind::Progress {
            label, value, max, ..
        } => {
            let max_val = if max.get() > 0.0 { max.get() } else { 100.0 };
            let ratio = (value.get() / max_val).clamp(0.0, 1.0);
            let pct = (ratio * 100.0).round() as i64;
            const WIDTH: usize = 20;
            let filled = (ratio * WIDTH as f64).round() as usize;
            let bar = format!(
                "{}{}",
                "█".repeat(filled.min(WIDTH)),
                "░".repeat(WIDTH.saturating_sub(filled))
            );
            let title = label.as_deref().unwrap_or("Progress");
            out.push(format!(
                "{title}: [{bar}] {}/{} ({pct}%)",
                format_compact_number(value.get()),
                format_compact_number(max_val)
            ));
        }
        UiNodeKind::DiffSnippet {
            title,
            path,
            language: _,
            diff,
        } => {
            let header = match (title.as_deref(), path.as_deref()) {
                (Some(t), Some(p)) => format!("diff {t} ({p})"),
                (Some(t), None) => format!("diff {t}"),
                (None, Some(p)) => format!("diff {p}"),
                (None, None) => "diff".to_string(),
            };
            out.push(header);
            for line in diff.lines() {
                out.push(format!("  {line}"));
            }
        }
        UiNodeKind::Callout { title, text, .. } => {
            if let Some(title) = title {
                out.push(format!("│ [{title}] {text}"));
            } else {
                out.push(format!("│ {text}"));
            }
        }
        UiNodeKind::FileLink {
            path,
            line,
            end_line,
            label,
        } => {
            let target = match (line, end_line) {
                (Some(s), Some(e)) if e > s => format!("{path}:{s}-{e}"),
                (Some(s), _) => format!("{path}:{s}"),
                _ => path.clone(),
            };
            if let Some(label) = label {
                out.push(format!("↗ {label} ({target})"));
            } else {
                out.push(format!("↗ {target}"));
            }
        }
        UiNodeKind::Select { label, options, .. } => {
            let opts = options
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>()
                .join(" / ");
            out.push(format!("? {label}: {opts}"));
        }
        UiNodeKind::TextInput { label, .. } => {
            out.push(format!("? {label}: [input]"));
        }
        UiNodeKind::CheckboxGroup { label, options, .. } => {
            let opts = options
                .iter()
                .map(|o| format!("[ ] {}", o.label))
                .collect::<Vec<_>>()
                .join("  ");
            out.push(format!("? {label}: {opts}"));
        }
        UiNodeKind::Slider {
            label,
            min,
            max,
            default,
            unit,
            ..
        } => {
            let u = unit.as_deref().unwrap_or("");
            out.push(format!(
                "? {label}: {}{u} ({}{u}..{}{u})",
                format_compact_number(default.get()),
                format_compact_number(min.get()),
                format_compact_number(max.get())
            ));
        }
        UiNodeKind::Switch { label, default, .. } => {
            let state = if *default { "ON" } else { "OFF" };
            out.push(format!("? {label}: [{state}]"));
        }
        UiNodeKind::NumberInput {
            label,
            default,
            unit,
            ..
        } => {
            let u = unit.as_deref().unwrap_or("");
            let val = default
                .map(|v| format!("{}{u}", format_compact_number(v.get())))
                .unwrap_or_else(|| "[number]".to_string());
            out.push(format!("? {label}: {val}"));
        }
        UiNodeKind::Button { label, .. } => {
            out.push(format!("[ {label} ]"));
        }
    }
}

pub fn format_compact_number(value: f64) -> String {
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

fn truncate(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > 1 {
        let mut trimmed: String = collected.chars().take(max_chars - 1).collect();
        trimmed.push('…');
        trimmed
    } else {
        collected
    }
}

/// Cached state of an on-demand HTML UI surface PNG snapshot read from the runtime.
#[derive(Debug, Clone)]
pub enum UiSurfaceSnapshotState {
    Loading,
    Ready(std::sync::Arc<Vec<u8>>),
    Unavailable,
}

/// Terminal-image controller for Agent HTML UI surface snapshots.
///
/// Mirrors [`crate::pairing_qr::PairingQr`]: placed under its own image id
/// ([`crate::terminal_image::UI_SURFACE_IMAGE_ID`]), transmitted only when the
/// key or rectangle changes, and cleared automatically on any frame that does
/// not draw an HTML surface modal.
#[derive(Debug)]
pub struct UiSurfacePicture {
    picture: crate::preview::PlacedPicture,
    wanted: bool,
}

impl Default for UiSurfacePicture {
    fn default() -> Self {
        Self {
            picture: crate::preview::PlacedPicture::with_id(
                crate::terminal_image::UI_SURFACE_IMAGE_ID,
            ),
            wanted: false,
        }
    }
}

impl UiSurfacePicture {
    pub fn begin_frame(&mut self) {
        self.wanted = false;
    }

    pub fn show(
        &mut self,
        support: &crate::terminal_image::ImageSupport,
        key: &str,
        png_bytes: std::sync::Arc<Vec<u8>>,
        rect: ratatui::layout::Rect,
    ) {
        self.wanted = true;
        if !support.supports_pixels() || rect.width == 0 || rect.height == 0 {
            return;
        }
        if self.picture.holds(key, rect) {
            return;
        }
        if !crate::terminal_image::is_png(&png_bytes) {
            self.picture.clear(support);
            return;
        }
        self.picture.place(support, key, png_bytes, rect);
    }

    pub fn settle(&mut self, support: &crate::terminal_image::ImageSupport) {
        if !self.wanted {
            self.picture.clear(support);
        }
    }

    pub fn take_escapes(&mut self) -> Vec<u8> {
        self.picture.take_escapes()
    }

    #[cfg(test)]
    pub fn is_holding(&self) -> bool {
        self.picture.is_holding()
    }

    pub fn forget(&mut self) {
        self.picture.forget();
        self.wanted = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        UiButtonKind, UiChartSeries, UiGap, UiInteractionMode, UiKvItem, UiSemanticTone,
        UiStackDirection, UiSurfaceId, UiSurfaceMode, UiSurfaceStatus, UiTabItem, UiTableColumn,
    };

    #[test]
    fn ui_surface_picture_uses_dedicated_id_and_falls_back_when_pixels_unsupported() {
        use crate::terminal_image::{
            ImageProtocol, ImageSupport, PAIRING_IMAGE_ID, PREVIEW_IMAGE_ID, UI_SURFACE_IMAGE_ID,
        };
        use image::ImageEncoder;
        use ratatui::layout::Rect;
        use std::sync::Arc;

        assert_ne!(UI_SURFACE_IMAGE_ID, PREVIEW_IMAGE_ID);
        assert_ne!(UI_SURFACE_IMAGE_ID, PAIRING_IMAGE_ID);

        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[255u8; 16], 4, 4, image::ExtendedColorType::L8)
            .expect("encode 4x4 png");
        let bytes = Arc::new(png);
        let rect = Rect::new(4, 5, 40, 14);

        let kitty = ImageSupport::forced(ImageProtocol::Kitty);
        let mut pic = UiSurfacePicture::default();
        pic.begin_frame();
        pic.show(&kitty, "surf_html:1", bytes.clone(), rect);
        pic.settle(&kitty);
        let sent = String::from_utf8(pic.take_escapes()).expect("escapes are utf8");
        assert!(sent.contains("a=T,f=100"));
        assert!(sent.contains(&format!("i={UI_SURFACE_IMAGE_ID}")));
        assert!(pic.is_holding());

        // Unchanged frame transmits nothing.
        pic.begin_frame();
        pic.show(&kitty, "surf_html:1", bytes.clone(), rect);
        pic.settle(&kitty);
        assert!(pic.take_escapes().is_empty());

        // Frame without the modal clears only UI_SURFACE_IMAGE_ID.
        pic.begin_frame();
        pic.settle(&kitty);
        let cleared = String::from_utf8(pic.take_escapes()).expect("escapes are utf8");
        assert!(cleared.contains(&format!("a=d,d=i,i={UI_SURFACE_IMAGE_ID}")));
        assert!(!cleared.contains(&format!("i={PREVIEW_IMAGE_ID}")));
        assert!(!cleared.contains(&format!("i={PAIRING_IMAGE_ID}")));
        assert!(!pic.is_holding());

        // Terminal without pixel protocol never emits image escapes.
        let none = ImageSupport::forced(ImageProtocol::None);
        pic.begin_frame();
        pic.show(&none, "surf_html:1", bytes, rect);
        pic.settle(&none);
        assert!(pic.take_escapes().is_empty());
        assert!(!pic.is_holding());
    }

    #[test]
    fn renders_aligned_table_and_kv_and_extracts_steps() {
        let spec = UiSpecDocument {
            version: 1,
            root: UiNode {
                id: "root".to_string(),
                kind: UiNodeKind::Stack {
                    direction: UiStackDirection::Vertical,
                    gap: UiGap::Sm,
                    children: vec![
                        UiNode {
                            id: "kv".to_string(),
                            kind: UiNodeKind::Kv {
                                items: vec![UiKvItem {
                                    key: "Env".to_string(),
                                    value: "staging".to_string(),
                                    tone: Some(UiSemanticTone::Accent),
                                }],
                            },
                        },
                        UiNode {
                            id: "tbl".to_string(),
                            kind: UiNodeKind::Table {
                                columns: vec![
                                    UiTableColumn {
                                        key: "crate".to_string(),
                                        label: "Crate".to_string(),
                                    },
                                    UiTableColumn {
                                        key: "status".to_string(),
                                        label: "Status".to_string(),
                                    },
                                ],
                                rows: vec![vec!["vibex-core".to_string(), "ok".to_string()]],
                            },
                        },
                        UiNode {
                            id: "sel".to_string(),
                            kind: UiNodeKind::Select {
                                state_key: "target".to_string(),
                                label: "Target".to_string(),
                                description: None,
                                options: vec![UiOption {
                                    value: "prod".to_string(),
                                    label: "Production".to_string(),
                                    description: None,
                                }],
                                default: Some("prod".to_string()),
                                required: true,
                            },
                        },
                        UiNode {
                            id: "go".to_string(),
                            kind: UiNodeKind::Button {
                                action_id: "deploy".to_string(),
                                label: "Deploy".to_string(),
                                kind: UiButtonKind::Primary,
                                submit: true,
                            },
                        },
                    ],
                },
            },
        };
        let rendered = render_spec_for_terminal(&spec);
        assert!(rendered.iter().any(|line| line.contains("Env : staging")));
        assert!(rendered.iter().any(|line| line.contains("vibex-core | ok")));

        let payload = UiSurfacePayload {
            surface_id: UiSurfaceId::new(),
            revision: 1,
            mode: UiSurfaceMode::Spec,
            interaction: UiInteractionMode::Blocking,
            status: UiSurfaceStatus::Waiting,
            title: "Deploy".to_string(),
            subtitle: None,
            origin_label: "Agent UI".to_string(),
            fallback_markdown: "Deploy".to_string(),
            spec: Some(spec),
            html_meta: None,
            pinned: false,
        };
        let steps = extract_steps(&payload);
        assert_eq!(steps.len(), 2);
        assert!(matches!(steps[0], UiSurfaceStep::Select { .. }));
        assert!(matches!(steps[1], UiSurfaceStep::Actions { ref buttons } if buttons.len() == 2));
    }

    #[test]
    fn renders_phase2_chart_edge_cases_and_extracts_nested_tab_steps() {
        let spec = UiSpecDocument {
            version: 1,
            root: UiNode {
                id: "root".to_string(),
                kind: UiNodeKind::Tabs {
                    default_tab: Some("metrics".to_string()),
                    tabs: vec![
                        UiTabItem {
                            id: "metrics".to_string(),
                            label: "Metrics".to_string(),
                            children: vec![UiNode {
                                id: "stack".to_string(),
                                kind: UiNodeKind::Stack {
                                    direction: UiStackDirection::Vertical,
                                    gap: UiGap::Sm,
                                    children: vec![
                                        UiNode {
                                            id: "empty_chart".to_string(),
                                            kind: UiNodeKind::Chart {
                                                kind: UiChartKind::Bar,
                                                title: Some("Empty".to_string()),
                                                labels: vec![],
                                                series: vec![],
                                                unit: None,
                                            },
                                        },
                                        UiNode {
                                            id: "delta_chart".to_string(),
                                            kind: UiNodeKind::Chart {
                                                kind: UiChartKind::Bar,
                                                title: Some("Delta".to_string()),
                                                labels: vec![
                                                    "Before".to_string(),
                                                    "After".to_string(),
                                                ],
                                                series: vec![UiChartSeries {
                                                    name: "Latency".to_string(),
                                                    values: vec![
                                                        UiNumber::new(-42.5).unwrap(),
                                                        UiNumber::new(100000.0).unwrap(),
                                                    ],
                                                    color_slot: 1,
                                                }],
                                                unit: Some("ms".to_string()),
                                            },
                                        },
                                        UiNode {
                                            id: "pie".to_string(),
                                            kind: UiNodeKind::Chart {
                                                kind: UiChartKind::Pie,
                                                title: Some("Share".to_string()),
                                                labels: vec!["A".to_string(), "B".to_string()],
                                                series: vec![UiChartSeries {
                                                    name: "Split".to_string(),
                                                    values: vec![
                                                        UiNumber::new(25.0).unwrap(),
                                                        UiNumber::new(75.0).unwrap(),
                                                    ],
                                                    color_slot: 0,
                                                }],
                                                unit: None,
                                            },
                                        },
                                        UiNode {
                                            id: "prog".to_string(),
                                            kind: UiNodeKind::Progress {
                                                label: Some("Build".to_string()),
                                                value: UiNumber::new(3.0).unwrap(),
                                                max: UiNumber::new(4.0).unwrap(),
                                                display_value: None,
                                                tone: UiSemanticTone::Success,
                                            },
                                        },
                                        UiNode {
                                            id: "diff".to_string(),
                                            kind: UiNodeKind::DiffSnippet {
                                                title: None,
                                                path: Some("src/lib.rs".to_string()),
                                                language: Some("rust".to_string()),
                                                diff: "@@ -1,2 +1,2 @@\n-old\n+new".to_string(),
                                            },
                                        },
                                    ],
                                },
                            }],
                        },
                        UiTabItem {
                            id: "controls".to_string(),
                            label: "Controls".to_string(),
                            children: vec![UiNode {
                                id: "ctrl_stack".to_string(),
                                kind: UiNodeKind::Stack {
                                    direction: UiStackDirection::Vertical,
                                    gap: UiGap::Sm,
                                    children: vec![
                                        UiNode {
                                            id: "sl".to_string(),
                                            kind: UiNodeKind::Slider {
                                                state_key: "workers".to_string(),
                                                label: "Workers".to_string(),
                                                description: None,
                                                min: UiNumber::new(1.0).unwrap(),
                                                max: UiNumber::new(16.0).unwrap(),
                                                step: UiNumber::new(1.0).unwrap(),
                                                default: UiNumber::new(4.0).unwrap(),
                                                unit: None,
                                            },
                                        },
                                        UiNode {
                                            id: "sw".to_string(),
                                            kind: UiNodeKind::Switch {
                                                state_key: "dry_run".to_string(),
                                                label: "Dry run".to_string(),
                                                description: None,
                                                default: true,
                                            },
                                        },
                                        UiNode {
                                            id: "num".to_string(),
                                            kind: UiNodeKind::NumberInput {
                                                state_key: "port".to_string(),
                                                label: "Port".to_string(),
                                                description: None,
                                                placeholder: None,
                                                min: Some(UiNumber::new(1024.0).unwrap()),
                                                max: Some(UiNumber::new(65535.0).unwrap()),
                                                step: Some(UiNumber::new(1.0).unwrap()),
                                                default: Some(UiNumber::new(8080.0).unwrap()),
                                                unit: None,
                                                required: true,
                                            },
                                        },
                                    ],
                                },
                            }],
                        },
                    ],
                },
            },
        };

        let rendered = render_spec_for_terminal(&spec);
        assert!(rendered.iter().any(|l| l.contains("(no chart data)")));
        assert!(rendered.iter().any(|l| l.contains("-42.5ms")));
        assert!(rendered.iter().any(|l| l.contains("100000ms")));
        assert!(rendered.iter().any(|l| l.contains("75%")));
        assert!(
            rendered
                .iter()
                .any(|l| l.contains("Build:") && l.contains("75%"))
        );
        assert!(rendered.iter().any(|l| l.contains("diff src/lib.rs")));

        let payload = UiSurfacePayload {
            surface_id: UiSurfaceId::new(),
            revision: 1,
            mode: UiSurfaceMode::Spec,
            interaction: UiInteractionMode::Blocking,
            status: UiSurfaceStatus::Waiting,
            title: "Configure".to_string(),
            subtitle: None,
            origin_label: "Agent UI".to_string(),
            fallback_markdown: "Configure".to_string(),
            spec: Some(spec),
            html_meta: None,
            pinned: false,
        };
        let steps = extract_steps(&payload);
        assert_eq!(steps.len(), 4);
        assert!(matches!(steps[0], UiSurfaceStep::Slider { .. }));
        assert!(matches!(steps[1], UiSurfaceStep::Switch { .. }));
        assert!(matches!(steps[2], UiSurfaceStep::NumberInput { .. }));
        assert!(matches!(steps[3], UiSurfaceStep::Actions { .. }));
    }
}
