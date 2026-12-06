//! Terminal rendering and interactive form step helpers for declarative UI surfaces.

use vibex_core::{
    UiNode, UiNodeKind, UiOption, UiSpecDocument, UiSurfacePayload,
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
            | Self::CheckboxGroup { label, .. } => label.as_str(),
            Self::Actions { .. } => "Action",
        }
    }

    pub fn is_text_input(&self) -> bool {
        matches!(self, Self::TextInput { .. })
    }

    pub fn choice_count(&self) -> usize {
        match self {
            Self::Select { options, .. } | Self::CheckboxGroup { options, .. } => options.len(),
            Self::TextInput { .. } => 0,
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
                .map(|(i, col)| format!("{:<width$}", truncate(&col.label, widths[i]), width = widths[i]))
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
        UiNodeKind::Button { label, .. } => {
            out.push(format!("[ {label} ]"));
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        UiButtonKind, UiGap, UiInteractionMode, UiKvItem, UiSemanticTone, UiStackDirection,
        UiSurfaceId, UiSurfaceMode, UiSurfaceStatus, UiTableColumn,
    };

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
        };
        let steps = extract_steps(&payload);
        assert_eq!(steps.len(), 2);
        assert!(matches!(steps[0], UiSurfaceStep::Select { .. }));
        assert!(matches!(steps[1], UiSurfaceStep::Actions { ref buttons } if buttons.len() == 2));
    }
}
