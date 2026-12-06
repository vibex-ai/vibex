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
use crate::ids::{DeviceId, RequestId, UiSurfaceId, VibexSessionId};
use crate::timeline::MessageAttachment;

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
pub const UI_SURFACE_MAX_DIFF_CHARS: usize = 8_000;
pub const UI_SURFACE_MAX_PATH_CHARS: usize = 512;
pub const UI_SURFACE_MAX_CHART_POINTS: usize = 32;
pub const UI_SURFACE_MAX_CHART_SERIES: usize = 6;
pub const UI_SURFACE_MAX_TABS: usize = 8;
pub const UI_SURFACE_MAX_HTML_ASSETS: usize = 16;
pub const UI_SURFACE_MAX_HTML_ASSET_BYTES: usize = 2 * 1024 * 1024;
pub const UI_SURFACE_MAX_HTML_TOTAL_ASSET_BYTES: usize = 6 * 1024 * 1024;
pub const UI_SURFACE_DEFAULT_HTML_HEIGHT_PX: u32 = 420;
pub const UI_SURFACE_MIN_HTML_HEIGHT_PX: u32 = 160;
pub const UI_SURFACE_MAX_HTML_HEIGHT_PX: u32 = 2400;

/// Finite JSON number wrapper that normalizes `-0.0` to `0.0` so UI nodes preserve `Eq`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UiNumber(f64);

impl UiNumber {
    pub fn new(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        let normalized = if value == 0.0 { 0.0 } else { value };
        Some(Self(normalized))
    }

    pub const fn get(self) -> f64 {
        self.0
    }

    pub fn to_json_value(self) -> Value {
        if self.0.fract() == 0.0 && self.0 >= (i64::MIN as f64) && self.0 <= (i64::MAX as f64) {
            Value::from(self.0 as i64)
        } else {
            serde_json::Number::from_f64(self.0)
                .map(Value::Number)
                .unwrap_or_else(|| Value::from(0))
        }
    }
}

impl PartialEq for UiNumber {
    fn eq(&self, other: &Self) -> bool {
        let a = if self.0 == 0.0 { 0.0f64 } else { self.0 };
        let b = if other.0 == 0.0 { 0.0f64 } else { other.0 };
        a.to_bits() == b.to_bits()
    }
}

impl Eq for UiNumber {}

impl std::fmt::Display for UiNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.fract() == 0.0 && self.0.abs() < 1e15 {
            write!(f, "{}", self.0 as i64)
        } else {
            let formatted = format!("{:.4}", self.0);
            let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
            write!(f, "{trimmed}")
        }
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiChartKind {
    #[default]
    Bar,
    Line,
    Area,
    Pie,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiChartSeries {
    pub name: String,
    pub values: Vec<UiNumber>,
    /// 1-indexed semantic chart color slot (`1..=6` matching `chart-1..6` theme tokens).
    #[serde(default = "default_chart_color_slot")]
    pub color_slot: u8,
}

const fn default_chart_color_slot() -> u8 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiTabItem {
    pub id: String,
    pub label: String,
    pub children: Vec<UiNode>,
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
    Tabs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_tab: Option<String>,
        tabs: Vec<UiTabItem>,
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
    Chart {
        #[serde(default)]
        kind: UiChartKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default)]
        labels: Vec<String>,
        #[serde(default)]
        series: Vec<UiChartSeries>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    Progress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        value: UiNumber,
        max: UiNumber,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_value: Option<String>,
        #[serde(default)]
        tone: UiSemanticTone,
    },
    DiffSnippet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        diff: String,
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
    Slider {
        state_key: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        min: UiNumber,
        max: UiNumber,
        step: UiNumber,
        default: UiNumber,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    Switch {
        state_key: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default)]
        default: bool,
    },
    NumberInput {
        state_key: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<UiNumber>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<UiNumber>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<UiNumber>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<UiNumber>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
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
                UiNodeKind::Tabs { tabs, .. } => tabs
                    .iter()
                    .flat_map(|tab| tab.children.iter())
                    .map(count_node)
                    .sum::<usize>(),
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
                UiNodeKind::Tabs { tabs, .. } => tabs
                    .iter()
                    .flat_map(|tab| tab.children.iter())
                    .map(count_node)
                    .sum(),
                UiNodeKind::Select { .. }
                | UiNodeKind::TextInput { .. }
                | UiNodeKind::CheckboxGroup { .. }
                | UiNodeKind::Slider { .. }
                | UiNodeKind::Switch { .. }
                | UiNodeKind::NumberInput { .. } => 1,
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
                UiNodeKind::Tabs { tabs, .. } => tabs
                    .iter()
                    .flat_map(|tab| tab.children.iter())
                    .any(|child| visit(child, max_cols)),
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
                UiNodeKind::Tabs { tabs, .. } => {
                    for tab in tabs {
                        for child in &tab.children {
                            visit(child, out);
                        }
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
                UiNodeKind::Tabs { tabs, .. } => {
                    for tab in tabs {
                        for child in &tab.children {
                            visit(child, out);
                        }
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
                UiNodeKind::Slider {
                    state_key, default, ..
                } => {
                    out.insert(state_key.clone(), default.to_json_value());
                }
                UiNodeKind::Switch {
                    state_key, default, ..
                } => {
                    out.insert(state_key.clone(), Value::Bool(*default));
                }
                UiNodeKind::NumberInput {
                    state_key, default, ..
                } => {
                    if let Some(value) = default {
                        out.insert(state_key.clone(), value.to_json_value());
                    }
                }
                _ => {}
            }
        }
        let mut out = BTreeMap::new();
        visit(&self.root, &mut out);
        out
    }
}

/// CSP domain allowlist declared by an MCP App resource (`_meta.ui.csp`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiMcpAppCsp {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resource_domains: Vec<String>,
}

/// Forward-compatible metadata for rich HTML and MCP App UI surfaces.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_csp: Option<UiMcpAppCsp>,
}

/// Local image asset reference that the runtime may safely inline into a sandboxed HTML surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiHtmlAssetInput {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadUiSurfaceHtmlRequest {
    pub session_id: VibexSessionId,
    pub surface_id: UiSurfaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark_mode: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadUiSurfaceHtmlResponse {
    pub surface_id: UiSurfaceId,
    pub revision: u32,
    pub title: String,
    pub origin_label: String,
    pub preferred_height_px: u32,
    pub html: String,
    pub csp: String,
    pub fallback_markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadUiSurfaceSnapshotRequest {
    pub session_id: VibexSessionId,
    pub surface_id: UiSurfaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadUiSurfaceSnapshotResponse {
    pub surface_id: UiSurfaceId,
    pub revision: u32,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub png_base64: String,
    pub fallback_markdown: String,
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
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetUiSurfacePinnedRequest {
    pub session_id: VibexSessionId,
    pub surface_id: UiSurfaceId,
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_device_id: Option<DeviceId>,
}

/// Supported MCP Apps (SEP-1865) host bridge RPC methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpAppBridgeMethod {
    #[serde(rename = "tools/call")]
    ToolsCall,
    #[serde(rename = "ui/message")]
    UiMessage,
    #[serde(rename = "ui/open-link")]
    UiOpenLink,
    #[serde(rename = "ui/update-model-context")]
    UiUpdateModelContext,
}

impl McpAppBridgeMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ToolsCall => "tools/call",
            Self::UiMessage => "ui/message",
            Self::UiOpenLink => "ui/open-link",
            Self::UiUpdateModelContext => "ui/update-model-context",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "tools/call" => Some(Self::ToolsCall),
            "ui/message" => Some(Self::UiMessage),
            "ui/open-link" => Some(Self::UiOpenLink),
            "ui/update-model-context" => Some(Self::UiUpdateModelContext),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpAppBridgeRequest {
    pub session_id: VibexSessionId,
    pub surface_id: UiSurfaceId,
    pub revision: u32,
    pub method: McpAppBridgeMethod,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub user_gesture: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_device_id: Option<DeviceId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpAppBridgeResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(default)]
    pub approval_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_request_id: Option<RequestId>,
}

impl McpAppBridgeResponse {
    pub fn ok(result: Value) -> Self {
        Self {
            ok: true,
            result: Some(result),
            error_code: None,
            error_message: None,
            approval_required: false,
            permission_request_id: None,
        }
    }

    pub fn ok_with_approval(result: Value, permission_request_id: RequestId) -> Self {
        Self {
            ok: true,
            result: Some(result),
            error_code: None,
            error_message: None,
            approval_required: true,
            permission_request_id: Some(permission_request_id),
        }
    }

    pub fn err(
        code: impl Into<String>,
        message: impl Into<String>,
        approval_required: bool,
        permission_request_id: Option<RequestId>,
    ) -> Self {
        Self {
            ok: false,
            result: None,
            error_code: Some(code.into()),
            error_message: Some(message.into()),
            approval_required,
            permission_request_id,
        }
    }
}

/// MIME type used for structured `UiSurface` follow-up references attached to Composer messages.
pub const UI_SURFACE_QUOTE_MIME_TYPE: &str = "application/vnd.vibex.ui-surface-ref+json";
/// URI prefix identifying a quoted `UiSurface` attachment.
pub const UI_SURFACE_QUOTE_URI_PREFIX: &str = "vibex-ui-surface://";

/// Structured reference created when a user clicks "Quote & Ask" on a UI surface
/// card or Preview tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSurfaceQuoteReference {
    pub surface_id: UiSurfaceId,
    pub revision: u32,
    pub title: String,
    pub origin_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_summary: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub selected_values: BTreeMap<String, Value>,
}

/// Builds a `MessageAttachment` carrying structured metadata for a quoted UI surface.
pub fn format_ui_surface_quote_attachment(
    reference: &UiSurfaceQuoteReference,
) -> MessageAttachment {
    let mut label = format!("Card: {}", reference.title.trim());
    if let Some(selected) = reference
        .selected_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        label.push_str(" — ");
        let mut chars = selected.chars();
        let preview: String = chars.by_ref().take(80).collect();
        label.push_str(&preview);
        if chars.next().is_some() {
            label.push('…');
        }
    }
    let payload_json = serde_json::to_string(reference).unwrap_or_default();
    let uri = format!(
        "{UI_SURFACE_QUOTE_URI_PREFIX}{}?rev={}&ref={}",
        reference.surface_id,
        reference.revision,
        percent_encode_query_component(&payload_json),
    );
    MessageAttachment {
        label,
        mime_type: Some(UI_SURFACE_QUOTE_MIME_TYPE.to_string()),
        uri: Some(uri),
        inline_text_offset: None,
    }
}

/// Parses a `UiSurfaceQuoteReference` back out of a `MessageAttachment`, if present.
pub fn parse_ui_surface_quote_attachment(
    attachment: &MessageAttachment,
) -> Option<UiSurfaceQuoteReference> {
    if attachment.mime_type.as_deref() != Some(UI_SURFACE_QUOTE_MIME_TYPE) {
        return None;
    }
    let uri = attachment.uri.as_deref()?;
    let rest = uri.strip_prefix(UI_SURFACE_QUOTE_URI_PREFIX)?;
    let (_, query) = rest.split_once('?')?;
    for pair in query.split('&') {
        if let Some(encoded) = pair.strip_prefix("ref=") {
            let decoded = percent_decode_query_component(encoded)?;
            if let Ok(parsed) = serde_json::from_str::<UiSurfaceQuoteReference>(&decoded) {
                return Some(parsed);
            }
        }
    }
    None
}

/// Formats a structured Agent-readable context block for one or more quoted UI surfaces.
pub fn format_ui_surface_quote_context(reference: &UiSurfaceQuoteReference) -> String {
    let mut lines = vec![format!(
        "[Referenced UI Surface: id={}, rev={}, origin={}, title={}]",
        reference.surface_id, reference.revision, reference.origin_label, reference.title
    )];
    if let Some(selected) = reference
        .selected_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("Selected item: {selected}"));
    }
    if !reference.selected_values.is_empty()
        && let Ok(json) = serde_json::to_string(&reference.selected_values)
    {
        lines.push(format!("Structured values: {json}"));
    }
    lines.join("\n")
}

fn percent_encode_query_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            other => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

fn percent_decode_query_component(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%' && idx + 2 < bytes.len() {
            let hi = (bytes[idx + 1] as char).to_digit(16)?;
            let lo = (bytes[idx + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Allowed node type names advertised in validation errors.
pub const ALLOWED_UI_NODE_TYPES: &[&str] = &[
    "stack",
    "grid",
    "section",
    "tabs",
    "divider",
    "text",
    "metric",
    "badge",
    "kv",
    "table",
    "callout",
    "chart",
    "progress",
    "diff_snippet",
    "select",
    "text_input",
    "checkbox_group",
    "slider",
    "switch",
    "number_input",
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
                    let key = required_inline_str(
                        item_obj,
                        "key",
                        UI_SURFACE_MAX_LABEL_CHARS,
                        &item_path,
                    )?;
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
                let raw_rows = obj.get("rows").and_then(Value::as_array).ok_or_else(|| {
                    validation_err(format!("{path}: table requires 'rows' array"))
                })?;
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
                let default =
                    optional_inline_str(obj, "default", UI_SURFACE_MAX_LABEL_CHARS, path)?
                        .filter(|val| options.iter().any(|opt| opt.value == *val));
                let required = obj
                    .get("required")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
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
                let required = obj
                    .get("required")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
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
                let required = obj
                    .get("required")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                UiNodeKind::CheckboxGroup {
                    state_key,
                    label,
                    description,
                    options,
                    default,
                    required,
                }
            }
            "tabs" => {
                let raw_tabs = obj
                    .get("tabs")
                    .and_then(Value::as_array)
                    .ok_or_else(|| validation_err(format!("{path}: tabs requires 'tabs' array")))?;
                if raw_tabs.is_empty() || raw_tabs.len() > UI_SURFACE_MAX_TABS {
                    return Err(validation_err(format!(
                        "{path}: 'tabs' must have 1..={UI_SURFACE_MAX_TABS} entries"
                    )));
                }
                let mut seen_ids = BTreeSet::new();
                let mut tabs = Vec::with_capacity(raw_tabs.len());
                for (index, raw_tab) in raw_tabs.iter().enumerate() {
                    let tab_path = format!("{path}.tabs[{index}]");
                    let tab_obj = raw_tab.as_object().ok_or_else(|| {
                        validation_err(format!("{tab_path}: tab entry must be an object"))
                    })?;
                    let label = required_inline_str(
                        tab_obj,
                        "label",
                        UI_SURFACE_MAX_LABEL_CHARS,
                        &tab_path,
                    )?;
                    let tab_id = match tab_obj.get("id").and_then(Value::as_str) {
                        Some(raw_id) => validate_identifier(raw_id, "id", &tab_path)?,
                        None => format!("tab_{index}"),
                    };
                    if !seen_ids.insert(tab_id.clone()) {
                        return Err(validation_err(format!(
                            "{tab_path}: duplicate tab id '{tab_id}'"
                        )));
                    }
                    let children =
                        self.parse_children(tab_obj.get("children"), depth + 1, &tab_path, true)?;
                    tabs.push(UiTabItem {
                        id: tab_id,
                        label,
                        children,
                    });
                }
                let default_tab =
                    optional_inline_str(obj, "default_tab", UI_SURFACE_MAX_LABEL_CHARS, path)?
                        .or(optional_inline_str(
                            obj,
                            "defaultTab",
                            UI_SURFACE_MAX_LABEL_CHARS,
                            path,
                        )?)
                        .filter(|val| tabs.iter().any(|tab| tab.id == *val));
                UiNodeKind::Tabs { default_tab, tabs }
            }
            "chart" => {
                let kind =
                    parse_chart_kind(obj.get("kind").or_else(|| obj.get("chart_kind")), path)?;
                let title = optional_inline_str(obj, "title", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let unit = optional_inline_str(obj, "unit", 32, path)?;
                let (labels, series) = parse_chart_data(obj, path)?;
                UiNodeKind::Chart {
                    kind,
                    title,
                    labels,
                    series,
                    unit,
                }
            }
            "progress" => {
                let label = optional_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let value = parse_required_number(obj.get("value"), "value", path)?;
                let max = match obj.get("max") {
                    Some(raw) if !raw.is_null() => parse_required_number(Some(raw), "max", path)?,
                    _ => UiNumber::new(100.0).unwrap(),
                };
                if max.get() <= 0.0 {
                    return Err(validation_err(format!(
                        "{path}: progress 'max' must be > 0"
                    )));
                }
                let display_value =
                    optional_inline_str(obj, "display_value", UI_SURFACE_MAX_LABEL_CHARS, path)?
                        .or(optional_inline_str(
                            obj,
                            "displayValue",
                            UI_SURFACE_MAX_LABEL_CHARS,
                            path,
                        )?);
                let tone = parse_tone(obj.get("tone"), path)?;
                UiNodeKind::Progress {
                    label,
                    value,
                    max,
                    display_value,
                    tone,
                }
            }
            "diff_snippet" => {
                let file_path = optional_inline_str(obj, "path", UI_SURFACE_MAX_PATH_CHARS, path)?;
                if let Some(ref p) = file_path
                    && p.contains('\0')
                {
                    return Err(validation_err(format!("{path}: invalid file path")));
                }
                let title = optional_inline_str(obj, "title", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let language = optional_inline_str(obj, "language", 64, path)?;
                let diff = required_multiline_str(obj, "diff", UI_SURFACE_MAX_DIFF_CHARS, path)?;
                UiNodeKind::DiffSnippet {
                    path: file_path,
                    title,
                    language,
                    diff,
                }
            }
            "slider" => {
                let state_key = self.register_state_key(
                    required_key_str(obj, "state_key", "stateKey", path)?,
                    path,
                )?;
                let label = required_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let description =
                    optional_inline_str(obj, "description", UI_SURFACE_MAX_SUBTITLE_CHARS, path)?;
                let min = match obj.get("min") {
                    Some(raw) if !raw.is_null() => parse_required_number(Some(raw), "min", path)?,
                    _ => UiNumber::new(0.0).unwrap(),
                };
                let max = match obj.get("max") {
                    Some(raw) if !raw.is_null() => parse_required_number(Some(raw), "max", path)?,
                    _ => UiNumber::new(100.0).unwrap(),
                };
                if min.get() >= max.get() {
                    return Err(validation_err(format!(
                        "{path}: slider 'min' ({min}) must be less than 'max' ({max})"
                    )));
                }
                let step = match obj.get("step") {
                    Some(raw) if !raw.is_null() => parse_required_number(Some(raw), "step", path)?,
                    _ => UiNumber::new(1.0).unwrap(),
                };
                if step.get() <= 0.0 {
                    return Err(validation_err(format!(
                        "{path}: slider 'step' must be greater than 0"
                    )));
                }
                let raw_default = match obj.get("default") {
                    Some(raw) if !raw.is_null() => {
                        parse_required_number(Some(raw), "default", path)?.get()
                    }
                    _ => min.get(),
                };
                let default = UiNumber::new(raw_default.clamp(min.get(), max.get())).unwrap();
                let unit = optional_inline_str(obj, "unit", 32, path)?;
                UiNodeKind::Slider {
                    state_key,
                    label,
                    description,
                    min,
                    max,
                    step,
                    default,
                    unit,
                }
            }
            "switch" => {
                let state_key = self.register_state_key(
                    required_key_str(obj, "state_key", "stateKey", path)?,
                    path,
                )?;
                let label = required_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let description =
                    optional_inline_str(obj, "description", UI_SURFACE_MAX_SUBTITLE_CHARS, path)?;
                let default = obj.get("default").and_then(Value::as_bool).unwrap_or(false);
                UiNodeKind::Switch {
                    state_key,
                    label,
                    description,
                    default,
                }
            }
            "number_input" => {
                let state_key = self.register_state_key(
                    required_key_str(obj, "state_key", "stateKey", path)?,
                    path,
                )?;
                let label = required_inline_str(obj, "label", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let description =
                    optional_inline_str(obj, "description", UI_SURFACE_MAX_SUBTITLE_CHARS, path)?;
                let placeholder =
                    optional_inline_str(obj, "placeholder", UI_SURFACE_MAX_LABEL_CHARS, path)?;
                let min = parse_optional_number(obj.get("min"), "min", path)?;
                let max = parse_optional_number(obj.get("max"), "max", path)?;
                if let (Some(lo), Some(hi)) = (min, max)
                    && lo.get() > hi.get()
                {
                    return Err(validation_err(format!(
                        "{path}: number_input 'min' ({lo}) must be <= 'max' ({hi})"
                    )));
                }
                let step = parse_optional_number(obj.get("step"), "step", path)?;
                if let Some(s) = step
                    && s.get() <= 0.0
                {
                    return Err(validation_err(format!(
                        "{path}: number_input 'step' must be > 0"
                    )));
                }
                let default = parse_optional_number(obj.get("default"), "default", path)?;
                if let Some(d) = default {
                    if let Some(lo) = min
                        && d.get() < lo.get()
                    {
                        return Err(validation_err(format!(
                            "{path}: number_input 'default' ({d}) is below 'min' ({lo})"
                        )));
                    }
                    if let Some(hi) = max
                        && d.get() > hi.get()
                    {
                        return Err(validation_err(format!(
                            "{path}: number_input 'default' ({d}) exceeds 'max' ({hi})"
                        )));
                    }
                }
                let unit = optional_inline_str(obj, "unit", 32, path)?;
                let required = obj
                    .get("required")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                UiNodeKind::NumberInput {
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
        UiNodeKind::Tabs { tabs, .. } => {
            for tab in tabs {
                for child in &tab.children {
                    validate_node_values(child, raw_values, out)?;
                }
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
        UiNodeKind::Slider {
            state_key,
            label,
            min,
            max,
            default,
            ..
        } => {
            let parsed = match raw_values.get(state_key) {
                None | Some(Value::Null) => *default,
                Some(raw) => {
                    let Some(num) = json_value_to_ui_number(raw) else {
                        return Err(validation_err(format!(
                            "field '{label}' ({state_key}) must be a finite number"
                        )));
                    };
                    if num.get() < min.get() || num.get() > max.get() {
                        return Err(validation_err(format!(
                            "field '{label}' ({state_key}) must be between {min} and {max}"
                        )));
                    }
                    num
                }
            };
            out.insert(state_key.clone(), parsed.to_json_value());
        }
        UiNodeKind::Switch {
            state_key,
            label,
            default,
            ..
        } => {
            let flag = match raw_values.get(state_key) {
                None | Some(Value::Null) => *default,
                Some(Value::Bool(b)) => *b,
                Some(Value::String(s)) if s.eq_ignore_ascii_case("true") => true,
                Some(Value::String(s)) if s.eq_ignore_ascii_case("false") => false,
                Some(_) => {
                    return Err(validation_err(format!(
                        "field '{label}' ({state_key}) must be a boolean"
                    )));
                }
            };
            out.insert(state_key.clone(), Value::Bool(flag));
        }
        UiNodeKind::NumberInput {
            state_key,
            label,
            min,
            max,
            required,
            ..
        } => {
            let raw = raw_values.get(state_key);
            let is_empty = match raw {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => s.trim().is_empty(),
                _ => false,
            };
            if is_empty {
                if *required {
                    return Err(validation_err(format!(
                        "field '{label}' ({state_key}) is required"
                    )));
                }
            } else if let Some(raw) = raw {
                let Some(num) = json_value_to_ui_number(raw) else {
                    return Err(validation_err(format!(
                        "field '{label}' ({state_key}) must be a valid finite number"
                    )));
                };
                if let Some(lo) = min
                    && num.get() < lo.get()
                {
                    return Err(validation_err(format!(
                        "field '{label}' ({state_key}) must be at least {lo}"
                    )));
                }
                if let Some(hi) = max
                    && num.get() > hi.get()
                {
                    return Err(validation_err(format!(
                        "field '{label}' ({state_key}) must be at most {hi}"
                    )));
                }
                out.insert(state_key.clone(), num.to_json_value());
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
        UiNodeKind::Tabs { tabs, .. } => {
            for tab in tabs {
                out.push(format!("#### {}", tab.label));
                for child in &tab.children {
                    render_node_markdown(child, out);
                }
                out.push(String::new());
            }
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
            let sep = columns
                .iter()
                .map(|_| "---")
                .collect::<Vec<_>>()
                .join(" | ");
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
        UiNodeKind::Chart {
            kind,
            title,
            labels,
            series,
            unit,
        } => {
            let kind_label = match kind {
                UiChartKind::Bar => "Bar Chart",
                UiChartKind::Line => "Line Chart",
                UiChartKind::Area => "Area Chart",
                UiChartKind::Pie => "Pie Chart",
            };
            if let Some(title) = title {
                out.push(format!("#### {title} ({kind_label})"));
            } else {
                out.push(format!("#### {kind_label}"));
            }
            if labels.is_empty() || series.is_empty() {
                out.push("_No data_".to_string());
            } else {
                let suffix = unit.as_deref().unwrap_or("");
                let mut headers = vec!["Label".to_string()];
                headers.extend(series.iter().map(|s| escape_md_cell(&s.name)));
                out.push(format!("| {} |", headers.join(" | ")));
                out.push(format!(
                    "| {} |",
                    headers
                        .iter()
                        .map(|_| "---")
                        .collect::<Vec<_>>()
                        .join(" | ")
                ));
                for (idx, label) in labels.iter().enumerate() {
                    let mut row = vec![escape_md_cell(label)];
                    for s in series {
                        let val = s
                            .values
                            .get(idx)
                            .map(|v| format!("{v}{suffix}"))
                            .unwrap_or_default();
                        row.push(escape_md_cell(&val));
                    }
                    out.push(format!("| {} |", row.join(" | ")));
                }
            }
            out.push(String::new());
        }
        UiNodeKind::Progress {
            label,
            value,
            max,
            display_value,
            ..
        } => {
            let pct = ((value.get() / max.get()) * 100.0)
                .clamp(0.0, 100.0)
                .round() as u32;
            let val_text = display_value
                .clone()
                .unwrap_or_else(|| format!("{pct}% ({value}/{max})"));
            if let Some(label) = label {
                out.push(format!("- **{label}**: {val_text}"));
            } else {
                out.push(format!("- **Progress**: {val_text}"));
            }
        }
        UiNodeKind::DiffSnippet {
            path, title, diff, ..
        } => {
            if let Some(header) = title.as_deref().or(path.as_deref()) {
                out.push(format!("**{header}**"));
            }
            out.push("```diff".to_string());
            out.push(diff.clone());
            out.push("```".to_string());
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
        UiNodeKind::Slider {
            label,
            min,
            max,
            default,
            unit,
            ..
        } => {
            let suffix = unit.as_deref().unwrap_or("");
            out.push(format!(
                "- **{label}**: {default}{suffix} (range {min}..{max})"
            ));
        }
        UiNodeKind::Switch { label, default, .. } => {
            let state = if *default { "on" } else { "off" };
            out.push(format!("- **{label}**: {state}"));
        }
        UiNodeKind::NumberInput {
            label,
            min,
            max,
            default,
            unit,
            ..
        } => {
            let suffix = unit.as_deref().unwrap_or("");
            let val = default
                .map(|d| format!("{d}{suffix}"))
                .unwrap_or_else(|| "number".to_string());
            let bounds = match (min, max) {
                (Some(lo), Some(hi)) => format!(" ({lo}..{hi})"),
                (Some(lo), None) => format!(" (>={lo})"),
                (None, Some(hi)) => format!(" (<={hi})"),
                (None, None) => String::new(),
            };
            out.push(format!("- **{label}**: {val}{bounds}"));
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
    let rest_ok = chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'));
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

fn parse_chart_kind(raw: Option<&Value>, path: &str) -> VibexResult<UiChartKind> {
    let Some(raw) = raw else {
        return Ok(UiChartKind::Bar);
    };
    if raw.is_null() {
        return Ok(UiChartKind::Bar);
    }
    match raw.as_str() {
        Some("bar") => Ok(UiChartKind::Bar),
        Some("line") => Ok(UiChartKind::Line),
        Some("area") => Ok(UiChartKind::Area),
        Some("pie") => Ok(UiChartKind::Pie),
        _ => Err(validation_err(format!(
            "{path}: chart kind must be one of bar, line, area, pie"
        ))),
    }
}

fn parse_chart_data(
    obj: &Map<String, Value>,
    path: &str,
) -> VibexResult<(Vec<String>, Vec<UiChartSeries>)> {
    if let Some(raw_data) = obj.get("data").and_then(Value::as_array) {
        if raw_data.len() > UI_SURFACE_MAX_CHART_POINTS {
            return Err(validation_err(format!(
                "{path}: chart 'data' exceeds maximum of {UI_SURFACE_MAX_CHART_POINTS} points"
            )));
        }
        let mut labels = Vec::with_capacity(raw_data.len());
        let mut values = Vec::with_capacity(raw_data.len());
        for (idx, item) in raw_data.iter().enumerate() {
            let point_path = format!("{path}.data[{idx}]");
            let point_obj = item.as_object().ok_or_else(|| {
                validation_err(format!("{point_path}: chart data point must be an object"))
            })?;
            let label =
                required_inline_str(point_obj, "label", UI_SURFACE_MAX_LABEL_CHARS, &point_path)?;
            let value = parse_required_number(point_obj.get("value"), "value", &point_path)?;
            labels.push(label);
            values.push(value);
        }
        let series_name =
            optional_inline_str(obj, "series_name", UI_SURFACE_MAX_LABEL_CHARS, path)?
                .or(optional_inline_str(
                    obj,
                    "seriesName",
                    UI_SURFACE_MAX_LABEL_CHARS,
                    path,
                )?)
                .unwrap_or_else(|| "Value".to_string());
        let series = if values.is_empty() {
            Vec::new()
        } else {
            vec![UiChartSeries {
                name: series_name,
                values,
                color_slot: 1,
            }]
        };
        return Ok((labels, series));
    }

    let labels = match obj.get("labels") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            if arr.len() > UI_SURFACE_MAX_CHART_POINTS {
                return Err(validation_err(format!(
                    "{path}: chart 'labels' exceeds maximum of {UI_SURFACE_MAX_CHART_POINTS}"
                )));
            }
            let mut out = Vec::with_capacity(arr.len());
            for (idx, item) in arr.iter().enumerate() {
                let text = value_to_cell_string(item);
                if text.is_empty() {
                    return Err(validation_err(format!(
                        "{path}.labels[{idx}]: label must not be empty"
                    )));
                }
                if text.chars().count() > UI_SURFACE_MAX_LABEL_CHARS {
                    return Err(validation_err(format!(
                        "{path}.labels[{idx}]: label exceeds maximum of {UI_SURFACE_MAX_LABEL_CHARS} characters"
                    )));
                }
                out.push(text);
            }
            out
        }
        Some(_) => {
            return Err(validation_err(format!(
                "{path}: chart 'labels' must be an array"
            )));
        }
    };

    let series = match obj.get("series") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            if arr.len() > UI_SURFACE_MAX_CHART_SERIES {
                return Err(validation_err(format!(
                    "{path}: chart 'series' exceeds maximum of {UI_SURFACE_MAX_CHART_SERIES}"
                )));
            }
            let mut out = Vec::with_capacity(arr.len());
            for (idx, item) in arr.iter().enumerate() {
                let s_path = format!("{path}.series[{idx}]");
                let s_obj = item.as_object().ok_or_else(|| {
                    validation_err(format!("{s_path}: chart series must be an object"))
                })?;
                let name = optional_inline_str(s_obj, "name", UI_SURFACE_MAX_LABEL_CHARS, &s_path)?
                    .unwrap_or_else(|| format!("Series {}", idx + 1));
                let raw_vals = s_obj
                    .get("values")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        validation_err(format!("{s_path}: chart series requires 'values' array"))
                    })?;
                if raw_vals.len() > UI_SURFACE_MAX_CHART_POINTS {
                    return Err(validation_err(format!(
                        "{s_path}: chart series exceeds maximum of {UI_SURFACE_MAX_CHART_POINTS} values"
                    )));
                }
                let mut values = Vec::with_capacity(raw_vals.len());
                for (v_idx, raw_val) in raw_vals.iter().enumerate() {
                    let v_path = format!("{s_path}.values[{v_idx}]");
                    values.push(parse_required_number(Some(raw_val), "value", &v_path)?);
                }
                let color_slot = s_obj
                    .get("color_slot")
                    .or_else(|| s_obj.get("colorSlot"))
                    .and_then(Value::as_u64)
                    .map(|v| v.clamp(1, 6) as u8)
                    .unwrap_or(((idx % 6) + 1) as u8);
                out.push(UiChartSeries {
                    name,
                    values,
                    color_slot,
                });
            }
            out
        }
        Some(_) => {
            return Err(validation_err(format!(
                "{path}: chart 'series' must be an array"
            )));
        }
    };

    let labels = if labels.is_empty() && !series.is_empty() {
        let max_len = series.iter().map(|s| s.values.len()).max().unwrap_or(0);
        (1..=max_len).map(|i| format!("#{i}")).collect()
    } else {
        labels
    };

    Ok((labels, series))
}

fn json_value_to_ui_number(raw: &Value) -> Option<UiNumber> {
    match raw {
        Value::Number(n) => n.as_f64().and_then(UiNumber::new),
        Value::String(s) => s.trim().parse::<f64>().ok().and_then(UiNumber::new),
        _ => None,
    }
}

fn parse_required_number(raw: Option<&Value>, key: &str, path: &str) -> VibexResult<UiNumber> {
    let val = raw.ok_or_else(|| validation_err(format!("{path}: missing number '{key}'")))?;
    json_value_to_ui_number(val)
        .ok_or_else(|| validation_err(format!("{path}: '{key}' must be a finite number")))
}

fn parse_optional_number(
    raw: Option<&Value>,
    key: &str,
    path: &str,
) -> VibexResult<Option<UiNumber>> {
    let Some(val) = raw else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    json_value_to_ui_number(val)
        .map(Some)
        .ok_or_else(|| validation_err(format!("{path}: '{key}' must be a finite number")))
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

    #[test]
    fn canonicalizes_and_validates_phase2_nodes_and_chart_edge_cases() {
        let raw = json!({
            "type": "tabs",
            "default_tab": "metrics",
            "tabs": [
                {
                    "id": "metrics",
                    "label": "Metrics",
                    "children": [
                        {
                            "type": "chart",
                            "kind": "bar",
                            "title": "Latency Delta",
                            "labels": ["Cold", "Warm", "Peak"],
                            "unit": "ms",
                            "series": [
                                { "name": "Delta", "values": [-12.5, 0, 1000000], "color_slot": 2 }
                            ]
                        },
                        {
                            "type": "chart",
                            "kind": "pie",
                            "title": "Empty Breakdown",
                            "labels": [],
                            "series": []
                        },
                        {
                            "type": "progress",
                            "label": "Migration",
                            "value": 75,
                            "max": 100,
                            "tone": "accent"
                        },
                        {
                            "type": "diff_snippet",
                            "path": "src/lib.rs",
                            "diff": "@@ -1,2 +1,2 @@\n-old()\n+new()"
                        }
                    ]
                },
                {
                    "id": "controls",
                    "label": "Controls",
                    "children": [
                        {
                            "type": "slider",
                            "state_key": "workers",
                            "label": "Workers",
                            "min": 1,
                            "max": 16,
                            "step": 1,
                            "default": 4
                        },
                        {
                            "type": "switch",
                            "state_key": "dry_run",
                            "label": "Dry Run",
                            "default": true
                        },
                        {
                            "type": "number_input",
                            "state_key": "timeout",
                            "label": "Timeout",
                            "min": 5,
                            "max": 300,
                            "default": 30,
                            "unit": "s",
                            "required": true
                        }
                    ]
                }
            ]
        });

        let spec = canonicalize_ui_spec(&raw).expect("phase 2 spec should canonicalize");
        assert_eq!(spec.input_field_count(), 3);
        let defaults = spec.default_values();
        assert_eq!(defaults.get("workers"), Some(&json!(4)));
        assert_eq!(defaults.get("dry_run"), Some(&json!(true)));
        assert_eq!(defaults.get("timeout"), Some(&json!(30)));

        let md = render_fallback_markdown("Benchmark", None, &spec);
        assert!(md.contains("Latency Delta (Bar Chart)"));
        assert!(md.contains("-12.5ms"));
        assert!(md.contains("_No data_"));
        assert!(md.contains("75%"));
        assert!(md.contains("```diff"));

        let mut bad = defaults.clone();
        bad.insert("workers".to_string(), json!(99));
        assert!(validate_ui_surface_values(&spec, &bad).is_err());

        let mut bad_num = defaults.clone();
        bad_num.insert("timeout".to_string(), json!(2));
        assert!(validate_ui_surface_values(&spec, &bad_num).is_err());

        let validated = validate_ui_surface_values(&spec, &defaults).unwrap();
        assert_eq!(validated.get("workers"), Some(&json!(4)));
        assert_eq!(validated.get("dry_run"), Some(&json!(true)));
        assert_eq!(validated.get("timeout"), Some(&json!(30)));
    }

    #[test]
    fn quote_attachment_round_trips_structured_ui_surface_reference() {
        let mut selected_values = BTreeMap::new();
        selected_values.insert("service".to_string(), json!("api-gateway"));
        selected_values.insert("p99_ms".to_string(), json!(412));
        let reference = UiSurfaceQuoteReference {
            surface_id: UiSurfaceId::new(),
            revision: 3,
            title: "Latency Breakdown".to_string(),
            origin_label: "MCP · grafana".to_string(),
            selected_summary: Some("api-gateway (412ms)".to_string()),
            selected_values,
        };

        let attachment = format_ui_surface_quote_attachment(&reference);
        assert_eq!(
            attachment.mime_type.as_deref(),
            Some(UI_SURFACE_QUOTE_MIME_TYPE)
        );
        assert!(attachment.label.contains("Latency Breakdown"));
        assert!(attachment.label.contains("api-gateway"));

        let parsed = parse_ui_surface_quote_attachment(&attachment)
            .expect("quote attachment must round-trip cleanly");
        assert_eq!(parsed, reference);

        let context = format_ui_surface_quote_context(&parsed);
        assert!(context.contains(reference.surface_id.as_str()));
        assert!(context.contains("MCP · grafana"));
        assert!(context.contains("api-gateway"));
        assert_eq!(
            McpAppBridgeMethod::parse("tools/call"),
            Some(McpAppBridgeMethod::ToolsCall)
        );
        assert_eq!(
            McpAppBridgeMethod::parse("ui/open-link"),
            Some(McpAppBridgeMethod::UiOpenLink)
        );
    }
}
