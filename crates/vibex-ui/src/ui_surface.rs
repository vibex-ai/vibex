use std::collections::BTreeMap;

use serde_json::Value;
use vibex_core::{
    DeviceId, DismissUiSurfaceRequest, SubmitUiSurfaceRequest, TimelineItem, TimelinePayload,
    UiInteractionMode, UiNode, UiNodeKind, UiResolutionKind, UiSpecDocument,
    UiSurfaceActionPayload, UiSurfaceId, UiSurfacePayload, UiSurfaceQuoteReference,
    UiSurfaceStatus, UiTableColumn, VibexSessionId, validate_ui_surface_values,
};

/// Platform-neutral form state for an interactive UI surface card.
///
/// Desktop (GPUI), mobile (`nsh`), and TUI clients share this state container so
/// defaults, checkbox toggles, client-side validation, and submission payload
/// assembly behave identically across every surface.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiSurfaceFormState {
    pub values: BTreeMap<String, Value>,
    pub active_tabs: BTreeMap<String, String>,
    pub selected_table_rows: BTreeMap<String, usize>,
    pub field_errors: BTreeMap<String, String>,
    pub submit_error: Option<String>,
    pub submitting: bool,
    pub expanded_after_settled: bool,
    pub show_raw_json: bool,
}

impl UiSurfaceFormState {
    pub fn from_spec(spec: Option<&UiSpecDocument>) -> Self {
        let values = spec.map(UiSpecDocument::default_values).unwrap_or_default();
        Self {
            values,
            ..Self::default()
        }
    }

    /// Merges defaults from a newer surface revision without clobbering values
    /// the user has already edited locally.
    pub fn sync_defaults_from_spec(&mut self, spec: &UiSpecDocument) {
        for (key, value) in spec.default_values() {
            self.values.entry(key).or_insert(value);
        }
    }

    pub fn active_tab<'a>(
        &'a self,
        node_id: &str,
        default_tab: Option<&'a str>,
        tabs: &'a [vibex_core::UiTabItem],
    ) -> &'a str {
        if let Some(selected) = self.active_tabs.get(node_id)
            && tabs.iter().any(|tab| tab.id == *selected)
        {
            return selected.as_str();
        }
        if let Some(default_id) = default_tab
            && tabs.iter().any(|tab| tab.id == default_id)
        {
            return default_id;
        }
        tabs.first().map(|tab| tab.id.as_str()).unwrap_or("")
    }

    pub fn set_active_tab(&mut self, node_id: impl Into<String>, tab_id: impl Into<String>) {
        self.active_tabs.insert(node_id.into(), tab_id.into());
    }

    pub fn selected_table_row(&self, node_id: &str) -> Option<usize> {
        self.selected_table_rows.get(node_id).copied()
    }

    pub fn toggle_table_row(&mut self, node_id: impl Into<String>, row_index: usize) {
        let node_id = node_id.into();
        if self.selected_table_rows.get(&node_id) == Some(&row_index) {
            self.selected_table_rows.remove(&node_id);
        } else {
            self.selected_table_rows.insert(node_id, row_index);
        }
    }

    pub fn string_value(&self, key: &str) -> String {
        match self.values.get(key) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(num)) => num.to_string(),
            Some(Value::Bool(flag)) => flag.to_string(),
            _ => String::new(),
        }
    }

    pub fn set_string(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        self.field_errors.remove(&key);
        self.submit_error = None;
        self.values.insert(key, Value::String(value.into()));
    }

    pub fn bool_value(&self, key: &str, default: bool) -> bool {
        match self.values.get(key) {
            Some(Value::Bool(flag)) => *flag,
            Some(Value::String(s)) if s.eq_ignore_ascii_case("true") => true,
            Some(Value::String(s)) if s.eq_ignore_ascii_case("false") => false,
            _ => default,
        }
    }

    pub fn set_bool(&mut self, key: impl Into<String>, value: bool) {
        let key = key.into();
        self.field_errors.remove(&key);
        self.submit_error = None;
        self.values.insert(key, Value::Bool(value));
    }

    pub fn number_value(&self, key: &str, default: f64) -> f64 {
        match self.values.get(key) {
            Some(Value::Number(num)) => num.as_f64().unwrap_or(default),
            Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(default),
            _ => default,
        }
    }

    pub fn set_number(&mut self, key: impl Into<String>, value: f64) {
        let key = key.into();
        self.field_errors.remove(&key);
        self.submit_error = None;
        if let Some(num) = vibex_core::UiNumber::new(value) {
            self.values.insert(key, num.to_json_value());
        }
    }

    pub fn selected_array(&self, key: &str) -> Vec<String> {
        match self.values.get(key) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(ToOwned::to_owned))
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn is_checked(&self, key: &str, option_value: &str) -> bool {
        self.selected_array(key)
            .iter()
            .any(|existing| existing == option_value)
    }

    pub fn toggle_checkbox(&mut self, key: &str, option_value: &str) {
        let mut selected = self.selected_array(key);
        if let Some(index) = selected.iter().position(|item| item == option_value) {
            selected.remove(index);
        } else {
            selected.push(option_value.to_string());
        }
        self.field_errors.remove(key);
        self.submit_error = None;
        self.values.insert(
            key.to_string(),
            Value::Array(selected.into_iter().map(Value::String).collect()),
        );
    }

    /// Validates current form values against a declarative spec and records
    /// per-field error strings for inline display.
    pub fn validate(&mut self, spec: &UiSpecDocument) -> Result<(), String> {
        self.field_errors.clear();
        self.submit_error = None;
        collect_required_field_errors(&spec.root, &self.values, &mut self.field_errors);
        if let Some((_key, first)) = self.field_errors.iter().next() {
            let message = first.clone();
            self.submit_error = Some(message.clone());
            return Err(message);
        }
        if let Err(err) = validate_ui_surface_values(spec, &self.values) {
            let message = err.to_string();
            self.submit_error = Some(message.clone());
            return Err(message);
        }
        Ok(())
    }

    pub fn build_submit_request(
        &self,
        session_id: VibexSessionId,
        surface: &UiSurfacePayload,
        action_id: Option<String>,
        label: Option<String>,
        actor_device_id: Option<DeviceId>,
    ) -> SubmitUiSurfaceRequest {
        SubmitUiSurfaceRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: surface.revision,
            action_id,
            label,
            values: self.values.clone(),
            actor_device_id,
        }
    }

    pub fn build_dismiss_request(
        session_id: VibexSessionId,
        surface: &UiSurfacePayload,
        reason: Option<String>,
        actor_device_id: Option<DeviceId>,
    ) -> DismissUiSurfaceRequest {
        DismissUiSurfaceRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: surface.revision,
            reason,
            actor_device_id,
        }
    }
}

fn collect_required_field_errors(
    node: &UiNode,
    values: &BTreeMap<String, Value>,
    errors: &mut BTreeMap<String, String>,
) {
    match &node.kind {
        UiNodeKind::Stack { children, .. }
        | UiNodeKind::Grid { children, .. }
        | UiNodeKind::Section { children, .. } => {
            for child in children {
                collect_required_field_errors(child, values, errors);
            }
        }
        UiNodeKind::Tabs { tabs, .. } => {
            for tab in tabs {
                for child in &tab.children {
                    collect_required_field_errors(child, values, errors);
                }
            }
        }
        UiNodeKind::TextInput {
            state_key,
            label,
            required,
            ..
        }
        | UiNodeKind::Select {
            state_key,
            label,
            required,
            ..
        } if *required => {
            let empty = match values.get(state_key) {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => s.trim().is_empty(),
                _ => false,
            };
            if empty {
                errors.insert(state_key.clone(), format!("{label} is required"));
            }
        }
        UiNodeKind::CheckboxGroup {
            state_key,
            label,
            required,
            ..
        } if *required => {
            let empty = match values.get(state_key) {
                Some(Value::Array(items)) => items.is_empty(),
                _ => true,
            };
            if empty {
                errors.insert(
                    state_key.clone(),
                    format!("Select at least one option for {label}"),
                );
            }
        }
        UiNodeKind::NumberInput {
            state_key,
            label,
            min,
            max,
            required,
            ..
        } => {
            let raw = values.get(state_key);
            let empty = match raw {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => s.trim().is_empty(),
                _ => false,
            };
            if empty {
                if *required {
                    errors.insert(state_key.clone(), format!("{label} is required"));
                }
            } else if let Some(val) = raw {
                let parsed = match val {
                    Value::Number(n) => n.as_f64(),
                    Value::String(s) => s.trim().parse::<f64>().ok(),
                    _ => None,
                }
                .filter(|v| v.is_finite());
                match parsed {
                    None => {
                        errors.insert(state_key.clone(), format!("{label} must be a valid number"));
                    }
                    Some(v) => {
                        if let Some(lo) = min
                            && v < lo.get()
                        {
                            errors.insert(
                                state_key.clone(),
                                format!("{label} must be at least {lo}"),
                            );
                        } else if let Some(hi) = max
                            && v > hi.get()
                        {
                            errors
                                .insert(state_key.clone(), format!("{label} must be at most {hi}"));
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

/// Authoritative folded view of one UI surface across all its revisions and
/// settlement actions in a session timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedUiSurface {
    pub payload: UiSurfacePayload,
    pub effective_status: UiSurfaceStatus,
    pub action: Option<UiSurfaceActionPayload>,
    pub latest_sequence: i64,
}

impl ResolvedUiSurface {
    pub fn is_waiting(&self) -> bool {
        self.effective_status == UiSurfaceStatus::Waiting
    }

    pub fn is_blocking(&self) -> bool {
        self.payload.interaction == UiInteractionMode::Blocking
    }

    pub fn is_settled(&self) -> bool {
        self.effective_status.is_terminal()
    }

    /// Settled/dismissed interactive cards collapse to a compact 1-line summary
    /// by default until expanded for read-only review.
    pub fn collapsed_by_default(&self) -> bool {
        self.is_settled()
    }

    pub fn status_badge(&self) -> &'static str {
        match self.effective_status {
            UiSurfaceStatus::Streaming => "Updating",
            UiSurfaceStatus::Active => "Active",
            UiSurfaceStatus::Waiting => {
                if self.is_blocking() {
                    "Action needed"
                } else {
                    "Ready"
                }
            }
            UiSurfaceStatus::Settled => "Submitted",
            UiSurfaceStatus::Dismissed => "Dismissed",
            UiSurfaceStatus::Error => "Error",
        }
    }

    pub fn summary_line(&self) -> String {
        if let Some(action) = &self.action
            && !action.summary.trim().is_empty()
        {
            return action.summary.clone();
        }
        match self.effective_status {
            UiSurfaceStatus::Settled => "Submitted".to_string(),
            UiSurfaceStatus::Dismissed => "Dismissed".to_string(),
            UiSurfaceStatus::Error => "Error".to_string(),
            UiSurfaceStatus::Streaming => "Updating…".to_string(),
            UiSurfaceStatus::Waiting => self
                .payload
                .subtitle
                .clone()
                .unwrap_or_else(|| "Waiting for response".to_string()),
            UiSurfaceStatus::Active => self.payload.subtitle.clone().unwrap_or_default(),
        }
    }
}

/// Folds `TimelinePayload::UiSurface` revisions and `TimelinePayload::UiSurfaceAction`
/// items into the latest authoritative state per `UiSurfaceId`.
pub fn resolve_session_ui_surfaces(
    items: &[TimelineItem],
) -> BTreeMap<UiSurfaceId, ResolvedUiSurface> {
    let mut resolved: BTreeMap<UiSurfaceId, ResolvedUiSurface> = BTreeMap::new();
    for item in items {
        match &item.payload {
            TimelinePayload::UiSurface(surface) => match resolved.get_mut(&surface.surface_id) {
                Some(entry) => {
                    if surface.revision >= entry.payload.revision {
                        let preserve_settled =
                            entry.action.is_some() && surface.status == UiSurfaceStatus::Waiting;
                        entry.payload = surface.clone();
                        if !preserve_settled {
                            entry.effective_status = surface.status;
                        }
                        entry.latest_sequence = entry.latest_sequence.max(item.sequence);
                    }
                }
                None => {
                    resolved.insert(
                        surface.surface_id.clone(),
                        ResolvedUiSurface {
                            effective_status: surface.status,
                            payload: surface.clone(),
                            action: None,
                            latest_sequence: item.sequence,
                        },
                    );
                }
            },
            TimelinePayload::UiSurfaceAction(action) => {
                if let Some(entry) = resolved.get_mut(&action.surface_id) {
                    entry.effective_status = match action.action {
                        UiResolutionKind::Submit | UiResolutionKind::Action => {
                            UiSurfaceStatus::Settled
                        }
                        UiResolutionKind::Dismiss => UiSurfaceStatus::Dismissed,
                    };
                    entry.action = Some(action.clone());
                    entry.latest_sequence = entry.latest_sequence.max(item.sequence);
                }
            }
            _ => {}
        }
    }
    resolved
}

/// One historical revision snapshot of a `UiSurface` captured in timeline order.
#[derive(Debug, Clone, PartialEq)]
pub struct UiSurfaceRevisionEntry {
    pub revision: u32,
    pub sequence: i64,
    pub timestamp_ms: i64,
    pub payload: UiSurfacePayload,
}

/// Collects every distinct revision (`v1`, `v2`, ...) of each `UiSurfaceId` in
/// ascending revision order so clients can inspect artifact history and diffs.
pub fn resolve_session_ui_surface_revisions(
    items: &[TimelineItem],
) -> BTreeMap<UiSurfaceId, Vec<UiSurfaceRevisionEntry>> {
    let mut history: BTreeMap<UiSurfaceId, BTreeMap<u32, UiSurfaceRevisionEntry>> = BTreeMap::new();
    for item in items {
        if let TimelinePayload::UiSurface(surface) = &item.payload {
            let by_rev = history.entry(surface.surface_id.clone()).or_default();
            by_rev.insert(
                surface.revision,
                UiSurfaceRevisionEntry {
                    revision: surface.revision,
                    sequence: item.sequence,
                    timestamp_ms: item.timestamp_ms,
                    payload: surface.clone(),
                },
            );
        }
    }
    history
        .into_iter()
        .map(|(id, revs)| (id, revs.into_values().collect()))
        .collect()
}

/// Returns all UI surfaces currently awaiting user action in timeline order.
pub fn waiting_ui_surfaces(items: &[TimelineItem]) -> Vec<ResolvedUiSurface> {
    let mut waiting: Vec<_> = resolve_session_ui_surfaces(items)
        .into_values()
        .filter(ResolvedUiSurface::is_waiting)
        .collect();
    waiting.sort_by_key(|surface| surface.latest_sequence);
    waiting
}

/// Returns all UI surfaces currently pinned to the top of the session, ordered
/// by timeline sequence.
pub fn pinned_ui_surfaces(items: &[TimelineItem]) -> Vec<ResolvedUiSurface> {
    let mut pinned: Vec<_> = resolve_session_ui_surfaces(items)
        .into_values()
        .filter(|surface| surface.payload.pinned)
        .collect();
    pinned.sort_by_key(|surface| surface.latest_sequence);
    pinned
}

/// Builds a structured [`UiSurfaceQuoteReference`] from a UI surface and its
/// optional local interactive form / table-row selection state.
pub fn build_ui_surface_quote_reference(
    surface: &UiSurfacePayload,
    form: Option<&UiSurfaceFormState>,
) -> UiSurfaceQuoteReference {
    let mut selected_summary = None;
    let mut selected_values = BTreeMap::new();

    if let Some(form) = form {
        if let Some(spec) = surface.spec.as_ref()
            && !form.selected_table_rows.is_empty()
            && let Some((summary, row_values)) =
                find_selected_table_row(&spec.root, &form.selected_table_rows)
        {
            selected_summary = Some(summary);
            selected_values = row_values;
        }
        if selected_values.is_empty() && !form.values.is_empty() {
            selected_values = form.values.clone();
        }
    }

    UiSurfaceQuoteReference {
        surface_id: surface.surface_id.clone(),
        revision: surface.revision,
        title: surface.title.clone(),
        origin_label: surface.origin_label.clone(),
        selected_summary,
        selected_values,
    }
}

fn find_selected_table_row(
    node: &UiNode,
    selected_rows: &BTreeMap<String, usize>,
) -> Option<(String, BTreeMap<String, Value>)> {
    match &node.kind {
        UiNodeKind::Table { columns, rows, .. } => {
            let row_idx = *selected_rows.get(&node.id)?;
            let row = rows.get(row_idx)?;
            let mut parts = Vec::new();
            let mut values = BTreeMap::new();
            for (col_idx, col) in columns.iter().enumerate() {
                let cell = row.get(col_idx).map(String::as_str).unwrap_or("");
                if !cell.is_empty() {
                    parts.push(format!("{}={cell}", col.label));
                }
                values.insert(col.key.clone(), Value::String(cell.to_string()));
            }
            let summary = if parts.is_empty() {
                format!("Row #{}", row_idx + 1)
            } else {
                format!("Row #{}: {}", row_idx + 1, parts.join(", "))
            };
            Some((summary, values))
        }
        UiNodeKind::Stack { children, .. }
        | UiNodeKind::Grid { children, .. }
        | UiNodeKind::Section { children, .. } => {
            for child in children {
                if let Some(found) = find_selected_table_row(child, selected_rows) {
                    return Some(found);
                }
            }
            None
        }
        UiNodeKind::Tabs { tabs, .. } => {
            for tab in tabs {
                for child in &tab.children {
                    if let Some(found) = find_selected_table_row(child, selected_rows) {
                        return Some(found);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// Estimates visual column width for ASCII vs wide (CJK/emoji) glyphs so
/// interactive UI tables allocate compact width to short tags (e.g. `P0`) and
/// wider flex share to prose columns.
pub fn display_text_width(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

/// Computes content-aware flex-grow weights for a [`UiNodeKind::Table`] so
/// short columns stay narrow and longer prose columns get proportionally more
/// horizontal space while wrapping cleanly without irreversible ellipsis.
pub fn compute_table_column_weights(columns: &[UiTableColumn], rows: &[Vec<String>]) -> Vec<f32> {
    columns
        .iter()
        .enumerate()
        .map(|(col_idx, col)| {
            let header_width = display_text_width(col.label.trim());
            let mut max_cell_width = 0usize;
            let mut sum_cell_width = 0usize;
            let mut non_empty_count = 0usize;
            for row in rows {
                if let Some(cell) = row.get(col_idx) {
                    let trimmed = cell.trim();
                    if !trimmed.is_empty() {
                        let w = display_text_width(trimmed);
                        max_cell_width = max_cell_width.max(w);
                        sum_cell_width += w;
                        non_empty_count += 1;
                    }
                }
            }
            let avg_cell_width = if non_empty_count > 0 {
                sum_cell_width as f32 / non_empty_count as f32
            } else {
                0.0
            };
            let blended_cell_width =
                ((max_cell_width as f32) * 0.65 + avg_cell_width * 0.35).round() as usize;
            let effective_width = blended_cell_width.max(header_width + 2).max(4);
            (effective_width as f32).powf(0.8).clamp(4.0, 26.0)
        })
        .collect()
}

/// Formats an expanded table row as multiline `Label: Value` text for clipboard
/// copy, preserving full cell contents and substituting `"—"` for blank cells.
pub fn format_table_row_copy_text(columns: &[UiTableColumn], row_cells: &[String]) -> String {
    columns
        .iter()
        .enumerate()
        .map(|(col_idx, col)| {
            let value = row_cells
                .get(col_idx)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("—");
            format!("{}: {}", col.label, value)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vibex_core::{
        TimelineItemId, TimelineItemKind, TimelinePayloadDepth, TimelineRedactionState,
        TimelineSource, UiButtonKind, UiGap, UiOption, UiStackDirection, UiSurfaceMode,
    };

    fn sample_spec() -> UiSpecDocument {
        UiSpecDocument {
            version: 1,
            root: UiNode {
                id: "root".to_string(),
                kind: UiNodeKind::Stack {
                    direction: UiStackDirection::Vertical,
                    gap: UiGap::Md,
                    children: vec![
                        UiNode {
                            id: "branch".to_string(),
                            kind: UiNodeKind::TextInput {
                                state_key: "branch".to_string(),
                                label: "Target branch".to_string(),
                                description: None,
                                placeholder: Some("main".to_string()),
                                default: Some("release".to_string()),
                                multiline: false,
                                required: true,
                            },
                        },
                        UiNode {
                            id: "checks".to_string(),
                            kind: UiNodeKind::CheckboxGroup {
                                state_key: "checks".to_string(),
                                label: "Checks".to_string(),
                                description: None,
                                options: vec![
                                    UiOption {
                                        label: "Lint".to_string(),
                                        value: "lint".to_string(),
                                        description: None,
                                    },
                                    UiOption {
                                        label: "Test".to_string(),
                                        value: "test".to_string(),
                                        description: None,
                                    },
                                ],
                                default: vec!["lint".to_string()],
                                required: true,
                            },
                        },
                        UiNode {
                            id: "deploy".to_string(),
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
        }
    }

    fn timeline_item(
        seq: i64,
        session_id: &VibexSessionId,
        payload: TimelinePayload,
    ) -> TimelineItem {
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence: seq,
            timestamp_ms: 1_700_000_000_000 + seq,
            kind: match &payload {
                TimelinePayload::UiSurface(_) => TimelineItemKind::UiSurface,
                TimelinePayload::UiSurfaceAction(_) => TimelineItemKind::UiSurfaceAction,
                _ => TimelineItemKind::SystemNotice,
            },
            source: TimelineSource::Agent,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload,
        }
    }

    #[test]
    fn form_state_seeds_defaults_toggles_checkboxes_and_validates() {
        let spec = sample_spec();
        let mut form = UiSurfaceFormState::from_spec(Some(&spec));
        assert_eq!(form.string_value("branch"), "release");
        assert!(form.is_checked("checks", "lint"));
        assert!(!form.is_checked("checks", "test"));

        form.toggle_checkbox("checks", "test");
        assert!(form.is_checked("checks", "test"));
        assert!(form.validate(&spec).is_ok());

        form.set_string("branch", "   ");
        assert!(form.validate(&spec).is_err());
        assert!(form.field_errors.contains_key("branch"));

        form.set_string("branch", "main");
        assert!(!form.field_errors.contains_key("branch"));
        assert!(form.validate(&spec).is_ok());
    }

    #[test]
    fn resolve_session_ui_surfaces_folds_revisions_and_settlement() {
        let session_id = VibexSessionId::new();
        let surface_id = UiSurfaceId::new();
        let spec = sample_spec();

        let rev1 = UiSurfacePayload {
            surface_id: surface_id.clone(),
            revision: 1,
            mode: UiSurfaceMode::Spec,
            interaction: UiInteractionMode::Blocking,
            status: UiSurfaceStatus::Waiting,
            title: "Deploy v1".to_string(),
            subtitle: None,
            origin_label: "Agent UI".to_string(),
            fallback_markdown: "Deploy v1".to_string(),
            spec: Some(spec.clone()),
            html_meta: None,
            pinned: false,
        };
        let mut rev2 = rev1.clone();
        rev2.revision = 2;
        rev2.title = "Deploy v2".to_string();

        let action = UiSurfaceActionPayload {
            surface_id: surface_id.clone(),
            revision: 2,
            action: UiResolutionKind::Submit,
            action_id: Some("deploy".to_string()),
            label: Some("Deploy".to_string()),
            values: BTreeMap::from([("branch".to_string(), json!("main"))]),
            reason: None,
            summary: "Deploy (branch=main)".to_string(),
            actor_device_id: None,
        };

        let items = vec![
            timeline_item(1, &session_id, TimelinePayload::UiSurface(rev1)),
            timeline_item(2, &session_id, TimelinePayload::UiSurface(rev2)),
        ];
        let waiting = waiting_ui_surfaces(&items);
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].payload.revision, 2);
        assert_eq!(waiting[0].payload.title, "Deploy v2");

        let mut settled_items = items;
        settled_items.push(timeline_item(
            3,
            &session_id,
            TimelinePayload::UiSurfaceAction(action),
        ));
        assert!(waiting_ui_surfaces(&settled_items).is_empty());

        let map = resolve_session_ui_surfaces(&settled_items);
        let entry = map.get(&surface_id).expect("surface present");
        assert_eq!(entry.effective_status, UiSurfaceStatus::Settled);
        assert!(entry.collapsed_by_default());
        assert_eq!(entry.summary_line(), "Deploy (branch=main)");
    }

    #[test]
    fn pinned_surfaces_and_table_row_quote_reference_round_trip() {
        let session_id = VibexSessionId::new();
        let surface_id = UiSurfaceId::new();
        let spec = UiSpecDocument {
            version: 1,
            root: UiNode {
                id: "tbl".to_string(),
                kind: UiNodeKind::Table {
                    columns: vec![
                        vibex_core::UiTableColumn {
                            key: "service".to_string(),
                            label: "Service".to_string(),
                        },
                        vibex_core::UiTableColumn {
                            key: "p99".to_string(),
                            label: "P99".to_string(),
                        },
                    ],
                    rows: vec![
                        vec!["api".to_string(), "42ms".to_string()],
                        vec!["worker".to_string(), "188ms".to_string()],
                    ],
                },
            },
        };
        let mut payload = UiSurfacePayload {
            surface_id: surface_id.clone(),
            revision: 1,
            mode: UiSurfaceMode::Spec,
            interaction: UiInteractionMode::Passive,
            status: UiSurfaceStatus::Active,
            title: "Latency Report".to_string(),
            subtitle: None,
            origin_label: "Agent UI".to_string(),
            fallback_markdown: "Latency Report".to_string(),
            spec: Some(spec),
            html_meta: None,
            pinned: false,
        };
        let mut pinned_payload = payload.clone();
        pinned_payload.pinned = true;

        let items = vec![
            timeline_item(1, &session_id, TimelinePayload::UiSurface(payload.clone())),
            timeline_item(
                2,
                &session_id,
                TimelinePayload::UiSurface(pinned_payload.clone()),
            ),
        ];
        let pinned = pinned_ui_surfaces(&items);
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].payload.surface_id, surface_id);

        payload.pinned = false;
        let mut unpinned_items = items;
        unpinned_items.push(timeline_item(
            3,
            &session_id,
            TimelinePayload::UiSurface(payload),
        ));
        assert!(pinned_ui_surfaces(&unpinned_items).is_empty());

        let mut form = UiSurfaceFormState::default();
        form.toggle_table_row("tbl", 1);
        let quote = build_ui_surface_quote_reference(&pinned_payload, Some(&form));
        assert_eq!(quote.title, "Latency Report");
        assert_eq!(
            quote.selected_summary.as_deref(),
            Some("Row #2: Service=worker, P99=188ms")
        );
        assert_eq!(quote.selected_values.get("service"), Some(&json!("worker")));
        assert_eq!(quote.selected_values.get("p99"), Some(&json!("188ms")));
    }

    #[test]
    fn table_column_weights_and_row_copy_text_favor_long_prose_columns() {
        assert_eq!(display_text_width("abc"), 3);
        assert_eq!(display_text_width("中文"), 4);

        let columns = vec![
            UiTableColumn {
                key: "id".to_string(),
                label: "ID".to_string(),
            },
            UiTableColumn {
                key: "summary".to_string(),
                label: "Detailed Summary".to_string(),
            },
        ];
        let rows = vec![vec![
            "#1".to_string(),
            "Long explanation describing the full root cause and remediation steps without ellipsis clipping.".to_string(),
        ]];
        let weights = compute_table_column_weights(&columns, &rows);
        assert_eq!(weights.len(), 2);
        assert!(
            weights[1] > weights[0] * 1.5,
            "long prose column should receive significantly larger flex weight: {weights:?}"
        );

        let copied = format_table_row_copy_text(&columns, &rows[0]);
        assert!(copied.contains("ID: #1"));
        assert!(
            copied.contains("Detailed Summary: Long explanation describing the full root cause")
        );
    }
}
