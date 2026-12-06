//! Declarative UI surface contracts, canonical validation, and Markdown fallback.
//!
//! `UiSurface` is Vibex's typed contract for Agent-authored interactive UI cards
//! across GPUI desktop, native mobile (`nsh`), TUI, and IM channels. The
//! authoritative runtime canonicalizes every specification once before
//! persistence and broadcast so all clients render the same bounded structure.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{VibexError, VibexResult};
use crate::ids::{DeviceId, UiSurfaceId, VibexSessionId};

pub const UI_SPEC_VERSION: u32 = 1;
pub const UI_SURFACE_MAX_TITLE_CHARS: usize = 120;
pub const UI_SURFACE_MAX_SUBTITLE_CHARS: usize = 240;
pub const UI_SURFACE_MAX_SPEC_BYTES: usize = 128 * 1024;
pub const UI_SURFACE_MAX_NODES: usize = 120;
pub const UI_SURFACE_MAX_DEPTH: usize = 10;
pub const UI_SURFACE_MAX_STATE_KEYS: usize = 64;
pub const UI_SURFACE_MAX_STATE_BYTES: usize = 32 * 1024;
pub const UI_SURFACE_MAX_HTML_BYTES: usize = 256 * 1024;
pub const UI_SURFACE_MAX_TABLE_COLUMNS: usize = 12;
pub const UI_SURFACE_MAX_TABLE_ROWS: usize = 100;
pub const UI_SURFACE_MAX_OPTIONS: usize = 50;
pub const UI_SURFACE_MAX_LABEL_CHARS: usize = 200;
pub const UI_SURFACE_MAX_TEXT_CHARS: usize = 4_000;
pub const UI_SURFACE_MAX_PATH_CHARS: usize = 512;

/// User-configurable Intelligent UI capability level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntelligentUiMode {
    /// Do not advertise UI generation tools to Agents.
    Off,
    /// Enable declarative native UI cards only.
    NativeOnly,
    /// Enable declarative native UI cards and future rich/external surfaces.
    #[default]
    Full,
}

impl IntelligentUiMode {
    pub const fn is_tier1_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    pub const fn is_tier2_enabled(self) -> bool {
        matches!(self, Self::Full)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NativeOnly => "native_only",
            Self::Full => "full",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "native_only" | "native" => Some(Self::NativeOnly),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::NativeOnly => 1,
            Self::Full => 2,
        }
    }

    pub const fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Off,
            1 => Self::NativeOnly,
            _ => Self::Full,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiSurfaceMode {
    Spec,
    Html,
    McpApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiInteractionMode {
    Passive,
    Blocking,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiSurfaceStatus {
    Streaming,
    Waiting,
    Active,
    Settled,
    Dismissed,
    Error,
}

impl UiSurfaceStatus {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Settled | Self::Dismissed | Self::Error)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Streaming => "streaming",
            Self::Waiting => "waiting",
            Self::Active => "active",
            Self::Settled => "settled",
            Self::Dismissed => "dismissed",
            Self::Error => "error",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "streaming" => Some(Self::Streaming),
            "waiting" => Some(Self::Waiting),
            "active" => Some(Self::Active),
            "settled" => Some(Self::Settled),
            "dismissed" => Some(Self::Dismissed),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiResolutionKind {
    Submit,
    Dismiss,
    Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiSemanticTone {
    #[default]
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiGap {
    Xs,
    #[default]
    Sm,
    Md,
    Lg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiStackDirection {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiButtonKind {
    Primary,
    #[default]
    Secondary,
    Ghost,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiKvItem {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<UiSemanticTone>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiTableColumn {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiNode {
    pub id: String,
    #[serde(flatten)]
    pub kind: UiNodeKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiNodeKind {
    Stack {
        #[serde(default)]
        direction: UiStackDirection,
        #[serde(default)]
        gap: UiGap,
        children: Vec<UiNode>,
    },
    Grid {
        columns: u8,
        #[serde(default)]
        gap: UiGap,
        children: Vec<UiNode>,
    },
    Section {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        children: Vec<UiNode>,
    },
    Divider,
    Text {
        text: String,
        #[serde(default)]
        tone: UiSemanticTone,
        #[serde(default)]
        emphasis: bool,
        #[serde(default)]
        monospace: bool,
    },
    Metric {
        label: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delta: Option<String>,
        #[serde(default)]
        tone: UiSemanticTone,
    },
    Badge {
        label: String,
        #[serde(default)]
        tone: UiSemanticTone,
    },
    Kv {
        items: Vec<UiKvItem>,
    },
    Table {
        columns: Vec<UiTableColumn>,
        rows: Vec<Vec<String>>,
    },
    Callout {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        text: String,
        #[serde(default)]
        tone: UiSemanticTone,
    },
    Select {
        state_key: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        options: Vec<UiOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        #[serde(default)]
        required: bool,
    },
    TextInput {
        state_key: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        #[serde(default)]
        multiline: bool,
        #[serde(default)]
        required: bool,
    },
    CheckboxGroup {
        state_key: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        options: Vec<UiOption>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        default: Vec<String>,
        #[serde(default)]
        required: bool,
    },
    Button {
        action_id: String,
        label: String,
        #[serde(default)]
        kind: UiButtonKind,
        #[serde(default)]
        submit: bool,
    },
    FileLink {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSpecDocument {
    pub version: u32,
    pub root: UiNode,
}

impl UiSpecDocument {
    /// Counts total nodes in the specification tree.
    pub fn node_count(&self) -> usize {
        fn count_node(node: &UiNode) -> usize {
            let children = match &node.kind {
                UiNodeKind::Stack { children, .. }
                | UiNodeKind::Grid { children, .. }
                | UiNodeKind::Section { children, .. } => {
                    children.iter().map(count_node).sum::<usize>()
                }
                _ => 0,
            };
            1 + children
        }
        count_node(&self.root)
    }

    /// Counts input controls in the specification.
    pub fn input_field_count(&self) -> usize {
        fn count_node(node: &UiNode) -> usize {
            match &node.kind {
                UiNodeKind::Stack { children, .. }
                | UiNodeKind::Grid { children, .. }
                | UiNodeKind::Section { children, .. } => children.iter().map(count_node).sum(),
                UiNodeKind::Select { .. }
                | UiNodeKind::TextInput { .. }
                | UiNodeKind::CheckboxGroup { .. } => 1,
                _ => 0,
            }
        }
        count_node(&self.root)
    }

    /// Returns whether the specification contains a table with more than `max_cols` columns.
    pub fn has_wide_table(&self, max_cols: usize) -> bool {
        fn visit(node: &UiNode, max_cols: usize) -> bool {
            match &node.kind {
                UiNodeKind::Stack { children, .. }
                | UiNodeKind::Grid { children, .. }
                | UiNodeKind::Section { children, .. } => {
                    children.iter().any(|child| visit(child, max_cols))
                }
                UiNodeKind::Table { columns, .. } => columns.len() > max_cols,
                _ => false,
            }
        }
        visit(&self.root, max_cols)
    }

    /// Collects all buttons defined in the specification in document order.
    pub fn buttons(&self) -> Vec<(&str, &str, UiButtonKind, bool)> {
        fn visit<'a>(node: &'a UiNode, out: &mut Vec<(&'a str, &'a str, UiButtonKind, bool)>) {
            match &node.kind {
                UiNodeKind::Stack { children, .. }
                | UiNodeKind::Grid { children, .. }
                | UiNodeKind::Section { children, .. } => {
                    for child in children {
                        visit(child, out);
                    }
                }
                UiNodeKind::Button {
                    action_id,
                    label,
                    kind,
                    submit,
                } => out.push((action_id.as_str(), label.as_str(), *kind, *submit)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        visit(&self.root, &mut out);
        out
    }

    /// Collects default form values keyed by `state_key`.
    pub fn default_values(&self) -> BTreeMap<String, Value> {
        fn visit(node: &UiNode, out: &mut BTreeMap<String, Value>) {
            match &node.kind {
                UiNodeKind::Stack { children, .. }
                | UiNodeKind::Grid { children, .. }
                | UiNodeKind::Section { children, .. } => {
                    for child in children {
                        visit(child, out);
                    }
                }
                UiNodeKind::Select {
                    state_key, default, ..
                } => {
                    if let Some(value) = default {
                        out.insert(state_key.clone(), Value::String(value.clone()));
                    }
                }
                UiNodeKind::TextInput {
                    state_key, default, ..
                } => {
                    if let Some(value) = default {
                        out.insert(state_key.clone(), Value::String(value.clone()));
                    }
                }
                UiNodeKind::CheckboxGroup {
                    state_key, default, ..
                } => {
                    out.insert(
                        state_key.clone(),
                        Value::Array(default.iter().cloned().map(Value::String).collect()),
                    );
                }
                _ => {}
            }
        }
        let mut out = BTreeMap::new();
        visit(&self.root, &mut out);
        out
    }
}

/// Forward-compatible metadata for future rich HTML / external UI surfaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiHtmlSurfaceMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_artifact_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_height_px: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSurfacePayload {
    pub surface_id: UiSurfaceId,
    pub revision: u32,
    pub mode: UiSurfaceMode,
    pub interaction: UiInteractionMode,
    pub status: UiSurfaceStatus,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    pub origin_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<UiSpecDocument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_meta: Option<UiHtmlSurfaceMeta>,
    pub fallback_markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSurfaceActionPayload {
    pub surface_id: UiSurfaceId,
    pub revision: u32,
    pub action: UiResolutionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_device_id: Option<DeviceId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitUiSurfaceRequest {
    pub session_id: VibexSessionId,
    pub surface_id: UiSurfaceId,
    pub revision: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub values: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_device_id: Option<DeviceId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DismissUiSurfaceRequest {
    pub session_id: VibexSessionId,
    pub surface_id: UiSurfaceId,
    pub revision: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_device_id: Option<DeviceId>,
}

/// Allowed node type names advertised in validation errors.
pub const ALLOWED_UI_NODE_TYPES: &[&str] = &[
    "stack",
    "grid",
    "section",
    "divider",
    "text",
    "metric",
    "badge",
    "kv",
    "table",
    "callout",
    "select",
    "text_input",
    "checkbox_group",
    "button",
    "file_link",
];

fn validation_err(message: impl Into<String>) -> VibexError {
    VibexError::validation("invalid_ui_surface", message)
}

pub fn canonicalize_ui_title(raw: &str) -> VibexResult<String> {
    let trimmed = collapse_inline_whitespace(raw);
    if trimmed.is_empty() {
        return Err(validation_err("title must not be empty"));
    }
    if trimmed.chars().count() > UI_SURFACE_MAX_TITLE_CHARS {
        return Err(validation_err(format!(
            "title exceeds maximum of {UI_SURFACE_MAX_TITLE_CHARS} characters"
        )));
    }
    Ok(trimmed)
}

pub fn canonicalize_ui_subtitle(raw: Option<&str>) -> VibexResult<Option<String>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = collapse_inline_whitespace(raw);
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > UI_SURFACE_MAX_SUBTITLE_CHARS {
        return Err(validation_err(format!(
            "subtitle exceeds maximum of {UI_SURFACE_MAX_SUBTITLE_CHARS} characters"
        )));
    }
    Ok(Some(trimmed))
}

/// Validates and normalizes a raw JSON specification into a bounded canonical [`UiSpecDocument`].
///
/// Accepts either `{ "root": { ... } }` or a node object directly (which is used as the root).
pub fn canonicalize_ui_spec(raw: &Value) -> VibexResult<UiSpecDocument> {
    let encoded_bytes = serde_json::to_vec(raw)
        .map_err(|err| validation_err(format!("failed to encode spec: {err}")))?
        .len();
    if encoded_bytes > UI_SURFACE_MAX_SPEC_BYTES {
        return Err(validation_err(format!(
            "spec size ({encoded_bytes} bytes) exceeds maximum of {UI_SURFACE_MAX_SPEC_BYTES} bytes"
        )));
    }

    let root_value = match raw {
        Value::Object(map) => {
            if let Some(root) = map.get("root") {
                root
            } else {
                raw
            }
        }
        _ => {
            return Err(validation_err(
                "spec must be a JSON object containing a root node",
            ));
        }
    };

    let mut ctx = CanonicalizeContext::default();
    let root = ctx.parse_node(root_value, 1, "root")?;

    let spec = UiSpecDocument {
        version: UI_SPEC_VERSION,
        root,
    };

    let default_bytes = serde_json::to_vec(&spec.default_values())
        .map_err(|err| validation_err(format!("failed to encode default state: {err}")))?
        .len();
    if default_bytes > UI_SURFACE_MAX_STATE_BYTES {
        return Err(validation_err(format!(
            "default state size ({default_bytes} bytes) exceeds maximum of {UI_SURFACE_MAX_STATE_BYTES} bytes"
        )));
    }

    Ok(spec)
}

#[derive(Default)]
struct CanonicalizeContext {
    node_count: usize,
    state_keys: BTreeSet<String>,
    action_ids: BTreeSet<String>,
}

impl CanonicalizeContext {
    fn next_id(&mut self, path: &str) -> VibexResult<String> {
        self.node_count += 1;
        if self.node_count > UI_SURFACE_MAX_NODES {
            return Err(validation_err(format!(
                "{path}: node count exceeds maximum of {UI_SURFACE_MAX_NODES}"
            )));
        }
        Ok(format!("n{}", self.node_count))
    }

    fn register_state_key(&mut self, key: &str, path: &str) -> VibexResult<String> {
        let key = validate_identifier(key, "state_key", path)?;
        if !self.state_keys.insert(key.clone()) {
            return Err(validation_err(format!(
                "{path}: duplicate state_key '{key}'"
            )));
        }
        if self.state_keys.len() > UI_SURFACE_MAX_STATE_KEYS {
            return Err(validation_err(format!(
                "{path}: state key count exceeds maximum of {UI_SURFACE_MAX_STATE_KEYS}"
            )));
        }
        Ok(key)
    }

    fn register_action_id(&mut self, action_id: &str, path: &str) -> VibexResult<String> {
        let id = validate_identifier(action_id, "action_id", path)?;
        if !self.action_ids.insert(id.clone()) {
            return Err(validation_err(format!(
                "{path}: duplicate action_id '{id}'"
            )));
        }
        Ok(id)
    }

    fn parse_node(&mut self, value: &Value, depth: usize, path: &str) -> VibexResult<UiNode> {
        if depth > UI_SURFACE_MAX_DEPTH {
            return Err(validation_err(format!(
                "{path}: nesting depth exceeds maximum of {UI_SURFACE_MAX_DEPTH}"
            )));
        }
        let obj = value
            .as_object()
            .ok_or_else(|| validation_err(format!("{path}: node must be a JSON object")))?;
        let node_type = obj
            .get("type")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| validation_err(format!("{path}: missing string 'type'")))?;

        let id = self.next_id(path)?;
        let kind = match node_type {
            "stack" => {
                let direction = parse_stack_direction(obj.get("direction"), path)?;
                let gap = parse_gap(obj.get("gap"), path)?;
                let children = self.parse_children(obj.get("children"), depth + 1, path, true)?;
                UiNodeKind::Stack {
                    direction,
                    gap,
                    children,
                }
            }
            "grid" => {
                let columns = obj
                    .get("columns")
                    .and_then(Value::as_u64)
                    .unwrap_or(2)
                    .clamp(1, 4) as u8;
                let gap = parse_gap(obj.get("gap"), path)?;
                let children = self.parse_children(obj.get("children"), depth + 1, path, true)?;
                UiNodeKind::Grid {
                    columns,
                    gap,
                    children,
                }
            }
            "section" => {
                let title = required_inline_str(obj, "title", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let subtitle =
                    optional_inline_str(obj, "subtitle", UI_SURFACE_MAX_SUBTITLE_CHARS, path)?;
                let children = self.parse_children(obj.get("children"), depth + 1, path, true)?;
                UiNodeKind::Section {
                    title,
                    subtitle,
                    children,
                }
            }
            "divider" => UiNodeKind::Divider,
            "text" => {
                let text = required_multiline_str(obj, "text", UI_SURFACE_MAX_TEXT_CHARS, path)?;
                let tone = parse_tone(obj.get("tone"), path)?;
                let emphasis = obj
                    .get("emphasis")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let monospace = obj
                    .get("monospace")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                UiNodeKind::Text {
                    text,
                    tone,
                    emphasis,
                    monospace,
                }
            }
            "metric" => {
                let label = required_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let value = required_inline_str(obj, "value", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let delta = optional_inline_str(obj, "delta", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let tone = parse_tone(obj.get("tone"), path)?;
                UiNodeKind::Metric {
                    label,
                    value,
                    delta,
                    tone,
                }
            }
            "badge" => {
                let label = required_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let tone = parse_tone(obj.get("tone"), path)?;
                UiNodeKind::Badge { label, tone }
            }
            "kv" => {
                let raw_items = obj
                    .get("items")
                    .and_then(Value::as_array)
                    .ok_or_else(|| validation_err(format!("{path}: kv requires 'items' array")))?;
                if raw_items.is_empty() || raw_items.len() > UI_SURFACE_MAX_OPTIONS {
                    return Err(validation_err(format!(
                        "{path}: kv 'items' must have 1..={UI_SURFACE_MAX_OPTIONS} entries"
                    )));
                }
                let mut items = Vec::with_capacity(raw_items.len());
                for (index, item) in raw_items.iter().enumerate() {
                    let item_path = format!("{path}.items[{index}]");
                    let item_obj = item.as_object().ok_or_else(|| {
                        validation_err(format!("{item_path}: item must be an object"))
                    })?;
                    let key =
                        required_inline_str(item_obj, "key", UI_SURFACE_MAX_LABEL_CHARS, &item_path)?;
                    let val = required_inline_str(
                        item_obj,
                        "value",
                        UI_SURFACE_MAX_TEXT_CHARS,
                        &item_path,
                    )?;
                    let tone = item_obj
                        .get("tone")
                        .map(|t| parse_tone(Some(t), &item_path))
                        .transpose()?;
                    items.push(UiKvItem {
                        key,
                        value: val,
                        tone,
                    });
                }
                UiNodeKind::Kv { items }
            }
            "table" => {
                let raw_cols = obj
                    .get("columns")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        validation_err(format!("{path}: table requires 'columns' array"))
                    })?;
                if raw_cols.is_empty() || raw_cols.len() > UI_SURFACE_MAX_TABLE_COLUMNS {
                    return Err(validation_err(format!(
                        "{path}: table 'columns' must have 1..={UI_SURFACE_MAX_TABLE_COLUMNS} entries"
                    )));
                }
                let mut columns = Vec::with_capacity(raw_cols.len());
                for (index, col) in raw_cols.iter().enumerate() {
                    let col_path = format!("{path}.columns[{index}]");
                    match col {
                        Value::String(label) => {
                            let label = collapse_inline_whitespace(label);
                            if label.is_empty() {
                                return Err(validation_err(format!(
                                    "{col_path}: column label must not be empty"
                                )));
                            }
                            columns.push(UiTableColumn {
                                key: format!("col_{index}"),
                                label,
                            });
                        }
                        Value::Object(col_obj) => {
                            let label = required_inline_str(
                                col_obj,
                                "label",
                                UI_SURFACE_MAX_LABEL_CHARS,
                                &col_path,
                            )?;
                            let key = optional_inline_str(
                                col_obj,
                                "key",
                                UI_SURFACE_MAX_LABEL_CHARS,
                                &col_path,
                            )?
                            .unwrap_or_else(|| format!("col_{index}"));
                            columns.push(UiTableColumn { key, label });
                        }
                        _ => {
                            return Err(validation_err(format!(
                                "{col_path}: column must be a string or object"
                            )));
                        }
                    }
                }
                let raw_rows = obj
                    .get("rows")
                    .and_then(Value::as_array)
                    .ok_or_else(|| validation_err(format!("{path}: table requires 'rows' array")))?;
                if raw_rows.len() > UI_SURFACE_MAX_TABLE_ROWS {
                    return Err(validation_err(format!(
                        "{path}: table 'rows' exceeds maximum of {UI_SURFACE_MAX_TABLE_ROWS}"
                    )));
                }
                let mut rows = Vec::with_capacity(raw_rows.len());
                for (r_idx, row) in raw_rows.iter().enumerate() {
                    let row_path = format!("{path}.rows[{r_idx}]");
                    let cells = match row {
                        Value::Array(arr) => arr
                            .iter()
                            .take(columns.len())
                            .map(value_to_cell_string)
                            .collect::<Vec<_>>(),
                        Value::Object(row_obj) => columns
                            .iter()
                            .map(|col| {
                                row_obj
                                    .get(&col.key)
                                    .or_else(|| row_obj.get(&col.label))
                                    .map(value_to_cell_string)
                                    .unwrap_or_default()
                            })
                            .collect::<Vec<_>>(),
                        _ => {
                            return Err(validation_err(format!(
                                "{row_path}: row must be an array or object"
                            )));
                        }
                    };
                    let mut normalized = cells;
                    while normalized.len() < columns.len() {
                        normalized.push(String::new());
                    }
                    rows.push(normalized);
                }
                UiNodeKind::Table { columns, rows }
            }
            "callout" => {
                let title = optional_inline_str(obj, "title", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let text = required_multiline_str(obj, "text", UI_SURFACE_MAX_TEXT_CHARS, path)?;
                let tone = parse_tone(obj.get("tone"), path)?;
                UiNodeKind::Callout { title, text, tone }
            }
            "select" => {
                let state_key = self.register_state_key(
                    required_key_str(obj, "state_key", "stateKey", path)?,
                    path,
                )?;
                let label = required_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let description =
                    optional_inline_str(obj, "description", UI_SURFACE_MAX_SUBTITLE_CHARS, path)?;
                let options = parse_options(obj.get("options"), path)?;
                let default = optional_inline_str(obj, "default", UI_SURFACE_MAX_LABEL_CHARS, path)?
                    .filter(|val| options.iter().any(|opt| opt.value == *val));
                let required = obj.get("required").and_then(Value::as_bool).unwrap_or(false);
                UiNodeKind::Select {
                    state_key,
                    label,
                    description,
                    options,
                    default,
                    required,
                }
            }
            "text_input" => {
                if let Some(input_type) = obj
                    .get("input_type")
                    .or_else(|| obj.get("inputType"))
                    .and_then(Value::as_str)
                {
                    if input_type.eq_ignore_ascii_case("password") {
                        return Err(validation_err(format!(
                            "{path}: password inputs are not permitted in ui_surface"
                        )));
                    }
                }
                let state_key = self.register_state_key(
                    required_key_str(obj, "state_key", "stateKey", path)?,
                    path,
                )?;
                let label = required_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let description =
                    optional_inline_str(obj, "description", UI_SURFACE_MAX_SUBTITLE_CHARS, path)?;
                let placeholder =
                    optional_inline_str(obj, "placeholder", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let default =
                    optional_multiline_str(obj, "default", UI_SURFACE_MAX_TEXT_CHARS, path)?;
                let multiline = obj
                    .get("multiline")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let required = obj.get("required").and_then(Value::as_bool).unwrap_or(false);
                UiNodeKind::TextInput {
                    state_key,
                    label,
                    description,
                    placeholder,
                    default,
                    multiline,
                    required,
                }
            }
            "checkbox_group" => {
                let state_key = self.register_state_key(
                    required_key_str(obj, "state_key", "stateKey", path)?,
                    path,
                )?;
                let label = required_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let description =
                    optional_inline_str(obj, "description", UI_SURFACE_MAX_SUBTITLE_CHARS, path)?;
                let options = parse_options(obj.get("options"), path)?;
                let default = obj
                    .get("default")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(collapse_inline_whitespace)
                            .filter(|val| options.iter().any(|opt| opt.value == *val))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let required = obj.get("required").and_then(Value::as_bool).unwrap_or(false);
                UiNodeKind::CheckboxGroup {
                    state_key,
                    label,
                    description,
                    options,
                    default,
                    required,
                }
            }
            "button" => {
                let action_id = self.register_action_id(
                    required_key_str(obj, "action_id", "actionId", path)?,
                    path,
                )?;
                let label = required_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let kind = parse_button_kind(obj.get("kind"), path)?;
                let submit = obj.get("submit").and_then(Value::as_bool).unwrap_or(true);
                UiNodeKind::Button {
                    action_id,
                    label,
                    kind,
                    submit,
                }
            }
            "file_link" => {
                let file_path = required_inline_str(obj, "path", UI_SURFACE_MAX_PATH_CHARS, path)?;
                if file_path.contains('\0') {
                    return Err(validation_err(format!("{path}: invalid file path")));
                }
                let line = obj
                    .get("line")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|&v| v > 0);
                let end_line = obj
                    .get("end_line")
                    .or_else(|| obj.get("endLine"))
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|&v| v > 0 && line.map(|start| v >= start).unwrap_or(true));
                let label = optional_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                UiNodeKind::FileLink {
                    path: file_path,
                    line,
                    end_line,
                    label,
                }
            }
            other => {
                return Err(validation_err(format!(
                    "{path}: unknown node type '{other}'; allowed types: {}",
                    ALLOWED_UI_NODE_TYPES.join(", ")
                )));
            }
        };

        Ok(UiNode { id, kind })
    }

    fn parse_children(
        &mut self,
        raw: Option<&Value>,
        depth: usize,
        path: &str,
        non_empty: bool,
    ) -> VibexResult<Vec<UiNode>> {
        let arr = raw
            .and_then(Value::as_array)
            .ok_or_else(|| validation_err(format!("{path}: missing 'children' array")))?;
        if non_empty && arr.is_empty() {
            return Err(validation_err(format!(
                "{path}: 'children' must contain at least one node"
            )));
        }
        let mut children = Vec::with_capacity(arr.len());
        for (index, item) in arr.iter().enumerate() {
            let child_path = format!("{path}.children[{index}]");
            children.push(self.parse_node(item, depth, &child_path)?);
        }
        Ok(children)
    }
}

/// Validates submitted form values against the canonical [`UiSpecDocument`].
pub fn validate_ui_surface_values(
    spec: &UiSpecDocument,
    raw_values: &BTreeMap<String, Value>,
) -> VibexResult<BTreeMap<String, Value>> {
    let encoded_bytes = serde_json::to_vec(raw_values)
        .map_err(|err| validation_err(format!("failed to encode values: {err}")))?
        .len();
    if encoded_bytes > UI_SURFACE_MAX_STATE_BYTES {
        return Err(validation_err(format!(
            "submitted values ({encoded_bytes} bytes) exceed maximum of {UI_SURFACE_MAX_STATE_BYTES} bytes"
        )));
    }

    let mut validated = BTreeMap::new();
    validate_node_values(&spec.root, raw_values, &mut validated)?;
    Ok(validated)
}

fn validate_node_values(
    node: &UiNode,
    raw_values: &BTreeMap<String, Value>,
    out: &mut BTreeMap<String, Value>,
) -> VibexResult<()> {
    match &node.kind {
        UiNodeKind::Stack { children, .. }
        | UiNodeKind::Grid { children, .. }
        | UiNodeKind::Section { children, .. } => {
            for child in children {
                validate_node_values(child, raw_values, out)?;
            }
        }
        UiNodeKind::Select {
            state_key,
            label,
            options,
            required,
            ..
        } => {
            let val = raw_values
                .get(state_key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match val {
                Some(selected) => {
                    if !options.iter().any(|opt| opt.value == selected) {
                        return Err(validation_err(format!(
                            "field '{label}' ({state_key}) has invalid option '{selected}'"
                        )));
                    }
                    out.insert(state_key.clone(), Value::String(selected.to_string()));
                }
                None if *required => {
                    return Err(validation_err(format!(
                        "field '{label}' ({state_key}) is required"
                    )));
                }
                None => {}
            }
        }
        UiNodeKind::TextInput {
            state_key,
            label,
            required,
            ..
        } => {
            let val = raw_values
                .get(state_key)
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            match val {
                Some(text) => {
                    if text.chars().count() > UI_SURFACE_MAX_TEXT_CHARS {
                        return Err(validation_err(format!(
                            "field '{label}' ({state_key}) exceeds maximum of {UI_SURFACE_MAX_TEXT_CHARS} characters"
                        )));
                    }
                    out.insert(state_key.clone(), Value::String(text));
                }
                None if *required => {
                    return Err(validation_err(format!(
                        "field '{label}' ({state_key}) is required"
                    )));
                }
                None => {}
            }
        }
        UiNodeKind::CheckboxGroup {
            state_key,
            label,
            options,
            required,
            ..
        } => {
            let selected = raw_values
                .get(state_key)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.trim().to_string())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            for item in &selected {
                if !options.iter().any(|opt| opt.value == *item) {
                    return Err(validation_err(format!(
                        "field '{label}' ({state_key}) has invalid option '{item}'"
                    )));
                }
            }
            if *required && selected.is_empty() {
                return Err(validation_err(format!(
                    "field '{label}' ({state_key}) requires at least one selection"
                )));
            }
            if !selected.is_empty() {
                out.insert(
                    state_key.clone(),
                    Value::Array(selected.into_iter().map(Value::String).collect()),
                );
            }
        }
        _ => {}
    }
    Ok(())
}

/// Renders a readable Markdown fallback for any canonical [`UiSpecDocument`].
pub fn render_fallback_markdown(
    title: &str,
    subtitle: Option<&str>,
    spec: &UiSpecDocument,
) -> String {
    let mut lines = Vec::new();
    lines.push(format!("### {title}"));
    if let Some(sub) = subtitle.filter(|s| !s.trim().is_empty()) {
        lines.push(format!("_{sub}_"));
    }
    lines.push(String::new());
    render_node_markdown(&spec.root, &mut lines);
    lines.join("\n").trim().to_string()
}

fn render_node_markdown(node: &UiNode, out: &mut Vec<String>) {
    match &node.kind {
        UiNodeKind::Stack { children, .. } | UiNodeKind::Grid { children, .. } => {
            for child in children {
                render_node_markdown(child, out);
            }
        }
        UiNodeKind::Section {
            title,
            subtitle,
            children,
        } => {
            out.push(format!("#### {title}"));
            if let Some(sub) = subtitle {
                out.push(format!("_{sub}_"));
            }
            for child in children {
                render_node_markdown(child, out);
            }
            out.push(String::new());
        }
        UiNodeKind::Divider => out.push("---".to_string()),
        UiNodeKind::Text {
            text,
            emphasis,
            monospace,
            ..
        } => {
            if *monospace {
                out.push(format!("`{text}`"));
            } else if *emphasis {
                out.push(format!("**{text}**"));
            } else {
                out.push(text.clone());
            }
        }
        UiNodeKind::Metric {
            label,
            value,
            delta,
            ..
        } => {
            if let Some(delta) = delta {
                out.push(format!("- **{label}**: {value} ({delta})"));
            } else {
                out.push(format!("- **{label}**: {value}"));
            }
        }
        UiNodeKind::Badge { label, .. } => {
            out.push(format!("[{label}]"));
        }
        UiNodeKind::Kv { items } => {
            for item in items {
                out.push(format!("- **{}**: {}", item.key, item.value));
            }
        }
        UiNodeKind::Table { columns, rows } => {
            let header = columns
                .iter()
                .map(|c| escape_md_cell(&c.label))
                .collect::<Vec<_>>()
                .join(" | ");
            let sep = columns.iter().map(|_| "---").collect::<Vec<_>>().join(" | ");
            out.push(format!("| {header} |"));
            out.push(format!("| {sep} |"));
            for row in rows {
                let line = row
                    .iter()
                    .map(|cell| escape_md_cell(cell))
                    .collect::<Vec<_>>()
                    .join(" | ");
                out.push(format!("| {line} |"));
            }
            out.push(String::new());
        }
        UiNodeKind::Callout { title, text, .. } => {
            if let Some(title) = title {
                out.push(format!("> **{title}**: {text}"));
            } else {
                out.push(format!("> {text}"));
            }
        }
        UiNodeKind::Select {
            label,
            options,
            default,
            ..
        } => {
            let opts = options
                .iter()
                .map(|o| {
                    if default.as_deref() == Some(o.value.as_str()) {
                        format!("{} (default)", o.label)
                    } else {
                        o.label.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            out.push(format!("- **{label}**: {opts}"));
        }
        UiNodeKind::TextInput {
            label,
            placeholder,
            default,
            ..
        } => {
            let hint = default
                .as_deref()
                .or(placeholder.as_deref())
                .unwrap_or("text input");
            out.push(format!("- **{label}**: {hint}"));
        }
        UiNodeKind::CheckboxGroup {
            label,
            options,
            default,
            ..
        } => {
            let opts = options
                .iter()
                .map(|o| {
                    if default.iter().any(|d| d == &o.value) {
                        format!("[x] {}", o.label)
                    } else {
                        format!("[ ] {}", o.label)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            out.push(format!("- **{label}**: {opts}"));
        }
        UiNodeKind::Button { label, .. } => {
            out.push(format!("[Action: {label}]"));
        }
        UiNodeKind::FileLink {
            path,
            line,
            end_line,
            label,
        } => {
            let loc = match (line, end_line) {
                (Some(start), Some(end)) if end > start => format!("{path}:{start}-{end}"),
                (Some(start), _) => format!("{path}:{start}"),
                _ => path.clone(),
            };
            if let Some(label) = label {
                out.push(format!("- {label} (`{loc}`)"));
            } else {
                out.push(format!("- `{loc}`"));
            }
        }
    }
}

/// Builds a concise 1-line summary for settled/dismissed UI surface actions.
pub fn summarize_ui_surface_action(
    action: UiResolutionKind,
    label: Option<&str>,
    values: &BTreeMap<String, Value>,
    reason: Option<&str>,
) -> String {
    match action {
        UiResolutionKind::Dismiss => match reason.filter(|r| !r.trim().is_empty()) {
            Some("user_sent_message") => "Dismissed (replied in chat)".to_string(),
            Some(reason) => format!("Dismissed ({reason})"),
            None => "Dismissed".to_string(),
        },
        UiResolutionKind::Submit | UiResolutionKind::Action => {
            let mut parts = Vec::new();
            if let Some(label) = label.map(str::trim).filter(|s| !s.is_empty()) {
                parts.push(label.to_string());
            } else {
                parts.push("Submitted".to_string());
            }
            if !values.is_empty() {
                let preview = values
                    .iter()
                    .take(3)
                    .map(|(k, v)| format!("{k}={}", value_to_cell_string(v)))
                    .collect::<Vec<_>>()
                    .join(", ");
                if values.len() > 3 {
                    parts.push(format!("{preview}, +{} more", values.len() - 3));
                } else {
                    parts.push(preview);
                }
            }
            parts.join(" · ")
        }
    }
}

fn escape_md_cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

fn collapse_inline_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn validate_identifier(raw: &str, field: &str, path: &str) -> VibexResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(validation_err(format!(
            "{path}: {field} must be 1..=64 ASCII identifier characters"
        )));
    }
    let mut chars = trimmed.chars();
    let first_ok = chars
        .next()
        .map(|ch| ch.is_ascii_alphabetic() || ch == '_')
        .unwrap_or(false);
    let rest_ok =
        chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'));
    if !first_ok || !rest_ok {
        return Err(validation_err(format!(
            "{path}: {field} '{trimmed}' must start with a letter or '_' and use [a-zA-Z0-9_.-]"
        )));
    }
    Ok(trimmed.to_string())
}

fn required_key_str<'a>(
    obj: &'a Map<String, Value>,
    snake: &str,
    camel: &str,
    path: &str,
) -> VibexResult<&'a str> {
    obj.get(snake)
        .or_else(|| obj.get(camel))
        .and_then(Value::as_str)
        .ok_or_else(|| validation_err(format!("{path}: missing string '{snake}'")))
}

fn required_inline_str(
    obj: &Map<String, Value>,
    key: &str,
    max_chars: usize,
    path: &str,
) -> VibexResult<String> {
    let raw = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| validation_err(format!("{path}: missing string '{key}'")))?;
    let collapsed = collapse_inline_whitespace(raw);
    if collapsed.is_empty() {
        return Err(validation_err(format!("{path}: '{key}' must not be empty")));
    }
    if collapsed.chars().count() > max_chars {
        return Err(validation_err(format!(
            "{path}: '{key}' exceeds maximum of {max_chars} characters"
        )));
    }
    Ok(collapsed)
}

fn optional_inline_str(
    obj: &Map<String, Value>,
    key: &str,
    max_chars: usize,
    path: &str,
) -> VibexResult<Option<String>> {
    let Some(val) = obj.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let raw = val
        .as_str()
        .ok_or_else(|| validation_err(format!("{path}: '{key}' must be a string")))?;
    let collapsed = collapse_inline_whitespace(raw);
    if collapsed.is_empty() {
        return Ok(None);
    }
    if collapsed.chars().count() > max_chars {
        return Err(validation_err(format!(
            "{path}: '{key}' exceeds maximum of {max_chars} characters"
        )));
    }
    Ok(Some(collapsed))
}

fn required_multiline_str(
    obj: &Map<String, Value>,
    key: &str,
    max_chars: usize,
    path: &str,
) -> VibexResult<String> {
    let raw = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| validation_err(format!("{path}: missing string '{key}'")))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(validation_err(format!("{path}: '{key}' must not be empty")));
    }
    if trimmed.chars().count() > max_chars {
        return Err(validation_err(format!(
            "{path}: '{key}' exceeds maximum of {max_chars} characters"
        )));
    }
    Ok(trimmed.to_string())
}

fn optional_multiline_str(
    obj: &Map<String, Value>,
    key: &str,
    max_chars: usize,
    path: &str,
) -> VibexResult<Option<String>> {
    let Some(val) = obj.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let raw = val
        .as_str()
        .ok_or_else(|| validation_err(format!("{path}: '{key}' must be a string")))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_chars {
        return Err(validation_err(format!(
            "{path}: '{key}' exceeds maximum of {max_chars} characters"
        )));
    }
    Ok(Some(trimmed.to_string()))
}

fn parse_tone(raw: Option<&Value>, path: &str) -> VibexResult<UiSemanticTone> {
    let Some(raw) = raw else {
        return Ok(UiSemanticTone::Neutral);
    };
    if raw.is_null() {
        return Ok(UiSemanticTone::Neutral);
    }
    match raw.as_str() {
        Some("neutral") => Ok(UiSemanticTone::Neutral),
        Some("accent") => Ok(UiSemanticTone::Accent),
        Some("success") => Ok(UiSemanticTone::Success),
        Some("warning") => Ok(UiSemanticTone::Warning),
        Some("danger") => Ok(UiSemanticTone::Danger),
        _ => Err(validation_err(format!(
            "{path}: tone must be one of neutral, accent, success, warning, danger"
        ))),
    }
}

fn parse_gap(raw: Option<&Value>, path: &str) -> VibexResult<UiGap> {
    let Some(raw) = raw else {
        return Ok(UiGap::Sm);
    };
    if raw.is_null() {
        return Ok(UiGap::Sm);
    }
    match raw.as_str() {
        Some("xs") => Ok(UiGap::Xs),
        Some("sm") => Ok(UiGap::Sm),
        Some("md") => Ok(UiGap::Md),
        Some("lg") => Ok(UiGap::Lg),
        _ => Err(validation_err(format!(
            "{path}: gap must be one of xs, sm, md, lg"
        ))),
    }
}

fn parse_stack_direction(raw: Option<&Value>, path: &str) -> VibexResult<UiStackDirection> {
    let Some(raw) = raw else {
        return Ok(UiStackDirection::Vertical);
    };
    if raw.is_null() {
        return Ok(UiStackDirection::Vertical);
    }
    match raw.as_str() {
        Some("vertical") => Ok(UiStackDirection::Vertical),
        Some("horizontal") => Ok(UiStackDirection::Horizontal),
        _ => Err(validation_err(format!(
            "{path}: direction must be vertical or horizontal"
        ))),
    }
}

fn parse_button_kind(raw: Option<&Value>, path: &str) -> VibexResult<UiButtonKind> {
    let Some(raw) = raw else {
        return Ok(UiButtonKind::Secondary);
    };
    if raw.is_null() {
        return Ok(UiButtonKind::Secondary);
    }
    match raw.as_str() {
        Some("primary") => Ok(UiButtonKind::Primary),
        Some("secondary") => Ok(UiButtonKind::Secondary),
        Some("ghost") => Ok(UiButtonKind::Ghost),
        Some("danger") => Ok(UiButtonKind::Danger),
        _ => Err(validation_err(format!(
            "{path}: button kind must be one of primary, secondary, ghost, danger"
        ))),
    }
}

fn parse_options(raw: Option<&Value>, path: &str) -> VibexResult<Vec<UiOption>> {
    let arr = raw
        .and_then(Value::as_array)
        .ok_or_else(|| validation_err(format!("{path}: missing 'options' array")))?;
    if arr.is_empty() || arr.len() > UI_SURFACE_MAX_OPTIONS {
        return Err(validation_err(format!(
            "{path}: 'options' must have 1..={UI_SURFACE_MAX_OPTIONS} entries"
        )));
    }
    let mut seen = BTreeSet::new();
    let mut options = Vec::with_capacity(arr.len());
    for (index, item) in arr.iter().enumerate() {
        let opt_path = format!("{path}.options[{index}]");
        let option = match item {
            Value::String(s) => {
                let text = collapse_inline_whitespace(s);
                if text.is_empty() {
                    return Err(validation_err(format!(
                        "{opt_path}: option must not be empty"
                    )));
                }
                UiOption {
                    value: text.clone(),
                    label: text,
                    description: None,
                }
            }
            Value::Object(obj) => {
                let value =
                    required_inline_str(obj, "value", UI_SURFACE_MAX_LABEL_CHARS, &opt_path)?;
                let label =
                    optional_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, &opt_path)?
                        .unwrap_or_else(|| value.clone());
                let description = optional_inline_str(
                    obj,
                    "description",
                    UI_SURFACE_MAX_SUBTITLE_CHARS,
                    &opt_path,
                )?;
                UiOption {
                    value,
                    label,
                    description,
                }
            }
            _ => {
                return Err(validation_err(format!(
                    "{opt_path}: option must be a string or object"
                )));
            }
        };
        if !seen.insert(option.value.clone()) {
            return Err(validation_err(format!(
                "{opt_path}: duplicate option value '{}'",
                option.value
            )));
        }
        options.push(option);
    }
    Ok(options)
}

fn value_to_cell_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => collapse_inline_whitespace(s),
        Value::Array(items) => items
            .iter()
            .map(value_to_cell_string)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(_) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn canonicalizes_valid_spec_with_deterministic_ids_and_markdown_fallback() {
        let raw = json!({
            "root": {
                "type": "stack",
                "gap": "md",
                "children": [
                    {
                        "type": "metric",
                        "label": "P95 Latency",
                        "value": "42 ms",
                        "delta": "-18%",
                        "tone": "success"
                    },
                    {
                        "type": "table",
                        "columns": ["Option", "Risk"],
                        "rows": [["Incremental", "Low"], ["Full Rebuild", "Medium"]]
                    },
                    {
                        "type": "select",
                        "state_key": "strategy",
                        "label": "Strategy",
                        "options": [
                            { "value": "inc", "label": "Incremental" },
                            { "value": "full", "label": "Full Rebuild" }
                        ],
                        "default": "inc",
                        "required": true
                    },
                    {
                        "type": "file_link",
                        "path": "crates/core/src/ui_surface.rs",
                        "line": 12,
                        "label": "Contract"
                    },
                    {
                        "type": "button",
                        "action_id": "confirm",
                        "label": "Apply",
                        "kind": "primary",
                        "submit": true
                    }
                ]
            }
        });

        let spec = canonicalize_ui_spec(&raw).expect("spec should canonicalize");
        assert_eq!(spec.version, UI_SPEC_VERSION);
        assert_eq!(spec.root.id, "n1");
        assert_eq!(spec.input_field_count(), 1);
        assert_eq!(spec.buttons().len(), 1);

        let md = render_fallback_markdown("Strategy Review", Some("Pick one"), &spec);
        assert!(md.contains("### Strategy Review"));
        assert!(md.contains("P95 Latency"));
        assert!(md.contains("| Option | Risk |"));
        assert!(md.contains("crates/core/src/ui_surface.rs:12"));
    }

    #[test]
    fn rejects_unknown_node_type_with_clear_error() {
        let raw = json!({
            "type": "accordion",
            "children": []
        });
        let err = canonicalize_ui_spec(&raw).unwrap_err();
        assert_eq!(err.code, "invalid_ui_surface");
        assert!(err.message.contains("unknown node type 'accordion'"));
    }

    #[test]
    fn rejects_password_text_input() {
        let raw = json!({
            "type": "text_input",
            "state_key": "secret",
            "label": "Token",
            "input_type": "password"
        });
        let err = canonicalize_ui_spec(&raw).unwrap_err();
        assert!(err.message.contains("password"));
    }

    #[test]
    fn enforces_max_depth_and_validates_required_values() {
        let mut node = json!({ "type": "text", "text": "leaf" });
        for _ in 0..=UI_SURFACE_MAX_DEPTH {
            node = json!({ "type": "stack", "children": [node] });
        }
        let err = canonicalize_ui_spec(&node).unwrap_err();
        assert!(err.message.contains("nesting depth"));

        let spec = canonicalize_ui_spec(&json!({
            "type": "stack",
            "children": [
                {
                    "type": "select",
                    "state_key": "env",
                    "label": "Environment",
                    "options": ["staging", "prod"],
                    "required": true
                }
            ]
        }))
        .unwrap();

        assert!(validate_ui_surface_values(&spec, &BTreeMap::new()).is_err());

        let mut ok_values = BTreeMap::new();
        ok_values.insert("env".to_string(), json!("staging"));
        let validated = validate_ui_surface_values(&spec, &ok_values).unwrap();
        assert_eq!(validated.get("env"), Some(&json!("staging")));
    }
}
