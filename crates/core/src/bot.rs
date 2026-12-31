//! Domain contracts for persistent Vibex Bots.
//!
//! A Vibex Bot is a long-lived engineering partner layered on top of the
//! authoritative `DesktopRuntime` session and worktree engine. Bots maintain
//! isolated persona (`SOUL.md`) and bounded Markdown memory, coordinate isolated
//! worktree workers asynchronously, and surface blocking decisions in a unified
//! `Needs you` attention inbox across desktop, mobile, terminal, and IM clients.

use serde::{Deserialize, Serialize};

use crate::agent::{AgentSessionSafety, AgentSessionState, SessionToolSettings};
use crate::ids::{
    AgentDelegationId, BotId, BotItemId, BotWaitId, ProjectId, SessionGroupId, VibexSessionId,
    WorkspaceId,
};
use crate::runtime::SessionRuntimeSelection;
use crate::workspace::WorkspaceMode;

pub mod silhouette;

/// Maximum byte size allowed for a Bot's `SOUL.md` persona document.
pub const BOT_MAX_SOUL_BYTES: usize = 24 * 1024;

/// Maximum lines auto-injected from `MEMORY.md` on each Bot turn.
pub const BOT_MEMORY_MAX_LINES: usize = 200;

/// Maximum bytes auto-injected from `MEMORY.md` on each Bot turn.
pub const BOT_MEMORY_MAX_BYTES: usize = 24 * 1024;

/// Maximum lines auto-injected from a thread-scoped private note.
pub const BOT_THREAD_MEMORY_MAX_LINES: usize = 100;

/// Maximum bytes auto-injected from a thread-scoped private note.
pub const BOT_THREAD_MEMORY_MAX_BYTES: usize = 12 * 1024;

/// Minimum delay for a self-scheduled `check_back` wait (1 minute).
pub const BOT_CHECK_BACK_MIN_MS: i64 = 60 * 1000;

/// Maximum delay for a self-scheduled `check_back` wait (90 days).
pub const BOT_CHECK_BACK_MAX_MS: i64 = 90 * 24 * 60 * 60 * 1000;

/// Maximum pending `check_back` waits per conversation.
pub const BOT_CHECK_BACK_MAX_PER_SESSION: usize = 10;

/// Maximum pending `check_back` waits per Bot.
pub const BOT_CHECK_BACK_MAX_PER_BOT: usize = 50;

/// Correlation prefix written on system notices emitted by `vibex_bot_noop` so
/// Desktop, IM, and remote surfaces suppress unread counters and chat echoes
/// for quiet routine turns.
pub const BOT_NOOP_CORRELATION_PREFIX: &str = "vibex:bot:noop:";

/// Correlation prefix written on agent messages appended by
/// `FreshRoutineSession` conditional delivery into a Bot's bound direct topic.
pub const BOT_ROUTINE_DELIVERY_CORRELATION_PREFIX: &str = "vibex:bot:routine_delivery:";

/// System-continuation policy ID for a newly created Bot's proactive opening greeting.
///
/// Carried on `MessageProvenance::SystemContinuation { policy_id, .. }` so Bot chat UIs
/// hide the internal bootstrap trigger and surface only the Bot's opening greeting bubble.
pub const BOT_FIRST_LOOK_GREETING_POLICY_ID: &str = "bot:first_look_greeting";

/// Built-in engineering templates offered when creating a new Bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotTemplateId {
    EngineeringPartner,
    RepoSteward,
    PrReviewer,
    BugDetective,
    RepoHealthWatcher,
    ReleaseAssistant,
    Custom,
}

impl BotTemplateId {
    pub const ALL: [Self; 7] = [
        Self::EngineeringPartner,
        Self::RepoSteward,
        Self::PrReviewer,
        Self::BugDetective,
        Self::RepoHealthWatcher,
        Self::ReleaseAssistant,
        Self::Custom,
    ];
}

/// Functional role outfit overlaid on a Bot avatar for instant visual recognition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotOutfitId {
    Headphones,
    Reviewer,
    Detective,
    HardHat,
    Release,
    NightShift,
    Security,
}

impl BotOutfitId {
    pub const ALL: [Self; 7] = [
        Self::Headphones,
        Self::Reviewer,
        Self::Detective,
        Self::HardHat,
        Self::Release,
        Self::NightShift,
        Self::Security,
    ];
}

/// Semantic low-saturation tile palette or arbitrary custom sRGB color used for a Bot's identity accent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotAvatarColor {
    Slate,
    Indigo,
    Sky,
    Teal,
    Emerald,
    Amber,
    Coral,
    Rose,
    Plum,
    Obsidian,
    /// Theme-adaptive contrast monochrome: sleek black in light theme, crisp white in dark theme.
    Monochrome,
    /// User-selected arbitrary sRGB color (serialized as `"#RRGGBB"`).
    Custom {
        r: u8,
        g: u8,
        b: u8,
    },
}

impl BotAvatarColor {
    pub const ALL: [Self; 11] = [
        Self::Slate,
        Self::Indigo,
        Self::Sky,
        Self::Teal,
        Self::Emerald,
        Self::Amber,
        Self::Coral,
        Self::Rose,
        Self::Plum,
        Self::Obsidian,
        Self::Monochrome,
    ];

    /// Whether this color is a custom user-chosen sRGB value.
    pub const fn is_custom(self) -> bool {
        matches!(self, Self::Custom { .. })
    }

    /// Canonical RGB triplet representing this Bot color.
    pub const fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Slate => (0x64, 0x74, 0x8B),
            Self::Indigo => (0x63, 0x66, 0xF1),
            Self::Sky => (0x0E, 0xA5, 0xE9),
            Self::Teal => (0x14, 0xB8, 0xA6),
            Self::Emerald => (0x10, 0xB9, 0x81),
            Self::Amber => (0xF5, 0x9E, 0x0B),
            Self::Coral => (0xF9, 0x73, 0x16),
            Self::Rose => (0xF4, 0x3F, 0x5E),
            Self::Plum => (0xA8, 0x55, 0xF7),
            Self::Obsidian => (0x1E, 0x29, 0x3B),
            Self::Monochrome => (0x18, 0x18, 0x1B),
            Self::Custom { r, g, b } => (r, g, b),
        }
    }

    /// Theme-aware RGB triplet: resolves [`Self::Monochrome`] to crisp white on
    /// dark themes and sleek black on light themes.
    pub const fn rgb_for_theme(self, dark: bool) -> (u8, u8, u8) {
        match self {
            Self::Monochrome if dark => (0xF5, 0xF5, 0xF7),
            Self::Monochrome => (0x18, 0x18, 0x1B),
            other => other.rgb(),
        }
    }

    /// Uppercase `#RRGGBB` hex representation of this color.
    pub fn to_hex(self) -> String {
        let (r, g, b) = self.rgb();
        format!("#{r:02X}{g:02X}{b:02X}")
    }

    /// Parses a user-entered hex or RGB color code into `(r, g, b)`.
    ///
    /// Accepts `#RRGGBB`, `RRGGBB`, `#RGB`, `RGB`, `rgb(R, G, B)`, `rgb(R G B)`,
    /// and plain `R, G, B` or `R G B` triplets.
    pub fn parse_rgb_code(raw: &str) -> Option<(u8, u8, u8)> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }

        // 1. CSS `rgb(...)` wrapper
        let lower = s.to_ascii_lowercase();
        if let Some(inner) = lower.strip_prefix("rgb(").and_then(|t| t.strip_suffix(')')) {
            return parse_rgb_triplet(inner);
        }

        // 2. Plain `R, G, B` or `R G B`
        if s.contains(',') || s.contains(' ') {
            return parse_rgb_triplet(s);
        }

        // 3. Hex `#RRGGBB`, `RRGGBB`, `#RGB`, `RGB`
        let hex = s.strip_prefix('#').unwrap_or(s);
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some((r, g, b));
        }
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()?;
            return Some((r * 17, g * 17, b * 17));
        }

        None
    }

    /// Constructs a [`Self::Custom`] color from a hex or RGB code string.
    pub fn from_rgb_code(raw: &str) -> Option<Self> {
        let (r, g, b) = Self::parse_rgb_code(raw)?;
        Some(Self::Custom { r, g, b })
    }

    /// Whether the tile color is dark enough to warrant a subtle light stroke on dark surfaces.
    pub const fn is_dark(self) -> bool {
        match self {
            Self::Slate | Self::Indigo | Self::Plum | Self::Obsidian | Self::Monochrome => true,
            Self::Sky | Self::Teal | Self::Emerald | Self::Amber | Self::Coral | Self::Rose => {
                false
            }
            Self::Custom { r, g, b } => {
                // Integer Rec.709 luminance threshold (~110/255): 2126*r + 7152*g + 722*b < 1_100_000
                (2126_u32 * r as u32 + 7152_u32 * g as u32 + 722_u32 * b as u32) < 1_100_000
            }
        }
    }
}

fn parse_rgb_triplet(raw: &str) -> Option<(u8, u8, u8)> {
    let parts: Vec<&str> = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != 3 {
        return None;
    }
    let r = parts[0].parse::<u8>().ok()?;
    let g = parts[1].parse::<u8>().ok()?;
    let b = parts[2].parse::<u8>().ok()?;
    Some((r, g, b))
}

impl Serialize for BotAvatarColor {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match *self {
            Self::Slate => serializer.serialize_str("slate"),
            Self::Indigo => serializer.serialize_str("indigo"),
            Self::Sky => serializer.serialize_str("sky"),
            Self::Teal => serializer.serialize_str("teal"),
            Self::Emerald => serializer.serialize_str("emerald"),
            Self::Amber => serializer.serialize_str("amber"),
            Self::Coral => serializer.serialize_str("coral"),
            Self::Rose => serializer.serialize_str("rose"),
            Self::Plum => serializer.serialize_str("plum"),
            Self::Obsidian => serializer.serialize_str("obsidian"),
            Self::Monochrome => serializer.serialize_str("monochrome"),
            Self::Custom { r, g, b } => {
                serializer.serialize_str(&format!("#{r:02X}{g:02X}{b:02X}"))
            }
        }
    }
}

impl<'de> Deserialize<'de> for BotAvatarColor {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        let normalized = raw.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "slate" => Ok(Self::Slate),
            "indigo" => Ok(Self::Indigo),
            "sky" => Ok(Self::Sky),
            "teal" => Ok(Self::Teal),
            "emerald" => Ok(Self::Emerald),
            "amber" => Ok(Self::Amber),
            "coral" => Ok(Self::Coral),
            "rose" => Ok(Self::Rose),
            "plum" => Ok(Self::Plum),
            "obsidian" => Ok(Self::Obsidian),
            "monochrome" | "mono" | "black" | "white" | "ink" => Ok(Self::Monochrome),
            _ => Self::from_rgb_code(&raw).ok_or_else(|| {
                serde::de::Error::custom(format!(
                    "unknown BotAvatarColor '{raw}': expected preset name or hex/rgb code"
                ))
            }),
        }
    }
}

/// Crop parameters for user-uploaded custom avatar images.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAvatarCrop {
    pub zoom: f32,
    pub focus_x: f32,
    pub focus_y: f32,
}

impl Default for BotAvatarCrop {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            focus_x: 0.5,
            focus_y: 0.5,
        }
    }
}

/// Parametric eye pair placement in a normalized `0..100` avatar canvas.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSilhouetteEyes {
    pub x: f32,
    pub y: f32,
    pub spacing: f32,
    #[serde(default = "default_silhouette_eye_scale")]
    pub scale: f32,
}

fn default_silhouette_eye_scale() -> f32 {
    1.0
}

impl Default for BotSilhouetteEyes {
    fn default() -> Self {
        Self {
            x: 50.0,
            y: 50.0,
            spacing: 16.0,
            scale: 1.0,
        }
    }
}

/// Geometry-only monochrome silhouette specification in a `0 0 100 100` viewBox.
/// Color, inferred 3D volume, blinking, gaze, and state animations are controlled
/// deterministically by the avatar renderer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSilhouetteSpec {
    pub id: String,
    pub name: String,
    pub body_path: String,
    pub eyes: BotSilhouetteEyes,
}

/// Default 3D silhouette used whenever a Bot has no custom silhouette specified
/// (matches the flagship `preset-orb` spherical silhouette).
pub fn default_bot_silhouette() -> BotSilhouetteSpec {
    BotSilhouetteSpec {
        id: "preset-orb".to_string(),
        name: "Orb".to_string(),
        body_path: "M 50 14 A 36 36 0 1 1 50 86 A 36 36 0 1 1 50 14 Z".to_string(),
        eyes: BotSilhouetteEyes {
            x: 50.0,
            y: 50.0,
            spacing: 22.0,
            scale: 1.12,
        },
    }
}

impl Default for BotSilhouetteSpec {
    fn default() -> Self {
        default_bot_silhouette()
    }
}

/// Visual source for a Bot avatar.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotAvatarKind {
    Silhouette {
        spec: BotSilhouetteSpec,
    },
    CustomImage {
        asset_path: String,
        #[serde(default)]
        crop: BotAvatarCrop,
    },
    Emoji {
        emoji: String,
    },
}

impl<'de> Deserialize<'de> for BotAvatarKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum WireBotAvatarKind {
            Silhouette {
                spec: BotSilhouetteSpec,
            },
            CustomImage {
                asset_path: String,
                #[serde(default)]
                crop: BotAvatarCrop,
            },
            Emoji {
                emoji: String,
            },
            /// Legacy built-in mascot records stored in older databases migrate
            /// seamlessly onto the default 3D silhouette.
            Mascot {
                #[serde(default)]
                #[allow(dead_code)]
                species: Option<String>,
            },
        }

        match WireBotAvatarKind::deserialize(deserializer)? {
            WireBotAvatarKind::Silhouette { spec } => Ok(Self::Silhouette { spec }),
            WireBotAvatarKind::CustomImage { asset_path, crop } => {
                Ok(Self::CustomImage { asset_path, crop })
            }
            WireBotAvatarKind::Emoji { emoji } => Ok(Self::Emoji { emoji }),
            WireBotAvatarKind::Mascot { .. } => Ok(Self::default()),
        }
    }
}

impl Default for BotAvatarKind {
    fn default() -> Self {
        Self::Silhouette {
            spec: default_bot_silhouette(),
        }
    }
}

/// Layered customizable Bot avatar configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAvatar {
    #[serde(default)]
    pub kind: BotAvatarKind,
    #[serde(default = "default_bot_avatar_color")]
    pub tile_color: BotAvatarColor,
    #[serde(default)]
    pub outfit: Option<BotOutfitId>,
    #[serde(default = "default_avatar_revision")]
    pub revision: u64,
}

fn default_bot_avatar_color() -> BotAvatarColor {
    BotAvatarColor::Indigo
}

fn default_avatar_revision() -> u64 {
    1
}

impl Default for BotAvatar {
    fn default() -> Self {
        Self {
            kind: BotAvatarKind::default(),
            tile_color: default_bot_avatar_color(),
            outfit: Some(BotOutfitId::Headphones),
            revision: 1,
        }
    }
}

/// State-driven mascot expression mapped directly from live runtime state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotExpressionState {
    Idle,
    Working,
    NeedsYou,
    Waiting,
    Paused,
    Celebration,
}

/// Marker emitted alone by a Bot to stay silent in a room or thread.
pub const BOT_QUIET_MARKER: &str = "[[QUIET]]";

/// Marker separating consecutive short chat bubbles inside a single Bot turn.
pub const BOT_BUBBLE_SPLIT_MARKER: &str = "[[NEXT]]";

/// Returns `true` when `text` is a quiet-suppression reply (`[[QUIET]]`).
pub fn is_bot_quiet_reply(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case(BOT_QUIET_MARKER)
}

/// Returns `true` when `text` (trimmed) is a non-empty prefix of `[[QUIET]]`,
/// used during live streaming so a quiet marker never flashes in the UI.
pub fn is_potential_bot_quiet_prefix(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > BOT_QUIET_MARKER.len() {
        return false;
    }
    BOT_QUIET_MARKER.as_bytes()[..trimmed.len()].eq_ignore_ascii_case(trimmed.as_bytes())
}

fn split_bot_bubbles_raw(text: &str) -> (Vec<&str>, bool) {
    let bytes = text.as_bytes();
    let marker = BOT_BUBBLE_SPLIT_MARKER.as_bytes();
    let mut segments = Vec::new();
    let mut seg_start = 0usize;
    let mut i = 0usize;
    let mut at_line_start = true;
    let mut fence: Option<(u8, usize)> = None;
    let mut inline_ticks: Option<usize> = None;

    while i < bytes.len() {
        if at_line_start && inline_ticks.is_none() {
            let mut j = i;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b'`' || bytes[j] == b'~') {
                let ch = bytes[j];
                let mut k = j;
                while k < bytes.len() && bytes[k] == ch {
                    k += 1;
                }
                let run = k - j;
                if run >= 3 {
                    match fence {
                        None => {
                            fence = Some((ch, run));
                            while k < bytes.len() && bytes[k] != b'\n' {
                                k += 1;
                            }
                            if k < bytes.len() {
                                k += 1;
                            }
                            i = k;
                            at_line_start = true;
                            continue;
                        }
                        Some((fch, flen)) if fch == ch && run >= flen => {
                            let mut rest = k;
                            while rest < bytes.len()
                                && (bytes[rest] == b' '
                                    || bytes[rest] == b'\t'
                                    || bytes[rest] == b'\r')
                            {
                                rest += 1;
                            }
                            if rest == bytes.len() || bytes[rest] == b'\n' {
                                fence = None;
                                i = if rest < bytes.len() { rest + 1 } else { rest };
                                at_line_start = true;
                                continue;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if fence.is_some() {
            at_line_start = bytes[i] == b'\n';
            i += 1;
            continue;
        }

        if bytes[i] == b'`' {
            let mut k = i;
            while k < bytes.len() && bytes[k] == b'`' {
                k += 1;
            }
            let run = k - i;
            match inline_ticks {
                None => inline_ticks = Some(run),
                Some(open) if open == run => inline_ticks = None,
                _ => {}
            }
            at_line_start = false;
            i = k;
            continue;
        }

        if inline_ticks.is_none()
            && i + marker.len() <= bytes.len()
            && bytes[i..i + marker.len()].eq_ignore_ascii_case(marker)
        {
            segments.push(&text[seg_start..i]);
            i += marker.len();
            seg_start = i;
            at_line_start = false;
            continue;
        }

        at_line_start = bytes[i] == b'\n';
        i += 1;
    }

    segments.push(&text[seg_start..]);
    let inside_code = fence.is_some() || inline_ticks.is_some();
    (segments, inside_code)
}

fn strip_trailing_partial_marker(segment: &str) -> &str {
    let trimmed_end = segment.trim_end_matches([' ', '\t', '\r', '\n']);
    let bytes = trimmed_end.as_bytes();
    let markers = [
        BOT_BUBBLE_SPLIT_MARKER.as_bytes(),
        BOT_QUIET_MARKER.as_bytes(),
    ];
    let max_prefix = markers
        .iter()
        .map(|m| m.len().saturating_sub(1))
        .max()
        .unwrap_or(0)
        .min(bytes.len());

    for len in (1..=max_prefix).rev() {
        let start = bytes.len() - len;
        if !trimmed_end.is_char_boundary(start) {
            continue;
        }
        let tail = &bytes[start..];
        if markers
            .iter()
            .any(|m| len < m.len() && m[..len].eq_ignore_ascii_case(tail))
        {
            return &trimmed_end[..start];
        }
    }
    trimmed_end
}

/// Splits a completed Bot reply on `[[NEXT]]` markers outside Markdown code
/// fences and inline code spans. Returns an empty `Vec` for quiet replies.
pub fn split_bot_message_bubbles(text: &str) -> Vec<String> {
    if is_bot_quiet_reply(text) {
        return Vec::new();
    }
    let (segments, _) = split_bot_bubbles_raw(text);
    segments
        .into_iter()
        .map(str::trim)
        .filter(|seg| !seg.is_empty() && !is_bot_quiet_reply(seg))
        .map(str::to_string)
        .collect()
}

/// Streaming variant of [`split_bot_message_bubbles`]: suppresses partial
/// `[[QUIET]]` prefixes and trims trailing incomplete `[[NEXT]]` / `[[QUIET]]`
/// marker fragments outside code spans so raw markers never flicker in UI.
pub fn split_bot_message_bubbles_streaming(text: &str) -> Vec<String> {
    if is_bot_quiet_reply(text) || is_potential_bot_quiet_prefix(text) {
        return Vec::new();
    }
    let (mut segments, inside_code) = split_bot_bubbles_raw(text);
    if !inside_code && let Some(last) = segments.last_mut() {
        *last = strip_trailing_partial_marker(last);
    }
    segments
        .into_iter()
        .map(str::trim)
        .filter(|seg| !seg.is_empty() && !is_bot_quiet_reply(seg))
        .map(str::to_string)
        .collect()
}

/// Returns `true` when `text` starts with a host-stamped internal provenance
/// envelope header (routines, worker coordinator wakes, forge/GitHub steward
/// events, or any `authority=owner_routine` / `authority=info_only` envelope).
///
/// Serves as a defense-in-depth fallback alongside
/// [`crate::vibex_use::MessageProvenance::SystemContinuation`] so legacy
/// untagged rows and pre-built previews never leak internal system triggers
/// into user-facing UI surfaces.
pub fn is_internal_provenance_envelope_text(text: &str) -> bool {
    let trimmed = text.trim_start();
    let Some(first_line) = trimmed.lines().next() else {
        return false;
    };
    if first_line.starts_with("[From Worker Coordinator · ")
        || first_line.starts_with("[From Remote Worker Coordinator · ")
        || first_line.starts_with("[From Routine: ")
        || (first_line.starts_with("[Group Chat: ") && first_line.contains(" · You are: @"))
    {
        return true;
    }
    if first_line.starts_with("[From ") {
        if first_line.contains(" · authority=owner_routine")
            || first_line.contains(" · authority=info_only")
        {
            return true;
        }
        // Also catch ellipsized single-line previews of host-stamped envelopes
        // whose `authority=` suffix was truncated before rendering.
        if let Some((_, after_sender)) = first_line.split_once(" · ") {
            let kind_token = after_sender
                .split([' ', '·', ']', '…'])
                .next()
                .unwrap_or("");
            if matches!(
                kind_token,
                "routine"
                    | "worker_wake"
                    | "remote_worker_wake"
                    | "worker_resume_digest"
                    | "github_steward_event"
                    | "gitlab_steward_event"
                    | "forgejo_steward_event"
                    | "gitee_steward_event"
                    | "bitbucket_steward_event"
                    | "forge_steward_event"
                    | "check_back"
                    | "dream"
                    | "first_look_greeting"
                    | "bot_first_look_greeting"
                    | "direct_topic_kickoff"
                    | "quota_resume"
                    | "watch_pr"
                    | "watch_pr_autofix"
                    | "delegation_report"
                    | "wait_fired"
                    | "bot_wait"
                    | "peer_message"
                    | "peer_bot_handoff"
                    | "peer_collab_result"
                    | "peer_reply"
                    | "remote_bot_room"
                    | "bot_room_handoff"
                    | "cloud_assistant_handoff_result"
            ) || kind_token.starts_with("peer_bot:")
                || ((first_line.ends_with('…') || first_line.ends_with("..."))
                    && (after_sender.starts_with("github_steward_")
                        || after_sender.starts_with("gitlab_steward_")
                        || after_sender.starts_with("forgejo_steward_")
                        || after_sender.starts_with("gitee_steward_")
                        || after_sender.starts_with("bitbucket_steward_")
                        || after_sender.starts_with("forge_steward_")
                        || after_sender.starts_with("worker_wake")
                        || after_sender.starts_with("remote_worker_")
                        || after_sender.starts_with("worker_resume_")
                        || after_sender.starts_with("routine")
                        || after_sender.starts_with("check_back")
                        || after_sender.starts_with("direct_topic_")
                        || after_sender.starts_with("quota_resume")
                        || after_sender.starts_with("watch_pr")
                        || after_sender.starts_with("delegation_")
                        || after_sender.starts_with("peer_collab_")
                        || after_sender.starts_with("peer_bot")
                        || after_sender.starts_with("remote_bot_room")
                        || after_sender.starts_with("bot_room_handoff")
                        || after_sender.starts_with("cloud_assistant_")))
            {
                return true;
            }
        }
    }
    false
}

/// Returns `true` when a persisted user timeline message is a host/system
/// continuation trigger (scheduled task, routine, worker wake, repo steward
/// event, automation step, first-look greeting, etc.) that must never be
/// displayed as a human user message or preview anywhere in the UI.
pub fn is_hidden_system_user_message(msg: &crate::timeline::UserMessagePayload) -> bool {
    matches!(
        msg.provenance,
        crate::vibex_use::MessageProvenance::SystemContinuation { .. }
    ) || is_internal_provenance_envelope_text(&msg.text)
}

/// Normalizes a candidate Bot chat, room, or topic preview string for
/// single-line UI display, stripping `[[NEXT]]` burst markers, collapsing
/// whitespace, and suppressing empty, `[[QUIET]]`, or internal
/// provenance-envelope strings.
pub fn sanitize_bot_preview_text(raw: &str) -> Option<String> {
    if is_internal_provenance_envelope_text(raw) {
        return None;
    }
    let bubbles = split_bot_message_bubbles(raw);
    if bubbles.is_empty() {
        return None;
    }
    let joined = bubbles.join(" ");
    let collapsed = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty()
        || is_bot_quiet_reply(&collapsed)
        || is_internal_provenance_envelope_text(&collapsed)
    {
        return None;
    }
    Some(collapsed)
}

/// Reply tone preset injected into the Bot's stable system prompt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotReplyStyle {
    #[default]
    Concise,
    WarmDetailed,
    BulletPoints,
    ChattyBurst,
}

/// Autonomy preset mapped onto `AgentSessionSafety` and delegation budgets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotAutonomyPreset {
    #[default]
    Cautious,
    StandardEngineering,
    HighAutonomy,
}

/// Whether the Bot delegates code modifications to isolated worktree workers
/// (default) or works directly in a single bound workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum BotExecutionPolicy {
    #[default]
    DelegateCodeWork,
    DirectInWorkspace {
        project_id: ProjectId,
    },
}

/// Memory governance switches for a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMemoryConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub tidy_up_enabled: bool,
    #[serde(default = "default_true")]
    pub thread_scoped_memory: bool,
}

fn default_true() -> bool {
    true
}

impl Default for BotMemoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            tidy_up_enabled: true,
            thread_scoped_memory: true,
        }
    }
}

/// Proactive read-only inspection configuration (`Look around`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLookAroundConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_look_around_interval_minutes")]
    pub interval_minutes: u32,
    #[serde(default)]
    pub weekdays_only: bool,
    #[serde(default)]
    pub consecutive_failures: u32,
}

fn default_look_around_interval_minutes() -> u32 {
    240
}

impl Default for BotLookAroundConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: default_look_around_interval_minutes(),
            weekdays_only: false,
            consecutive_failures: 0,
        }
    }
}

/// Execution backing for a persistent Bot in Vibex Bot Space.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotBackingKind {
    /// Local Bot backed by an ACP coding Agent runtime and worktree engine.
    #[default]
    LocalRuntime,
    /// Third-party hosted Cloud Assistant Bot backed by a connected cloud account.
    CloudAssistant,
}

impl BotBackingKind {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::LocalRuntime => "local_runtime",
            Self::CloudAssistant => "cloud_assistant",
        }
    }

    pub fn from_db_str(value: &str) -> Self {
        match value.trim() {
            "cloud_assistant" => Self::CloudAssistant,
            _ => Self::LocalRuntime,
        }
    }
}

/// Authoritative record for a persistent Vibex Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRecord {
    pub id: BotId,
    pub slug: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub backing_kind: BotBackingKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_assistant_account_id: Option<crate::CloudAssistantAccountId>,
    #[serde(default)]
    pub template_id: Option<BotTemplateId>,
    #[serde(default)]
    pub avatar: BotAvatar,
    #[serde(default)]
    pub reply_style: BotReplyStyle,
    pub soul: String,
    pub soul_sha256: String,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub first_look_completed: bool,
    #[serde(default)]
    pub default_runtime: Option<SessionRuntimeSelection>,
    #[serde(default)]
    pub autonomy_preset: BotAutonomyPreset,
    #[serde(default = "default_bot_safety")]
    pub safety: AgentSessionSafety,
    #[serde(default)]
    pub tools: SessionToolSettings,
    #[serde(default)]
    pub execution_policy: BotExecutionPolicy,
    #[serde(default)]
    pub allowed_project_ids: Vec<ProjectId>,
    #[serde(default)]
    pub skill_project_ids: Vec<ProjectId>,
    pub home_workspace_id: WorkspaceId,
    #[serde(default)]
    pub home_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub accepted_offers: Vec<String>,
    #[serde(default)]
    pub memory_config: BotMemoryConfig,
    #[serde(default)]
    pub look_around: BotLookAroundConfig,
    #[serde(default)]
    pub peer_link_preset: crate::BotPeerLinkPreset,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub archived_at_ms: Option<i64>,
}

/// Role of a session attached to a Bot in `bot_sessions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotSessionKind {
    Home,
    Thread,
    ImThread,
    RoutineRun,
    LookAroundRun,
    TidyUpRun,
    StandbyTopic,
    /// Isolated read-only session created for inbound colleague peer consults
    /// and negotiations so external requests never bleed into `home_session_id`.
    PeerConsult,
    /// Local append-only mirror of a remote third-party Cloud Assistant conversation.
    CloudMirror,
}

impl BotSessionKind {
    /// Returns `true` when this Bot session kind is an internal background
    /// execution session rather than a direct user conversation.
    pub const fn is_internal_background(self) -> bool {
        matches!(
            self,
            Self::RoutineRun
                | Self::LookAroundRun
                | Self::TidyUpRun
                | Self::StandbyTopic
                | Self::PeerConsult
        )
    }

    /// Returns `true` when standalone terminal turn notifications
    /// (`TurnCompleted` / `TurnFailed`), Live Updates cards, and direct Bot
    /// unread counters must be suppressed for this session kind.
    ///
    /// - Background kinds (`RoutineRun`, `LookAroundRun`, `TidyUpRun`,
    ///   `StandbyTopic`, `PeerConsult`) are internal execution sessions.
    /// - `Thread` is a per-Bot backing session inside a multi-Bot `BotRoom`
    ///   (rooms surface replies via room events rather than raw thread sessions).
    /// - `ImThread` delivers replies directly to the bound external IM platform.
    ///
    /// Blocking attention notifications (`ApprovalRequired` / `InputRequired`)
    /// are unaffected so permission cards still reach every surface.
    pub const fn suppresses_terminal_notifications(self) -> bool {
        matches!(
            self,
            Self::Thread
                | Self::ImThread
                | Self::RoutineRun
                | Self::LookAroundRun
                | Self::TidyUpRun
                | Self::StandbyTopic
                | Self::PeerConsult
        )
    }
}

/// Association between a Bot and an underlying `AgentSession`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSessionLink {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    pub kind: BotSessionKind,
    #[serde(default)]
    pub external_ref: Option<String>,
    pub is_home: bool,
    pub created_at_ms: i64,
}

/// Enriched summary of a Bot's active or historical `home` chat session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotHomeSessionSummary {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    pub is_home: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_bot_home_session_state")]
    pub state: AgentSessionState,
    #[serde(default)]
    pub unread_count: u32,
    #[serde(default)]
    pub pending_attention_count: u32,
    #[serde(default)]
    pub message_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_context_reset_at_ms: Option<i64>,
}

/// Persisted lazy context-reset state for a Bot direct chat session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotDirectContextResetState {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_at_ms: Option<i64>,
}

fn default_bot_home_session_state() -> AgentSessionState {
    AgentSessionState::Idle
}

/// Human-facing work item status owned by a Bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotItemStatus {
    Planned,
    Working,
    Waiting,
    NeedsYou,
    Done,
    Canceled,
}

impl BotItemStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::NeedsYou => "needs_you",
            Self::Done => "done",
            Self::Canceled => "canceled",
        }
    }

    pub const fn is_open(self) -> bool {
        matches!(
            self,
            Self::Planned | Self::Working | Self::Waiting | Self::NeedsYou
        )
    }
}

/// External pull request reference attached to a `BotItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPrRef {
    pub repo: String,
    pub number: u64,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

/// External issue reference attached to a `BotItem`, symmetric to `BotPrRef`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotIssueRef {
    pub repo: String,
    pub number: u64,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

/// Structured question or approval prompt surfaced when an item enters `NeedsYou`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotItemQuestion {
    pub prompt: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub worker_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub approval_request_id: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
}

/// Human-facing work item tracked by a Bot (`#1`, `#2`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotItem {
    pub id: BotItemId,
    pub bot_id: BotId,
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub summary: Option<String>,
    pub status: BotItemStatus,
    #[serde(default)]
    pub origin_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub linked_delegation_ids: Vec<AgentDelegationId>,
    #[serde(default)]
    pub linked_pr_refs: Vec<BotPrRef>,
    #[serde(default)]
    pub linked_issue_refs: Vec<BotIssueRef>,
    #[serde(default)]
    pub question: Option<BotItemQuestion>,
    #[serde(default)]
    pub snoozed_until_ms: Option<i64>,
    #[serde(default)]
    pub dismissed_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Kind of one-shot wait or scheduled follow-up owned by a Bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotWaitKind {
    CheckBack,
    WatchPr,
    QuotaResume,
    /// Durable multi-day reconciliation wait for an in-flight Cloud Assistant handoff.
    CloudAssistantHandoff,
}

/// Lifecycle state of a `BotWait`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotWaitStatus {
    Pending,
    Fired,
    Expired,
    Canceled,
}

/// Durable one-shot wait (`check_back`, `watch_pr`, or quota auto-resume).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWait {
    pub id: BotWaitId,
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    #[serde(default)]
    pub item_id: Option<BotItemId>,
    pub kind: BotWaitKind,
    #[serde(default)]
    pub trigger: serde_json::Value,
    pub prompt: String,
    #[serde(default)]
    pub attempt: u32,
    #[serde(default = "default_wait_max_attempts")]
    pub max_attempts: u32,
    pub due_at_ms: i64,
    pub status: BotWaitStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

fn default_wait_max_attempts() -> u32 {
    2
}

/// Cross-device read/clear state for inbox items (`Needs you` / `Today`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotInboxMarkState {
    Unread,
    Read,
    Cleared,
}

/// Persistent inbox mark synchronized across Desktop, Mobile, and TUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotInboxMark {
    pub target_kind: String,
    pub target_id: String,
    pub state: BotInboxMarkState,
    pub updated_at_ms: i64,
}

/// Scope for a Bot memory mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotMemoryScope {
    Global,
    Thread,
    Topic,
}

/// Audit log entry written to `meta/memory-journal.jsonl` for Undo support.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMemoryJournalEntry {
    pub id: String,
    pub bot_id: BotId,
    pub timestamp_ms: i64,
    pub action: String,
    pub scope: BotMemoryScope,
    pub target_file: String,
    pub summary: String,
    pub previous_content: String,
    pub new_content: String,
    #[serde(default)]
    pub archived_lines: Vec<String>,
    #[serde(default)]
    pub undone: bool,
}

/// Snapshot of a Bot's memory files and budget utilization for UI panels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMemorySnapshot {
    pub bot_id: BotId,
    pub home_dir: String,
    pub soul: String,
    pub soul_drift: Option<BotSoulDrift>,
    pub global_markdown: String,
    pub global_lines: usize,
    pub global_bytes: usize,
    pub global_max_lines: usize,
    pub global_max_bytes: usize,
    pub thread_session_id: Option<VibexSessionId>,
    pub thread_markdown: Option<String>,
    pub thread_lines: usize,
    pub thread_bytes: usize,
    pub topic_files: Vec<BotMemoryTopicSummary>,
    pub recent_journal: Vec<BotMemoryJournalEntry>,
}

/// Detected difference between the DB truth for `soul` and `meta/SOUL.md` on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSoulDrift {
    pub disk_content: String,
    pub disk_sha256: String,
    pub db_sha256: String,
}

/// Resolution choice when `meta/SOUL.md` was edited externally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotSoulDriftResolution {
    ApplyDiskToDb,
    KeepDbAndOverwriteDisk,
}

/// Summary of one topic note under `home/memory/<topic>.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMemoryTopicSummary {
    pub slug: String,
    pub title: String,
    pub lines: usize,
    pub bytes: usize,
}

/// Tool-verified onboarding check item shown on a new Bot's `First Look` screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirstLookStepStatus {
    Pending,
    Running,
    Done,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstLookStep {
    pub key: String,
    pub label: String,
    pub detail: Option<String>,
    pub status: FirstLookStepStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstLookSnapshot {
    pub bot_id: BotId,
    pub completed: bool,
    pub steps: Vec<FirstLookStep>,
}

/// Authority level assigned by the host provenance envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotInputAuthority {
    Owner,
    OwnerRoutine,
    InfoOnly,
}

/// Unified `Needs you` attention card aggregating Bot questions and worker approvals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotNeedsYouEntry {
    pub id: String,
    pub bot_id: BotId,
    pub bot_name: String,
    pub item_id: Option<BotItemId>,
    pub item_number: Option<u64>,
    pub session_id: VibexSessionId,
    pub worker_session_id: Option<VibexSessionId>,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    pub approval_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_instance_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_collaboration_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_action_kind: Option<crate::PeerNeedsYouActionKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_recipient_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_reply_draft: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_redaction_warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_action: Option<crate::CloudAssistantNeedsYouPayload>,
    pub unread: bool,
    pub created_at_ms: i64,
}

/// Summary of an active delegated worker owned by a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWorkerSummary {
    pub delegation_id: AgentDelegationId,
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<VibexSessionId>,
    pub item_id: Option<BotItemId>,
    pub item_number: Option<u64>,
    pub child_session_id: Option<VibexSessionId>,
    pub project_id: Option<ProjectId>,
    pub workspace_id: Option<WorkspaceId>,
    pub title: String,
    pub status: String,
    pub needs_attention: bool,
    pub human_controlled: bool,
    pub updated_at_ms: i64,
}

/// How a Bot came to manage a project Agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotManagedSessionOrigin {
    /// Created by the Bot inside an authorized project workspace or worktree.
    Created,
    /// Existing project session explicitly handed over to the Bot by the user.
    HandedOver,
}

/// Active custody state of a Bot over a project Agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotManagedSessionState {
    /// Bot holds active control and may send messages or delegate into the session.
    Controlled,
    /// User typed directly in the session; Bot writes are paused until handed back.
    PausedByHuman,
    /// Custody ended (reclaimed by user or Bot deleted); session stays intact.
    Released,
}

impl BotManagedSessionState {
    pub const fn can_bot_write(self) -> bool {
        matches!(self, Self::Controlled)
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Controlled | Self::PausedByHuman)
    }
}

/// Durable Bot-level custody record linking a Bot to a project Agent session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotManagedSessionRecord {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    pub project_id: ProjectId,
    pub workspace_id: WorkspaceId,
    pub origin: BotManagedSessionOrigin,
    pub state: BotManagedSessionState,
    #[serde(default)]
    pub keep_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<BotItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Projection of a Bot-managed project session for dual-side `Bots` / `Projects` UIs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotManagedSessionSummary {
    pub bot_id: BotId,
    pub bot_name: String,
    pub bot_avatar: BotAvatar,
    pub session_id: VibexSessionId,
    pub project_id: ProjectId,
    pub project_name: String,
    pub workspace_id: WorkspaceId,
    pub workspace_mode: WorkspaceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_name: Option<String>,
    pub title: String,
    pub session_state: AgentSessionState,
    pub origin: BotManagedSessionOrigin,
    pub custody_state: BotManagedSessionState,
    pub keep_open: bool,
    pub needs_attention: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<BotItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_number: Option<u64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Live operational snapshot for a single Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotStatusSnapshot {
    pub bot: BotRecord,
    pub expression: BotExpressionState,
    pub active_workers: Vec<BotWorkerSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub managed_sessions: Vec<BotManagedSessionSummary>,
    pub needs_you: Vec<BotNeedsYouEntry>,
    pub pending_waits: Vec<BotWait>,
    pub open_items: Vec<BotItem>,
    pub unread_count: usize,
    pub first_look: Option<FirstLookSnapshot>,
    pub authority_host_label: String,
    pub is_headless_server: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_resume_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_offers: Vec<BotOfferCard>,
}

/// Request to create a new Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBotRequest {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub template_id: Option<BotTemplateId>,
    #[serde(default)]
    pub avatar: Option<BotAvatar>,
    #[serde(default)]
    pub reply_style: Option<BotReplyStyle>,
    #[serde(default)]
    pub soul: Option<String>,
    #[serde(default)]
    pub default_runtime: Option<SessionRuntimeSelection>,
    #[serde(default)]
    pub autonomy_preset: Option<BotAutonomyPreset>,
    #[serde(default)]
    pub execution_policy: Option<BotExecutionPolicy>,
    #[serde(default)]
    pub allowed_project_ids: Vec<ProjectId>,
    #[serde(default)]
    pub skill_project_ids: Vec<ProjectId>,
    #[serde(default)]
    pub memory_config: Option<BotMemoryConfig>,
    #[serde(default)]
    pub look_around: Option<BotLookAroundConfig>,
}

/// Request to update mutable properties of an existing Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateBotRequest {
    pub bot_id: BotId,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub avatar: Option<BotAvatar>,
    #[serde(default)]
    pub reply_style: Option<BotReplyStyle>,
    #[serde(default)]
    pub soul: Option<String>,
    #[serde(default)]
    pub default_runtime: Option<SessionRuntimeSelection>,
    #[serde(default)]
    pub autonomy_preset: Option<BotAutonomyPreset>,
    #[serde(default)]
    pub execution_policy: Option<BotExecutionPolicy>,
    #[serde(default)]
    pub allowed_project_ids: Option<Vec<ProjectId>>,
    #[serde(default)]
    pub skill_project_ids: Option<Vec<ProjectId>>,
    #[serde(default)]
    pub memory_config: Option<BotMemoryConfig>,
    #[serde(default)]
    pub look_around: Option<BotLookAroundConfig>,
}

/// Target for handing an existing workspace/worktree over to a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HandOverTarget {
    ExistingBot { bot_id: BotId },
    NewBotFromBranch { name: Option<String> },
}

/// Request for transactional `Hand to bot` workspace transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandOverWorkspaceRequest {
    pub workspace_id: WorkspaceId,
    pub target: HandOverTarget,
    #[serde(default)]
    pub goal: Option<String>,
}

/// Result of handing a workspace over to a Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandOverWorkspaceResult {
    pub bot: BotRecord,
    pub item: BotItem,
    pub home_session_id: VibexSessionId,
    pub linked_session_ids: Vec<VibexSessionId>,
}

/// Request to hand an existing project Agent session over to a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandOverSessionRequest {
    pub session_id: VibexSessionId,
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Result of handing an existing project Agent session over to a Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandOverSessionResult {
    pub bot: BotRecord,
    pub record: BotManagedSessionRecord,
    pub home_session_id: VibexSessionId,
}

/// Inline interactive offer emitted by a Bot inside a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotOfferCard {
    pub offer_id: String,
    pub kind: String,
    pub title: String,
    pub description: String,
    pub action_label: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    pub accepted: bool,
    #[serde(default)]
    pub dismissed: bool,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
}

/// Live events emitted by the Bot subsystem to connected clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotEvent {
    BotCreated {
        bot: BotRecord,
    },
    BotUpdated {
        bot: BotRecord,
    },
    BotDeleted {
        bot_id: BotId,
    },
    BotExpressionChanged {
        bot_id: BotId,
        expression: BotExpressionState,
    },
    ItemUpserted {
        item: BotItem,
    },
    WaitUpdated {
        wait: BotWait,
    },
    MemoryChanged {
        bot_id: BotId,
        journal_id: Option<String>,
    },
    NeedsYouUpdated {
        bot_id: BotId,
        pending_count: usize,
    },
    FirstLookUpdated {
        snapshot: FirstLookSnapshot,
    },
    ManagedSessionUpdated {
        record: BotManagedSessionRecord,
    },
    RoomReplyStreaming {
        room_id: String,
        bot_id: BotId,
        sender_label: String,
        text: String,
    },
    RoomReplyCompleted {
        room_id: String,
        bot_id: BotId,
    },
    NoopTurn {
        bot_id: BotId,
        session_id: VibexSessionId,
        reason: String,
    },
    /// Bounded JSON event emitted by the host's Bot Live Co-Pilot session
    /// (never carries raw audio) for Remote v2 mobile/TUI status & approval sync.
    LiveCoPilotEvent {
        event: Box<crate::BotLiveCoPilotEvent>,
    },
    /// Tenant-scoped peer collaboration milestone/result emitted over
    /// `bot_events.v1` and filtered by `target_origin_instance_id` at the gateway.
    PeerCollaborationUpdated {
        event: Box<crate::PeerCollaborationUpdatedEvent>,
    },
    /// Same-owner Cloud Assistant account reachability or preference update.
    CloudAssistantAccountUpdated {
        account: Box<crate::CloudAssistantAccountView>,
    },
    /// Same-owner local Bot -> Cloud Assistant handoff status update.
    CloudAssistantHandoffUpdated {
        handoff: Box<crate::CloudAssistantHandoffRecord>,
    },
    /// Same-owner Cloud Assistant remote approval ticket update.
    CloudAssistantApprovalUpdated {
        ticket: Box<crate::CloudAssistantApprovalTicket>,
    },
    /// Unsolicited proactive message received from a connected Cloud Assistant.
    CloudAssistantProactiveMessage {
        bot_id: BotId,
        account_id: crate::CloudAssistantAccountId,
        session_id: VibexSessionId,
        preview: String,
    },
}

/// Request payload for sending a user message to a Bot conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendBotMessageRequest {
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::MessageAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_runtime: Option<SessionRuntimeSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_label: Option<String>,
}

/// Request payload for saving an explicit memory note on a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveBotMemoryRequest {
    pub bot_id: BotId,
    pub scope: BotMemoryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub note: String,
}

/// Request payload for forgetting a memory note on a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgetBotMemoryRequest {
    pub bot_id: BotId,
    pub scope: BotMemoryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub target: String,
}

/// Filter category for the full `Items` panel (`P2-T01`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotItemFilter {
    #[default]
    All,
    NeedsYou,
    InProgress,
    Waiting,
    Planned,
    Done,
    Canceled,
}

impl BotItemFilter {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::NeedsYou,
        Self::InProgress,
        Self::Waiting,
        Self::Planned,
        Self::Done,
        Self::Canceled,
    ];

    pub const fn matches(self, status: BotItemStatus) -> bool {
        match self {
            Self::All => true,
            Self::NeedsYou => matches!(status, BotItemStatus::NeedsYou),
            Self::InProgress => matches!(status, BotItemStatus::Working),
            Self::Waiting => matches!(status, BotItemStatus::Waiting),
            Self::Planned => matches!(status, BotItemStatus::Planned),
            Self::Done => matches!(status, BotItemStatus::Done),
            Self::Canceled => matches!(status, BotItemStatus::Canceled),
        }
    }
}

/// Smart local-timezone snooze option computed on the client and persisted as UTC (`P2-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSnoozePreset {
    pub key: String,
    pub label: String,
    pub until_ms: i64,
}

/// One entry in the 24-hour `Today` digest (`P2-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodayEntry {
    pub id: String,
    pub bot_id: BotId,
    pub bot_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<BotItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_number: Option<u64>,
    pub title: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    pub timestamp_ms: i64,
    pub is_blocker: bool,
}

/// Compact Forge item surfaced in the Bot `Today` digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodayForgeItem {
    pub repo: String,
    pub number: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// Real-time / cached Forge highlights surfaced inside `BotTodayDigest` (`forge.md` §7.2.5).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodayForgeHighlights {
    #[serde(default)]
    pub assigned_open_issues: Vec<BotTodayForgeItem>,
    #[serde(default)]
    pub prs_awaiting_review: Vec<BotTodayForgeItem>,
    #[serde(default)]
    pub prs_ready_to_merge: Vec<BotTodayForgeItem>,
    #[serde(default)]
    pub failing_ci_prs: Vec<BotTodayForgeItem>,
}

/// Dual-section 24-hour digest summarizing delivered outputs and human blockers (`P2-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodayDigest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    pub window_hours: u32,
    pub generated_at_ms: i64,
    pub delivered: Vec<BotTodayEntry>,
    pub blockers: Vec<BotTodayEntry>,
    #[serde(default)]
    pub forge_highlights: BotTodayForgeHighlights,
}

/// Trigger configuration stored inside `BotWait.trigger` for `watch_pr` waits (`P2-T04`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPrWatchTrigger {
    pub repo: String,
    pub pr_number: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    pub owner_login: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_id: Option<AgentDelegationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_bot_logins: Vec<String>,
    /// Head commit SHA of the most recent CI failure already handled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failed_head_sha: Option<String>,
    /// Forge CI run ID of the most recent CI failure already handled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failed_run_id: Option<u64>,
    /// Stable fallback fingerprint of the most recent CI failure already handled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failed_fingerprint: Option<String>,
    /// Absolute watch deadline (epoch ms) after which a still-pending watch times out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
}

/// Event signal delivered to a `watch_pr` wait (`P2-T04`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotPrWatchSignal {
    CiPassed,
    CiFailed { summary: String },
    MergeConflict { summary: String },
    ReviewComment { author_login: String, body: String },
    Merged,
    Closed,
    TimedOut,
}

/// Durable metadata describing a quota-induced Bot suspension (`P2-T06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotQuotaSuspension {
    pub bot_id: BotId,
    pub agent_id: String,
    pub reason: String,
    pub resume_at_ms: i64,
    pub wait_id: BotWaitId,
    #[serde(default)]
    pub suspended_worker_session_ids: Vec<VibexSessionId>,
}

/// Proposal produced by an overnight tool-free memory `Tidy-up` pass (`P2-T07`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTidyUpProposal {
    pub proposed_global_markdown: String,
    #[serde(default)]
    pub archived_lines: Vec<String>,
    #[serde(default)]
    pub recategorized_count: usize,
    #[serde(default)]
    pub note: Option<String>,
}

/// Outcome of validating and applying a memory `Tidy-up` pass (`P2-T07`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTidyUpOutcome {
    pub journal_id: String,
    pub summary: String,
    pub archived_count: usize,
    pub added_count: usize,
    pub recategorized_count: usize,
    pub final_line_count: usize,
    pub can_undo: bool,
}

/// Lifecycle state of an `Up next` proactive suggestion (`P2-T08`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotSuggestionStatus {
    Listed,
    Started,
    Dismissed,
}

/// Proactive read-only `Look around` suggestion (`P2-T08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotUpNextSuggestion {
    pub id: String,
    pub bot_id: BotId,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orphan_workspace_id: Option<WorkspaceId>,
    pub status: BotSuggestionStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Request for a zero-pollution `/btw` side question anchored on a Bot conversation (`P2-T09`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotBtwRequest {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_sequence: Option<u64>,
    pub question: String,
}

/// Response to a `/btw` side question, carrying the context summary for 1-click Fork (`P2-T09`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotBtwResponse {
    pub bot_id: BotId,
    pub session_id: VibexSessionId,
    pub question: String,
    pub answer: String,
    pub context_message_count: usize,
    pub created_at_ms: i64,
}

/// Subtle ghost suggestion shown in an empty Bot composer (`P2-T09`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSuggestedReply {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

/// Manifest embedded inside a portable `.vibex-bot.tar.gz` migration bundle (`P2-T10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotBundleManifest {
    pub format_version: u32,
    pub exported_at_ms: i64,
    pub name: String,
    pub slug: String,
    pub description: String,
    #[serde(default)]
    pub template_id: Option<BotTemplateId>,
    pub avatar: BotAvatar,
    pub reply_style: BotReplyStyle,
    pub autonomy_preset: BotAutonomyPreset,
    pub memory_config: BotMemoryConfig,
    pub look_around: BotLookAroundConfig,
    pub includes_memory: bool,
    pub soul_sha256: String,
}

/// Result of exporting a Bot migration bundle (`P2-T10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExportBundleResult {
    pub file_name: String,
    pub manifest: BotBundleManifest,
    pub archive_base64: String,
    pub redacted_secret_count: usize,
}

/// Explicit message semantic for Bot-to-Bot collaboration (`P3-T01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotPeerMessageKind {
    /// Transfer or delegate ownership of a task to another Manager Bot.
    Handoff,
    /// Read-only consultation that forbids external side effects or mutations.
    Consult,
    /// Summary/status write only — never wakes the receiving Bot.
    Status,
}

/// Request for structured Bot-to-Bot collaboration (`P3-T01` + Phase 2 cross-instance).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPeerCollaborationRequest {
    pub from_bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_session_id: Option<VibexSessionId>,
    pub to_bot_id: BotId,
    pub kind: BotPeerMessageKind,
    pub title: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<BotItemId>,
    #[serde(default = "default_true")]
    pub prefer_steer: bool,
    /// Optional origin instance ID for cross-instance collaboration (overwritten
    /// by the receiving gateway using authenticated peer identity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_instance_id: Option<crate::PeerInstanceId>,
    /// Optional destination instance ID when targeting a Bot on another Vibex
    /// runtime (`vibex://@<instance_id>/bot/<bot_id>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_instance_id: Option<crate::PeerInstanceId>,
    /// Trace, hop-limit, dedup, and authority envelope for cross-instance hops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope: Option<crate::PeerCollaborationEnvelope>,
}

/// Outcome of a structured Bot-to-Bot collaboration dispatch (`P3-T01`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPeerCollaborationOutcome {
    pub kind: BotPeerMessageKind,
    pub woke_target: bool,
    pub steered_existing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_id: Option<AgentDelegationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<BotItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<crate::PeerCollaborationPhase>,
    pub note: String,
}

/// Reason why the dual anti-loop stall breaker terminated an autonomous run (`P3-T01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotStallReason {
    /// 2 consecutive continuations without any productive tool call.
    ZeroToolContinuations,
    /// 3 consecutive turns producing the exact same error signature.
    RepeatedIdenticalError,
}

/// Controls which room members wake on unaddressed user messages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRoomReplyMode {
    /// Smart default: honors explicit `@mentions` / `@everyone`, natural-language
    /// all-member prompts, and falls back to the last addressed or lead Bot.
    #[default]
    DefaultBot,
    /// Unaddressed messages wake all active members (capped by broadcast budget);
    /// Bots without something relevant to add stay silent with `[[QUIET]]`.
    All,
    /// Only explicit `@Bot` or `@everyone` mentions wake members; unaddressed
    /// messages stay quiet without waking any Bot.
    MentionsOnly,
}

/// Multi-Bot collaboration room layered over an optional `SessionGroup` (`P3-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomRecord {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<SessionGroupId>,
    pub title: String,
    pub member_bot_ids: Vec<BotId>,
    /// Optional instance-qualified member list for Host-Anchored federated
    /// rooms. When empty, falls back to local members in `member_bot_ids`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_refs: Vec<crate::QualifiedBotRef>,
    pub lead_bot_id: BotId,
    #[serde(default)]
    pub reply_mode: BotRoomReplyMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_addressed_bot_id: Option<BotId>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl BotRoomRecord {
    /// Returns the effective member references, falling back to local refs
    /// synthesized from `member_bot_ids` for legacy single-instance rooms.
    pub fn effective_member_refs(&self) -> Vec<crate::QualifiedBotRef> {
        if !self.member_refs.is_empty() {
            return self.member_refs.clone();
        }
        self.member_bot_ids
            .iter()
            .cloned()
            .map(crate::QualifiedBotRef::local)
            .collect()
    }

    /// Returns `true` when at least one member belongs to a remote peer instance.
    pub fn has_remote_members(&self) -> bool {
        self.member_refs.iter().any(|m| m.is_remote())
    }
}

/// Request to create a multi-Bot collaboration room (`P3-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBotRoomRequest {
    pub title: String,
    pub member_bot_ids: Vec<BotId>,
    /// Optional instance-qualified members (local and/or remote peer Bots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_refs: Option<Vec<crate::QualifiedBotRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<SessionGroupId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_mode: Option<BotRoomReplyMode>,
}

/// Result of routing a message inside a `BotRoom` (`P3-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomRouteOutcome {
    pub room_id: String,
    pub target_bot_ids: Vec<BotId>,
    #[serde(default)]
    pub deduped_bot_ids: Vec<BotId>,
    /// Instance-qualified targets dispatched for this room message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_member_refs: Vec<crate::QualifiedBotRef>,
    /// Remote peer members that were offline or unreachable during routing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreachable_members: Vec<crate::QualifiedBotRef>,
    pub used_sticky_routing: bool,
    pub used_everyone_funnel: bool,
    pub reason: String,
}

/// Request to update a multi-Bot room's title, members, lead Bot, or reply mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateBotRoomRequest {
    pub room_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_bot_ids: Option<Vec<BotId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_refs: Option<Vec<crate::QualifiedBotRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_mode: Option<BotRoomReplyMode>,
}

/// Author role for a message stored in a multi-Bot room conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRoomSenderKind {
    User,
    Bot,
    System,
}

/// One persisted message inside a multi-Bot collaboration room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRoomMessage {
    pub id: String,
    pub room_id: String,
    pub sender_kind: BotRoomSenderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_bot_id: Option<BotId>,
    /// Non-`None` when this reply was authored by a remote peer Bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_instance_id: Option<crate::PeerInstanceId>,
    pub sender_label: String,
    pub text: String,
    #[serde(default)]
    pub routed_bot_ids: Vec<BotId>,
    pub created_at_ms: i64,
}

/// Request to create a recurring or one-shot Bot Routine backed by `ScheduledTask`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBotRoutineRequest {
    pub bot_id: BotId,
    pub title: String,
    pub prompt: String,
    pub schedule: crate::ScheduledTaskSchedule,
    #[serde(default)]
    pub mode: crate::ScheduledTaskBotRoutineMode,
    #[serde(default)]
    pub precheck: crate::ScheduledTaskPrecheckKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_session_id: Option<VibexSessionId>,
}

/// Correlation prefix used for structured inline Bot timeline events stored as
/// `SystemNotice` timeline items.
pub const BOT_TIMELINE_EVENT_CORRELATION_PREFIX: &str = "vibex:bot_event:";

/// Kind of structured inline Bot timeline notice rendered in Bot conversations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotTimelineEventKind {
    CreatedBot,
    MessagedBot,
    MessageFromBot,
    CreatedRoutine,
    RunningRoutine,
    UpdatedAvatar,
    ContextReset,
    PeerCollaborationCard,
    CloudAssistantHandoffCard,
}

/// Structured JSON payload carried by `SystemNoticePayload.message` when the
/// timeline item's correlation starts with `BOT_TIMELINE_EVENT_CORRELATION_PREFIX`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTimelineEventPayload {
    pub kind: BotTimelineEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<crate::ScheduledTaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<BotAvatar>,
}

impl BotTimelineEventPayload {
    pub fn try_parse_from_notice(correlation: Option<&str>, message: &str) -> Option<Self> {
        let corr = correlation?;
        if !corr.starts_with(BOT_TIMELINE_EVENT_CORRELATION_PREFIX) {
            return None;
        }
        serde_json::from_str(message).ok()
    }
}

/// Opt-in configuration for cross-session `DREAM` memory distillation (`P3-T02`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotDreamConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_dream_min_sessions")]
    pub min_sessions: usize,
    #[serde(default = "default_dream_max_sessions")]
    pub max_sessions: usize,
    #[serde(default = "default_dream_min_confidence")]
    pub min_confidence: f32,
}

fn default_dream_min_sessions() -> usize {
    2
}

fn default_dream_max_sessions() -> usize {
    20
}

fn default_dream_min_confidence() -> f32 {
    0.70
}

impl Default for BotDreamConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            min_sessions: default_dream_min_sessions(),
            max_sessions: default_dream_max_sessions(),
            min_confidence: default_dream_min_confidence(),
        }
    }
}

/// One distilled cross-session memory candidate with verbatim evidence (`P3-T02`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotDreamCandidate {
    pub id: String,
    pub fact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub confidence: f32,
    pub evidence_excerpt: String,
    #[serde(default)]
    pub source_session_ids: Vec<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces_hint: Option<String>,
}

/// Summary report returned by a cross-session `DREAM` memory distillation pass (`P3-T02`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotDreamReport {
    pub bot_id: BotId,
    pub scanned_session_count: usize,
    pub excluded_non_human_count: usize,
    #[serde(default)]
    pub candidates: Vec<BotDreamCandidate>,
    pub applied_count: usize,
    pub generated_at_ms: i64,
}

/// Typed Bot RPC action transported over the shared remote gateway envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", content = "payload", rename_all = "snake_case")]
pub enum RemoteBotAction {
    ListBots {
        #[serde(default)]
        include_archived: bool,
    },
    GetBot {
        bot_id: BotId,
    },
    CreateBot(Box<CreateBotRequest>),
    UpdateBot {
        bot_id: BotId,
        request: Box<UpdateBotRequest>,
    },
    DeleteBot {
        bot_id: BotId,
    },
    PauseBot {
        bot_id: BotId,
    },
    ResumeBot {
        bot_id: BotId,
    },
    PauseAllBots,
    ResumeAllBots,
    StartFreshHomeChat {
        bot_id: BotId,
    },
    SwitchHomeSession {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    CreateDirectTopic {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    PrepareStandbyTopic {
        bot_id: BotId,
    },
    RenameDirectTopic {
        bot_id: BotId,
        session_id: VibexSessionId,
        title: String,
    },
    ArchiveDirectTopic {
        bot_id: BotId,
        session_id: VibexSessionId,
        archived: bool,
    },
    DeleteDirectTopic {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    ForkBtwToTopic {
        bot_id: BotId,
        source_session_id: VibexSessionId,
        question: String,
        answer: String,
    },
    RequestDirectContextReset {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    CancelDirectContextReset {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    ListBotSessions {
        bot_id: BotId,
    },
    ListHomeSessions {
        bot_id: BotId,
    },
    SendBotMessage(Box<SendBotMessageRequest>),
    GetBotStatus {
        bot_id: BotId,
    },
    ListBotStatuses,
    ListNeedsYou {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
    },
    MarkInboxState {
        bot_id: BotId,
        item_key: String,
        state: BotInboxMarkState,
    },
    MemorySnapshot {
        bot_id: BotId,
    },
    SaveMemory(SaveBotMemoryRequest),
    ForgetMemory(ForgetBotMemoryRequest),
    UndoMemory {
        bot_id: BotId,
        entry_id: String,
    },
    ResolveSoulDrift {
        bot_id: BotId,
        resolution: BotSoulDriftResolution,
    },
    ListItems {
        bot_id: BotId,
        #[serde(default)]
        include_closed: bool,
    },
    UpdateItemStatus {
        item_id: BotItemId,
        status: BotItemStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    SnoozeItem {
        item_id: BotItemId,
        until_ms: i64,
    },
    DismissItem {
        item_id: BotItemId,
    },
    AcceptOffer {
        bot_id: BotId,
        offer_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant_project_id: Option<ProjectId>,
    },
    DismissOffer {
        bot_id: BotId,
        offer_key: String,
    },
    ListWaits {
        bot_id: BotId,
    },
    CancelWait {
        wait_id: BotWaitId,
    },
    HandOverWorkspace(Box<HandOverWorkspaceRequest>),
    HandOverSession(Box<HandOverSessionRequest>),
    ReleaseManagedSession {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    ResumeManagedSession {
        bot_id: BotId,
        session_id: VibexSessionId,
    },
    ListManagedSessions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        #[serde(default)]
        include_released: bool,
    },
    GetTodayDigest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_hours: Option<u32>,
    },
    RunTidyUp {
        bot_id: BotId,
        proposal: BotTidyUpProposal,
    },
    ListSuggestions {
        bot_id: BotId,
    },
    UpdateSuggestion {
        bot_id: BotId,
        suggestion_id: String,
        status: BotSuggestionStatus,
    },
    AskBtw(BotBtwRequest),
    ExportBundle {
        bot_id: BotId,
        #[serde(default = "default_true")]
        include_memory: bool,
    },
    ImportBundle {
        archive_base64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name_override: Option<String>,
    },
    CollaborateBetweenBots(BotPeerCollaborationRequest),
    CreateBotRoom(CreateBotRoomRequest),
    UpdateBotRoom(UpdateBotRoomRequest),
    DeleteBotRoom {
        room_id: String,
    },
    ListBotRooms,
    ListBotRoomMessages {
        room_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },
    RouteBotRoomMessage {
        room_id: String,
        sender_label: String,
        text: String,
        #[serde(default)]
        peer_requested_bot_ids: Vec<BotId>,
    },
    ListBotRoutines {
        bot_id: BotId,
    },
    CreateBotRoutine(CreateBotRoutineRequest),
    SetBotRoutinePaused {
        task_id: crate::ScheduledTaskId,
        paused: bool,
    },
    DeleteBotRoutine {
        task_id: crate::ScheduledTaskId,
    },
    RunDreamDistillation {
        bot_id: BotId,
        #[serde(default)]
        apply_immediately: bool,
    },
    ListPeerInstances,
    UpsertPeerInstance(crate::UpsertPeerInstanceRequest),
    RemovePeerInstance {
        instance_id: String,
    },
    ListRemoteGrants {
        bot_id: BotId,
    },
    SetRemoteGrant(crate::SetBotRemoteGrantRequest),
    RemoveRemoteGrant {
        grant_id: String,
    },
    ListRemoteDelegations {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        #[serde(default)]
        include_terminal: bool,
    },
    ResolveRemoteApproval {
        local_approval_id: String,
        response: crate::PermissionResponseKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    ReadRemoteDelegationTimeline {
        delegation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after_sequence: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Lists non-archived local Bots as safe public summaries for peer discovery.
    ListDiscoverablePeerBots,
    /// Receives a cross-instance Bot-to-Bot collaboration message (`Consult`,
    /// `Handoff`, or `Status`) from a paired peer runtime.
    ReceivePeerCollaboration {
        request: Box<BotPeerCollaborationRequest>,
        envelope: crate::PeerCollaborationEnvelope,
    },
    /// Receives an asynchronous completion callback for a previously dispatched
    /// cross-instance Bot collaboration (`Handoff` / long `Consult`).
    ReceivePeerCollaborationResult {
        trace_id: String,
        idempotency_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_instance_id: Option<crate::PeerInstanceId>,
        from_bot_id: BotId,
        to_bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_session_id: Option<VibexSessionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        callback_session_ref: Option<String>,
        status: String,
        summary: String,
    },
    /// Executes one room turn for a local Bot participating in a Host-Anchored
    /// federated room hosted on another Vibex instance.
    ExecuteRemoteRoomTurn {
        room_id: String,
        host_instance_id: crate::PeerInstanceId,
        room_title: String,
        target_bot_id: BotId,
        turn_id: String,
        sender_label: String,
        trigger_message_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        recent_messages: Vec<BotRoomMessage>,
        #[serde(default)]
        allow_quiet: bool,
        envelope: crate::PeerCollaborationEnvelope,
    },
    /// Lists discoverable Bots exposed by a connected peer instance (host-proxied client RPC).
    ListRemoteDiscoverablePeerBots {
        instance_id: crate::PeerInstanceId,
    },
    /// Lists workspaces exposed by a connected peer instance for per-project grant UI.
    ListPeerWorkspaces {
        instance_id: crate::PeerInstanceId,
    },
    /// Queries the status/result of a previously received cross-instance collaboration
    /// by `trace_id` / `idempotency_key` so an orchestrator can reconcile after reconnect.
    GetPeerCollaborationStatus {
        trace_id: String,
        idempotency_key: String,
    },
    /// Updates a local Bot's 4-tier colleague peer link preset (local owner RPC only).
    SetBotPeerLinkPreset {
        bot_id: BotId,
        preset: crate::BotPeerLinkPreset,
    },
    /// Lists per-colleague peer link overrides for a local Bot (local owner RPC only).
    ListBotPeerLinkOverrides {
        bot_id: BotId,
    },
    /// Creates or updates a per-colleague peer link override (local owner RPC only).
    UpsertBotPeerLinkOverride(crate::UpsertBotPeerLinkOverrideRequest),
    /// Removes a per-colleague peer link override (local owner RPC only).
    RemoveBotPeerLinkOverride {
        bot_id: BotId,
        instance_id: crate::PeerInstanceId,
    },
    /// Lists durable inbound peer collaboration records for a local Bot (local owner RPC only).
    ListPeerInboundCollaborations {
        bot_id: BotId,
        #[serde(default)]
        include_terminal: bool,
    },
    /// Resolves a pending inbound peer collaboration card from owner's `Needs you`
    /// (`SendReply`, `KeepInternalOnly`, `ApproveConsensus`, `ClaimHandoff`, or `Decline`;
    /// local owner RPC only).
    ResolvePeerInboundCollaboration {
        collaboration_id: String,
        action: crate::ResolvePeerInboundAction,
    },
    /// Cancels an active outbound peer collaboration ticket initiated by this runtime
    /// (local owner RPC only).
    CancelPeerCollaboration {
        delegation_id: String,
    },
    /// Delivers the next bounded turn (or consensus proposal) inside an active
    /// multi-turn peer negotiation (`PeerBotCollaborate` federation RPC).
    SendPeerNegotiationTurn {
        trace_id: String,
        idempotency_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_instance_id: Option<crate::PeerInstanceId>,
        from_bot_id: BotId,
        to_bot_id: BotId,
        round_index: u8,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        consensus_proposal: Option<crate::PeerConsensusProposal>,
    },
    /// Approves or declines a converged consensus proposal on an initiator-side
    /// peer collaboration ticket (local owner RPC only).
    ApproveOutboundPeerConsensus {
        delegation_id: String,
        approved: bool,
    },
    /// Promotes an active or settled peer collaboration into a Host-Anchored
    /// cross-colleague `BotRoom` seeded with prior summary and checklist items
    /// (local owner RPC only).
    PromotePeerCollaborationToRoom {
        delegation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// Lists host-anchored shared checklist items for a `BotRoom` (local owner RPC only).
    ListBotRoomSharedItems {
        room_id: String,
    },
    /// Creates or updates a host-anchored shared checklist item for a `BotRoom`
    /// (local owner RPC only).
    UpsertBotRoomSharedItem(crate::UpsertBotRoomSharedItemRequest),
    /// Deletes a host-anchored shared checklist item from a `BotRoom` (local owner RPC only).
    DeleteBotRoomSharedItem {
        room_id: String,
        item_id: String,
    },
    /// Probes the host's conservative Live Co-Pilot capabilities.
    LiveCoPilotProbeCapabilities,
    /// Reads the currently active host-wide Live Co-Pilot session snapshot (if any).
    LiveCoPilotGetSnapshot,
    /// Starts a Live Co-Pilot session on the host authority.
    LiveCoPilotStart(Box<crate::StartBotLiveCoPilotRequest>),
    /// Stops the active Live Co-Pilot session and archives its bounded summary.
    LiveCoPilotStop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Sends an owner text utterance to the active Live Co-Pilot session.
    LiveCoPilotSendText {
        text: String,
    },
    /// Changes the collaborative execution mode (`Guide` / `CoOp` / `Demonstrate`).
    LiveCoPilotSetMode {
        mode: crate::BotLiveCoPilotMode,
    },
    /// Updates the outbound screen capture scope (`ActiveWindow` / `Display` / `VirtualDesktop`).
    LiveCoPilotSetCaptureScope {
        capture_scope: crate::BotLiveCaptureScope,
    },
    /// Mutes or unmutes the host microphone stream.
    LiveCoPilotSetMuted {
        muted: bool,
    },
    /// Pauses the active Live Co-Pilot session.
    LiveCoPilotPause,
    /// Resumes a paused or hard-stopped Live Co-Pilot session (owner-only).
    LiveCoPilotResume,
    /// Triggers an immediate emergency hard stop on the host authority.
    LiveCoPilotHardStop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Resolves a pending single-use Target-Anchored confirmation request.
    LiveCoPilotResolveConfirm {
        request_id: String,
        approved: bool,
        source: crate::BotLiveConfirmSource,
    },
    /// Pauses or resumes the active Target-Anchored confirmation TTL clock on hover.
    LiveCoPilotSetConfirmHover {
        hovered: bool,
    },
    /// Forwards a human tap/click coordinate from a preview surface to Live Co-Pilot.
    LiveCoPilotIngestPointerClick {
        x: f64,
        y: f64,
    },
    /// Forwards a human circled desktop region from a preview surface to Live Co-Pilot.
    LiveCoPilotIngestCircleRegion {
        rect: crate::ComputerRect,
    },
    /// Replays non-redacted steps from the active `Demonstrate` recording.
    LiveCoPilotReplayDemo,
    /// Persists the active `Demonstrate` recording into Bot memory with an Undo journal.
    LiveCoPilotSaveDemo {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        topic: Option<String>,
    },
    /// Clears recorded steps in the active `Demonstrate` session.
    LiveCoPilotClearDemo,
    /// Lists files inside a Bot's workspace directory on the authority host.
    ListBotWorkspaceFiles {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        relative_dir: Option<String>,
    },
    /// Reads a bounded text file inside a Bot's workspace directory on the authority host.
    ReadBotWorkspaceFile {
        bot_id: BotId,
        relative_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
    /// Reads a Bot's managed document (`MEMORY.md`, `SOUL.md`, or topic doc) on the authority host.
    ReadBotDoc {
        bot_id: BotId,
        target: BotDocKind,
    },
    /// Writes a Bot's managed document with authority-side secret scrubbing.
    WriteBotDoc {
        bot_id: BotId,
        target: BotDocKind,
        content: String,
    },
    /// Immediately triggers a Bot routine on the authority host.
    RunBotRoutineNow {
        bot_id: BotId,
        task_id: crate::ScheduledTaskId,
    },
    /// Lists direct human-to-peer-Bot chat turns for `(instance_id, remote_bot_id)`.
    ListPeerDirectMessages {
        instance_id: String,
        remote_bot_id: BotId,
    },
    /// Sends a direct human question to a linked remote Bot without routing
    /// through a local Bot.
    SendPeerDirectMessage(crate::SendPeerDirectChatRequest),
    /// Clears local direct human-to-peer-Bot chat history for one remote Bot.
    ClearPeerDirectMessages {
        instance_id: String,
        remote_bot_id: BotId,
    },
    /// Lists active inbound `PeerBotOnly` grants paired with this runtime.
    ListInboundPeerLinks,
    /// Pushes a one-time `PeerBotOnly` reciprocal invite link to an already
    /// paired peer so both sides establish bidirectional Bot Link visibility.
    PushReciprocalPeerLink {
        instance_id: String,
        pairing_link: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender_display_name: Option<String>,
        #[serde(default)]
        default_preset: crate::BotPeerLinkPreset,
    },
    /// Receives a one-time `PeerBotOnly` reciprocal pairing link over an
    /// authenticated peer channel so this runtime can connect back as a
    /// `RestrictedPeer`.
    RegisterReciprocalPeerLink {
        pairing_link: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender_display_name: Option<String>,
        #[serde(default)]
        default_preset: crate::BotPeerLinkPreset,
    },
    /// Lists available Cloud Assistant connectors (built-in official connectors).
    ListCloudAssistantConnectors,
    /// Lists connected Cloud Assistant accounts (metadata only, never secrets).
    ListCloudAssistantAccounts,
    /// Connects a Cloud Assistant account (verifies credentials and creates/refreshes its Bot).
    ConnectCloudAssistant(Box<crate::CloudAssistantConnectRequest>),
    /// Refreshes credentials for an existing Cloud Assistant account.
    ReconnectCloudAssistant(Box<crate::CloudAssistantReconnectRequest>),
    /// Disconnects a Cloud Assistant account locally (never deletes remote history).
    DisconnectCloudAssistant {
        account_id: crate::CloudAssistantAccountId,
    },
    /// Updates display name, accent color, pause, or proactive delivery settings.
    UpdateCloudAssistantAccount(Box<crate::CloudAssistantAccountUpdateRequest>),
    /// Lists remote conversations for a connected Cloud Assistant account.
    ListCloudAssistantConversations {
        account_id: crate::CloudAssistantAccountId,
    },
    /// Opens an existing remote conversation (or creates one when supported) as a local mirror session.
    OpenCloudAssistantConversation(Box<crate::CloudAssistantOpenConversationRequest>),
    /// Triggers an immediate sync/retry for a connected Cloud Assistant account.
    RetryCloudAssistantSync {
        account_id: crate::CloudAssistantAccountId,
    },
    /// Cancels an active turn on a mirrored Cloud Assistant session when supported.
    CancelCloudAssistantTurn {
        account_id: crate::CloudAssistantAccountId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<VibexSessionId>,
    },
    /// Lists durable local Bot -> Cloud Assistant handoff tickets.
    ListCloudAssistantHandoffs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        #[serde(default)]
        active_only: bool,
    },
    /// Resolves a pending remote Cloud Assistant approval ticket from `Needs you`.
    ResolveCloudAssistantApproval(Box<crate::CloudAssistantResolveApprovalRequest>),
    /// Confirms, edits-and-sends, or declines an outbound `AwaitingConsent` cloud handoff.
    ResolveCloudAssistantHandoffConsent(Box<crate::CloudAssistantResolveHandoffConsentRequest>),
    /// Cancels an active outbound Cloud Assistant handoff ticket.
    CancelCloudAssistantHandoff {
        handoff_id: String,
    },
    /// Lists per-(local_bot, cloud_account) outbound delegation grants.
    ListCloudAssistantHandoffGrants {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_account_id: Option<crate::CloudAssistantAccountId>,
    },
    /// Updates or revokes a per-(local_bot, cloud_account) outbound delegation grant.
    UpdateCloudAssistantHandoffGrant(Box<crate::CloudAssistantHandoffGrantRequest>),
}

impl RemoteBotAction {
    pub const fn is_mutation(&self) -> bool {
        !matches!(
            self,
            Self::ListBots { .. }
                | Self::GetBot { .. }
                | Self::ListBotSessions { .. }
                | Self::ListHomeSessions { .. }
                | Self::ListManagedSessions { .. }
                | Self::GetBotStatus { .. }
                | Self::ListBotStatuses
                | Self::ListNeedsYou { .. }
                | Self::MemorySnapshot { .. }
                | Self::ListItems { .. }
                | Self::ListWaits { .. }
                | Self::GetTodayDigest { .. }
                | Self::ListSuggestions { .. }
                | Self::AskBtw(_)
                | Self::ExportBundle { .. }
                | Self::ListBotRooms
                | Self::ListBotRoomMessages { .. }
                | Self::ListBotRoutines { .. }
                | Self::ListPeerInstances
                | Self::ListRemoteDiscoverablePeerBots { .. }
                | Self::ListPeerWorkspaces { .. }
                | Self::ListRemoteGrants { .. }
                | Self::ListRemoteDelegations { .. }
                | Self::ReadRemoteDelegationTimeline { .. }
                | Self::ListDiscoverablePeerBots
                | Self::GetPeerCollaborationStatus { .. }
                | Self::ListBotPeerLinkOverrides { .. }
                | Self::ListPeerInboundCollaborations { .. }
                | Self::ListBotRoomSharedItems { .. }
                | Self::LiveCoPilotProbeCapabilities
                | Self::LiveCoPilotGetSnapshot
                | Self::ListBotWorkspaceFiles { .. }
                | Self::ReadBotWorkspaceFile { .. }
                | Self::ReadBotDoc { .. }
                | Self::ListCloudAssistantConnectors
                | Self::ListCloudAssistantAccounts
                | Self::ListCloudAssistantConversations { .. }
                | Self::ListCloudAssistantHandoffs { .. }
                | Self::ListCloudAssistantHandoffGrants { .. }
                | Self::RunDreamDistillation {
                    apply_immediately: false,
                    ..
                }
        )
    }

    /// Whether this Bot action is a pure, non-secret read query that may be
    /// safely cancelled on timeout/disconnect, aggregated in read audit logs,
    /// and compressed on the Remote v2 wire (`frame_deflate_v1`).
    ///
    /// Excludes LLM-invoking helpers (`AskBtw`, `RunDreamDistillation`),
    /// archive exports (`ExportBundle`), and peer endpoint listings
    /// (`ListPeerInstances`) in addition to all mutating actions.
    pub const fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::ListBots { .. }
                | Self::GetBot { .. }
                | Self::ListBotSessions { .. }
                | Self::ListHomeSessions { .. }
                | Self::ListManagedSessions { .. }
                | Self::GetBotStatus { .. }
                | Self::ListBotStatuses
                | Self::ListNeedsYou { .. }
                | Self::MemorySnapshot { .. }
                | Self::ListItems { .. }
                | Self::ListWaits { .. }
                | Self::GetTodayDigest { .. }
                | Self::ListSuggestions { .. }
                | Self::ListBotRooms
                | Self::ListBotRoomMessages { .. }
                | Self::ListBotRoutines { .. }
                | Self::ListRemoteDiscoverablePeerBots { .. }
                | Self::ListPeerWorkspaces { .. }
                | Self::ListRemoteGrants { .. }
                | Self::ListRemoteDelegations { .. }
                | Self::ReadRemoteDelegationTimeline { .. }
                | Self::ListDiscoverablePeerBots
                | Self::GetPeerCollaborationStatus { .. }
                | Self::ListBotPeerLinkOverrides { .. }
                | Self::ListPeerInboundCollaborations { .. }
                | Self::ListBotRoomSharedItems { .. }
                | Self::LiveCoPilotProbeCapabilities
                | Self::LiveCoPilotGetSnapshot
                | Self::ListBotWorkspaceFiles { .. }
                | Self::ReadBotWorkspaceFile { .. }
                | Self::ReadBotDoc { .. }
                | Self::ListPeerDirectMessages { .. }
                | Self::ListInboundPeerLinks
                | Self::ListCloudAssistantConnectors
                | Self::ListCloudAssistantAccounts
                | Self::ListCloudAssistantConversations { .. }
                | Self::ListCloudAssistantHandoffs { .. }
                | Self::ListCloudAssistantHandoffGrants { .. }
        )
    }

    /// Returns `true` for Phase 2 peer-federation RPC actions routed through
    /// `RemoteActionClass::PeerBotCollaborate`.
    pub const fn is_peer_federation_action(&self) -> bool {
        matches!(
            self,
            Self::ListDiscoverablePeerBots
                | Self::ReceivePeerCollaboration { .. }
                | Self::ReceivePeerCollaborationResult { .. }
                | Self::SendPeerNegotiationTurn { .. }
                | Self::ExecuteRemoteRoomTurn { .. }
                | Self::GetPeerCollaborationStatus { .. }
                | Self::RegisterReciprocalPeerLink { .. }
        )
    }
}

/// One entry inside a Bot's workspace directory on the authority host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWorkspaceFileEntry {
    pub name: String,
    pub path: String,
    pub relative_path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

/// Document target inside a Bot's managed home/memory layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotDocKind {
    GlobalMemory,
    Soul,
    Topic { slug: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotDocReadResponse {
    pub content: String,
    pub exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotDocWriteResponse {
    pub content: String,
    pub redacted_count: usize,
}

/// Authenticated remote RPC envelope for all Bot operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBotRpcRequest {
    pub auth: crate::RemoteAuthProof,
    pub request: RemoteBotAction,
}

fn default_bot_safety() -> AgentSessionSafety {
    AgentSessionSafety::workspace_write_ask_on_risk()
}

/// Returns `true` when `path` is strictly `<vibex_home>/bots/<slug>/home`.
pub fn is_bot_home_dir_under(path: &std::path::Path, vibex_home: &std::path::Path) -> bool {
    let bots_root = vibex_home.join("bots");
    let Ok(relative) = path.strip_prefix(&bots_root) else {
        return false;
    };
    let mut parts = relative.components();
    let Some(std::path::Component::Normal(slug)) = parts.next() else {
        return false;
    };
    let Some(std::path::Component::Normal(leaf)) = parts.next() else {
        return false;
    };
    parts.next().is_none() && !slug.is_empty() && leaf == "home"
}

/// Returns `true` when `raw_path` points to a Bot's isolated home directory
/// (`<vibex-home>/bots/<slug>/home`).
///
/// Checks exact containment under `vibex_home` when provided (covering custom
/// or test homes), and also recognizes standard `.vibex[/<channel>]/bots/<slug>/home`
/// layouts across Unix and Windows paths so remote runtimes and pre-sync UI
/// states reliably hide Bot home projects without relying on Bot metadata.
pub fn is_bot_home_root_path(raw_path: &str, vibex_home: Option<&std::path::Path>) -> bool {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(home) = vibex_home
        && is_bot_home_dir_under(std::path::Path::new(trimmed), home)
    {
        return true;
    }
    let segments: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    let len = segments.len();
    if len >= 4
        && segments[len - 1] == "home"
        && !segments[len - 2].is_empty()
        && segments[len - 2] != ".."
        && segments[len - 3] == "bots"
        && segments[len - 4].eq_ignore_ascii_case(".vibex")
    {
        return true;
    }
    if len >= 5
        && segments[len - 1] == "home"
        && !segments[len - 2].is_empty()
        && segments[len - 2] != ".."
        && segments[len - 3] == "bots"
        && !segments[len - 4].is_empty()
        && segments[len - 4] != ".."
        && segments[len - 5].eq_ignore_ascii_case(".vibex")
    {
        return true;
    }
    false
}

/// Strips a legacy trailing `" Home"` suffix (case-insensitive) from a Bot
/// session title when the preceding name is non-empty.
pub fn strip_legacy_bot_home_suffix(title: &str) -> Option<&str> {
    let trimmed = title.trim();
    if trimmed.len() <= 5 {
        return None;
    }
    let split_at = trimmed.len() - 5;
    if !trimmed.is_char_boundary(split_at) {
        return None;
    }
    let (prefix, suffix) = trimmed.split_at(split_at);
    if suffix.eq_ignore_ascii_case(" home") {
        let cleaned = prefix.trim();
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    None
}

/// Returns `true` when `title` is empty or matches a default/legacy placeholder
/// title for `bot_name`'s direct Home or Topic session (including `"{bot_name}"`,
/// legacy `"{bot_name} Home"`, `"{bot_name} Topic"`, `"Home"`, or `"Topic"`).
pub fn is_default_bot_home_title(title: &str, bot_name: &str) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return true;
    }
    let bot_trimmed = bot_name.trim();
    if !bot_trimmed.is_empty() {
        let expected_home = format!("{bot_trimmed} Home");
        let expected_topic = format!("{bot_trimmed} Topic");
        if trimmed.eq_ignore_ascii_case(bot_trimmed)
            || trimmed.eq_ignore_ascii_case(&expected_home)
            || trimmed.eq_ignore_ascii_case(&expected_topic)
        {
            return true;
        }
    }
    trimmed.eq_ignore_ascii_case("home") || trimmed.eq_ignore_ascii_case("topic")
}

/// Resolves a clean user-facing display title for a Bot session across general
/// Vibex surfaces (tray panel, search, usage, notifications, TUI, mobile).
///
/// Never exposes the legacy `"{bot_name} Home"` suffix: a Bot's Home session
/// (or any session still carrying a default Home/Topic placeholder) resolves
/// cleanly to the Bot's live name, while user-named sub-topics preserve their
/// custom title.
pub fn resolve_bot_session_display_title(raw_title: &str, bot_name: &str, is_home: bool) -> String {
    let trimmed = raw_title.trim();
    let bot_trimmed = bot_name.trim();

    if is_home {
        if !bot_trimmed.is_empty()
            && (is_default_bot_home_title(trimmed, bot_trimmed)
                || strip_legacy_bot_home_suffix(trimmed).is_some()
                || is_internal_provenance_envelope_text(trimmed))
        {
            return bot_trimmed.to_string();
        }
        if let Some(stripped) = strip_legacy_bot_home_suffix(trimmed) {
            return stripped.to_string();
        }
        if !trimmed.is_empty() && !is_internal_provenance_envelope_text(trimmed) {
            return trimmed.to_string();
        }
        return bot_trimmed.to_string();
    }

    if !bot_trimmed.is_empty()
        && (is_default_bot_home_title(trimmed, bot_trimmed)
            || is_internal_provenance_envelope_text(trimmed))
    {
        return bot_trimmed.to_string();
    }
    if let Some(stripped) = strip_legacy_bot_home_suffix(trimmed) {
        return stripped.to_string();
    }
    if !trimmed.is_empty() && !is_internal_provenance_envelope_text(trimmed) {
        return trimmed.to_string();
    }
    bot_trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_record_serde_round_trip() {
        let record = BotRecord {
            id: BotId::new(),
            slug: "engineering-partner".to_string(),
            name: "Engineering Partner".to_string(),
            description: "Handles multi-repo worktree delegation".to_string(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: Some(BotTemplateId::EngineeringPartner),
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::Concise,
            soul: "# Soul\nStay calm and verify facts.".to_string(),
            soul_sha256: "abc123".to_string(),
            paused: false,
            first_look_completed: false,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::Cautious,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::DelegateCodeWork,
            allowed_project_ids: vec![ProjectId::new()],
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: Some(VibexSessionId::new()),
            accepted_offers: vec!["grant-repo:1".to_string()],
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            peer_link_preset: crate::BotPeerLinkPreset::Off,
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
            archived_at_ms: None,
        };
        let encoded = serde_json::to_string(&record).unwrap();
        let decoded: BotRecord = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, record);
    }

    #[test]
    fn bot_session_display_title_strips_legacy_home_suffix_and_preserves_topics() {
        assert_eq!(strip_legacy_bot_home_suffix("胶囊 Home"), Some("胶囊"));
        assert_eq!(strip_legacy_bot_home_suffix("小猫 home"), Some("小猫"));
        assert_eq!(strip_legacy_bot_home_suffix("Home"), None);
        assert_eq!(strip_legacy_bot_home_suffix("胶囊"), None);

        assert!(is_default_bot_home_title("胶囊", "胶囊"));
        assert!(is_default_bot_home_title("胶囊 Home", "胶囊"));
        assert!(is_default_bot_home_title("胶囊 Topic", "胶囊"));
        assert!(is_default_bot_home_title("Home", "胶囊"));
        assert!(!is_default_bot_home_title("发布周报", "胶囊"));

        assert_eq!(
            resolve_bot_session_display_title("胶囊 Home", "胶囊", true),
            "胶囊"
        );
        assert_eq!(
            resolve_bot_session_display_title("小猫 Home", "橘猫", true),
            "橘猫"
        );
        assert_eq!(
            resolve_bot_session_display_title("胶囊 Home", "", true),
            "胶囊"
        );
        assert_eq!(
            resolve_bot_session_display_title("胶囊", "胶囊", true),
            "胶囊"
        );
        assert_eq!(
            resolve_bot_session_display_title("发布周报", "小猫", false),
            "发布周报"
        );
        assert_eq!(
            resolve_bot_session_display_title("小猫 Home", "小猫", false),
            "小猫"
        );
    }

    #[test]
    fn dark_avatar_colors_match_expected_subset() {
        assert!(BotAvatarColor::Obsidian.is_dark());
        assert!(BotAvatarColor::Monochrome.is_dark());
        assert!(BotAvatarColor::Indigo.is_dark());
        assert!(!BotAvatarColor::Amber.is_dark());
        assert!(!BotAvatarColor::Sky.is_dark());
        assert_eq!(
            BotAvatarColor::Monochrome.rgb_for_theme(false),
            (0x18, 0x18, 0x1B)
        );
        assert_eq!(
            BotAvatarColor::Monochrome.rgb_for_theme(true),
            (0xF5, 0xF5, 0xF7)
        );
        assert!(
            BotAvatarColor::Custom {
                r: 24,
                g: 32,
                b: 48
            }
            .is_dark()
        );
        assert!(
            !BotAvatarColor::Custom {
                r: 250,
                g: 204,
                b: 21
            }
            .is_dark()
        );
    }

    #[test]
    fn custom_avatar_color_parsing_and_serde_roundtrip() {
        assert_eq!(
            BotAvatarColor::parse_rgb_code("#ff6b6b"),
            Some((255, 107, 107))
        );
        assert_eq!(
            BotAvatarColor::parse_rgb_code("10b981"),
            Some((16, 185, 129))
        );
        assert_eq!(BotAvatarColor::parse_rgb_code("#f0a"), Some((255, 0, 170)));
        assert_eq!(
            BotAvatarColor::parse_rgb_code("rgb(59, 130, 246)"),
            Some((59, 130, 246))
        );
        assert_eq!(
            BotAvatarColor::parse_rgb_code("59, 130, 246"),
            Some((59, 130, 246))
        );
        assert_eq!(
            BotAvatarColor::parse_rgb_code("59 130 246"),
            Some((59, 130, 246))
        );
        assert_eq!(BotAvatarColor::parse_rgb_code("not-a-color"), None);
        assert_eq!(BotAvatarColor::parse_rgb_code("300, 0, 0"), None);

        // Built-in presets retain exact snake_case string representation
        for preset in BotAvatarColor::ALL {
            let json = serde_json::to_string(&preset).unwrap();
            let decoded: BotAvatarColor = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, preset);
        }

        // Theme-adaptive monochrome accepts natural black/white aliases
        for alias in [
            "\"monochrome\"",
            "\"mono\"",
            "\"black\"",
            "\"white\"",
            "\"ink\"",
        ] {
            let decoded: BotAvatarColor = serde_json::from_str(alias).unwrap();
            assert_eq!(decoded, BotAvatarColor::Monochrome);
        }

        // Custom RGB serializes as "#RRGGBB" and deserializes back identically
        let custom = BotAvatarColor::Custom {
            r: 0x3B,
            g: 0x82,
            b: 0xF6,
        };
        let json = serde_json::to_string(&custom).unwrap();
        assert_eq!(json, "\"#3B82F6\"");
        let decoded: BotAvatarColor = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, custom);
    }

    #[test]
    fn phase3_contracts_serde_and_mutation_flags() {
        let b1 = BotId::new();
        let b2 = BotId::new();
        let room = BotRoomRecord {
            id: "room-1".to_string(),
            group_id: Some(SessionGroupId::new()),
            title: "Release Desk".to_string(),
            member_bot_ids: vec![b1.clone(), b2.clone()],
            member_refs: Vec::new(),
            lead_bot_id: b1.clone(),
            reply_mode: BotRoomReplyMode::MentionsOnly,
            last_addressed_bot_id: Some(b2.clone()),
            created_at_ms: 100,
            updated_at_ms: 200,
        };
        let decoded_room: BotRoomRecord =
            serde_json::from_str(&serde_json::to_string(&room).unwrap()).unwrap();
        assert_eq!(decoded_room, room);

        assert!(!RemoteBotAction::ListBotRooms.is_mutation());
        assert!(
            !RemoteBotAction::RunDreamDistillation {
                bot_id: b1.clone(),
                apply_immediately: false,
            }
            .is_mutation()
        );
        assert!(
            RemoteBotAction::RunDreamDistillation {
                bot_id: b1.clone(),
                apply_immediately: true,
            }
            .is_mutation()
        );
        let sid = VibexSessionId::new();
        assert!(!RemoteBotAction::ListHomeSessions { bot_id: b1.clone() }.is_mutation());
        assert!(
            RemoteBotAction::SwitchHomeSession {
                bot_id: b1.clone(),
                session_id: sid.clone(),
            }
            .is_mutation()
        );
        assert!(
            RemoteBotAction::CreateDirectTopic {
                bot_id: b1.clone(),
                title: Some("CI Debug".to_string()),
            }
            .is_mutation()
        );
        assert!(
            RemoteBotAction::RenameDirectTopic {
                bot_id: b1.clone(),
                session_id: sid.clone(),
                title: "Release Triage".to_string(),
            }
            .is_mutation()
        );
        assert!(
            RemoteBotAction::ArchiveDirectTopic {
                bot_id: b1.clone(),
                session_id: sid.clone(),
                archived: true,
            }
            .is_mutation()
        );
        assert!(
            RemoteBotAction::DeleteDirectTopic {
                bot_id: b1.clone(),
                session_id: sid.clone(),
            }
            .is_mutation()
        );
        assert!(
            RemoteBotAction::ForkBtwToTopic {
                bot_id: b1.clone(),
                source_session_id: sid.clone(),
                question: "Why did it fail?".to_string(),
                answer: "Lock contention.".to_string(),
            }
            .is_mutation()
        );
        assert!(
            RemoteBotAction::RequestDirectContextReset {
                bot_id: b1.clone(),
                session_id: sid.clone(),
            }
            .is_mutation()
        );
        assert!(
            RemoteBotAction::CancelDirectContextReset {
                bot_id: b1.clone(),
                session_id: sid.clone(),
            }
            .is_mutation()
        );

        let reset_state = BotDirectContextResetState {
            bot_id: b1.clone(),
            session_id: sid.clone(),
            pending_at_ms: Some(1_500),
        };
        let decoded_reset_state: BotDirectContextResetState =
            serde_json::from_str(&serde_json::to_string(&reset_state).unwrap()).unwrap();
        assert_eq!(decoded_reset_state, reset_state);

        let summary = BotHomeSessionSummary {
            bot_id: b1.clone(),
            session_id: sid.clone(),
            is_home: true,
            title: "Alpha Home".to_string(),
            state: AgentSessionState::Running,
            unread_count: 2,
            pending_attention_count: 1,
            message_count: 42,
            preview: Some("Last discussion summary".to_string()),
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
            archived_at_ms: None,
            pending_context_reset_at_ms: Some(2_500),
        };
        let decoded_summary: BotHomeSessionSummary =
            serde_json::from_str(&serde_json::to_string(&summary).unwrap()).unwrap();
        assert_eq!(decoded_summary, summary);

        // Backwards compatibility: legacy payloads omitting new topic metadata deserialize cleanly.
        let legacy_json = serde_json::json!({
            "botId": b1.as_str(),
            "sessionId": sid.as_str(),
            "isHome": false,
            "title": "Legacy Topic",
            "messageCount": 3,
            "createdAtMs": 1000,
            "updatedAtMs": 2000
        });
        let legacy_decoded: BotHomeSessionSummary = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(legacy_decoded.state, AgentSessionState::Idle);
        assert_eq!(legacy_decoded.unread_count, 0);
        assert_eq!(legacy_decoded.pending_attention_count, 0);
        assert_eq!(legacy_decoded.archived_at_ms, None);
        assert_eq!(legacy_decoded.pending_context_reset_at_ms, None);

        let legacy_routine_req_json = serde_json::json!({
            "botId": b1.as_str(),
            "title": "Legacy Routine",
            "prompt": "Check CI",
            "schedule": {
                "type": "one_shot",
                "data": { "runAtMs": 1_800_000_000_000_i64 }
            }
        });
        let legacy_routine_req: CreateBotRoutineRequest =
            serde_json::from_value(legacy_routine_req_json).unwrap();
        assert_eq!(
            legacy_routine_req.mode,
            crate::ScheduledTaskBotRoutineMode::HomeSession
        );
        assert_eq!(legacy_routine_req.target_session_id, None);
        assert_eq!(legacy_routine_req.delivery_session_id, None);
    }

    #[test]
    fn quiet_marker_and_bubble_split_respect_code_spans_and_streaming() {
        assert!(is_bot_quiet_reply("[[QUIET]]"));
        assert!(is_bot_quiet_reply("  [[quiet]] \n "));
        assert!(!is_bot_quiet_reply("Hello [[QUIET]]"));

        assert!(is_potential_bot_quiet_prefix("["));
        assert!(is_potential_bot_quiet_prefix("  [[QU"));
        assert!(is_potential_bot_quiet_prefix("[[QUIET]]"));
        assert!(!is_potential_bot_quiet_prefix(""));
        assert!(!is_potential_bot_quiet_prefix("你好"));
        assert!(!is_potential_bot_quiet_prefix("[[NEXT]]"));

        // Basic multi-bubble splitting & quiet drop
        assert_eq!(
            split_bot_message_bubbles("收到！[[NEXT]]我这就去看一下[[NEXT]]稍等我两分钟"),
            vec!["收到！", "我这就去看一下", "稍等我两分钟"]
        );
        assert!(split_bot_message_bubbles("[[QUIET]]").is_empty());

        // Markers inside fenced code blocks and inline code are preserved verbatim
        let with_code =
            "先看这段：\n```txt\nfoo [[NEXT]] bar\n```\n[[NEXT]]还有行内 `a [[NEXT]] b`";
        assert_eq!(
            split_bot_message_bubbles(with_code),
            vec![
                "先看这段：\n```txt\nfoo [[NEXT]] bar\n```",
                "还有行内 `a [[NEXT]] b`"
            ]
        );

        // Streaming hides partial [[QUIET]] and trailing partial [[NEXT]]
        assert!(split_bot_message_bubbles_streaming("[[QU").is_empty());
        assert_eq!(
            split_bot_message_bubbles_streaming("先聊第一句 [[NE"),
            vec!["先聊第一句"]
        );
        assert_eq!(
            split_bot_message_bubbles_streaming("第一句[[NEXT]]第二句[[N"),
            vec!["第一句", "第二句"]
        );
        // Inside an unclosed code fence, trailing "[" is NOT stripped
        assert_eq!(
            split_bot_message_bubbles_streaming("```rust\nlet x = ["),
            vec!["```rust\nlet x = ["]
        );
    }

    #[test]
    fn bot_home_path_detection_matches_standard_and_custom_homes_only() {
        let custom_home = std::path::Path::new("/tmp/custom-vibex-runtime");
        assert!(is_bot_home_dir_under(
            std::path::Path::new("/tmp/custom-vibex-runtime/bots/nova/home"),
            custom_home,
        ));
        assert!(!is_bot_home_dir_under(
            std::path::Path::new("/tmp/custom-vibex-runtime/bots/nova/home/scratch"),
            custom_home,
        ));
        assert!(!is_bot_home_dir_under(
            std::path::Path::new("/tmp/custom-vibex-runtime/bots/nova/meta"),
            custom_home,
        ));

        assert!(is_bot_home_root_path(
            "/tmp/custom-vibex-runtime/bots/nova/home",
            Some(custom_home),
        ));
        assert!(is_bot_home_root_path(
            "/home/dev/.vibex/desktop-preview/bots/nova/home",
            None,
        ));
        assert!(is_bot_home_root_path(
            "/home/dev/.vibex/bots/nova/home",
            None,
        ));
        assert!(is_bot_home_root_path(
            r"C:\Users\dev\.vibex\desktop-stable\bots\nova\home",
            None,
        ));
        assert!(is_bot_home_root_path(
            r"C:\Users\dev\.vibex\bots\nova\home\",
            None,
        ));

        assert!(!is_bot_home_root_path(
            "/home/dev/code/bots/nova/home",
            Some(custom_home),
        ));
        assert!(!is_bot_home_root_path(
            "/home/dev/.vibex/desktop-preview/bots/nova/home/scratch",
            None,
        ));
        assert!(!is_bot_home_root_path(
            "/home/dev/.vibex/desktop-preview/worktrees/my-repo",
            None,
        ));
    }

    #[test]
    fn updated_avatar_timeline_event_round_trips() {
        let payload = BotTimelineEventPayload {
            kind: BotTimelineEventKind::UpdatedAvatar,
            bot_id: Some(BotId::new()),
            bot_name: Some("Nova".to_string()),
            task_id: None,
            title: Some("Puffy Cloud".to_string()),
            detail: Some("sky · v2".to_string()),
            avatar: Some(BotAvatar {
                kind: BotAvatarKind::Silhouette {
                    spec: BotSilhouetteSpec {
                        id: "puffy-cloud".to_string(),
                        name: "Puffy Cloud".to_string(),
                        body_path: "M 20 20 L 80 20 L 80 80 L 20 80 Z".to_string(),
                        eyes: BotSilhouetteEyes {
                            x: 50.0,
                            y: 48.0,
                            spacing: 16.0,
                            scale: 1.0,
                        },
                    },
                },
                tile_color: BotAvatarColor::Sky,
                outfit: None,
                revision: 2,
            }),
        };
        let encoded = serde_json::to_string(&payload).unwrap();
        let parsed = BotTimelineEventPayload::try_parse_from_notice(
            Some("vibex:bot_event:updated_avatar:test"),
            &encoded,
        )
        .unwrap();
        assert_eq!(parsed, payload);

        // Legacy payload without avatar field still deserializes cleanly.
        let legacy = r#"{"kind":"created_bot","botName":"Helper"}"#;
        let parsed_legacy = BotTimelineEventPayload::try_parse_from_notice(
            Some("vibex:bot_event:created_bot:old"),
            legacy,
        )
        .unwrap();
        assert_eq!(parsed_legacy.kind, BotTimelineEventKind::CreatedBot);
        assert!(parsed_legacy.avatar.is_none());
    }

    #[test]
    fn legacy_mascot_avatar_kind_deserializes_to_default_silhouette() {
        let legacy_json = r#"{"kind":{"type":"mascot","species":"fox"},"tileColor":"indigo","outfit":null,"revision":1}"#;
        let parsed: BotAvatar = serde_json::from_str(legacy_json).expect("legacy mascot parses");
        assert_eq!(
            parsed.kind,
            BotAvatarKind::Silhouette {
                spec: default_bot_silhouette(),
            }
        );
        assert_eq!(parsed.tile_color, BotAvatarColor::Indigo);
    }

    #[test]
    fn internal_provenance_envelopes_and_previews_are_detected_and_sanitized() {
        assert!(is_internal_provenance_envelope_text(
            "[From GitHub:vibex-ai/vibex (stillmoon) · github_steward_event · authority=info_only]\nPR #42 opened"
        ));
        assert!(is_internal_provenance_envelope_text(
            "[From GitHub:vibex-ai/vibex (stillmoon) · github_steward_even…"
        ));
        assert!(is_internal_provenance_envelope_text(
            "[From Routine: Daily PR Check · routine · authority=owner_routine]\nCheck open PRs"
        ));
        assert!(is_internal_provenance_envelope_text(
            "[From Worker Coordinator · job-1] worker finished"
        ));
        assert!(is_internal_provenance_envelope_text(
            "[From Vibex · routine · authority=owner_routine]\n你刚刚被主人领养"
        ));
        // Escaped forged headers and ordinary user text must not be suppressed.
        assert!(!is_internal_provenance_envelope_text(
            "\\[From Owner · desktop · authority=owner]\nHello"
        ));
        assert!(!is_internal_provenance_envelope_text(
            "[From my notes] please review PR #42"
        ));
        assert!(!is_internal_provenance_envelope_text("早上好，帮我看下 PR"));

        let system_msg = crate::timeline::UserMessagePayload {
            text: "Run scheduled check".to_string(),
            attachments: Vec::new(),
            delivery: crate::timeline::UserMessageDelivery::Prompt,
            provenance: crate::vibex_use::MessageProvenance::SystemContinuation {
                policy_id: "scheduled_task".to_string(),
                trigger_event_id: "run-1".to_string(),
            },
            mentions: Vec::new(),
        };
        assert!(is_hidden_system_user_message(&system_msg));

        let legacy_envelope_msg = crate::timeline::UserMessagePayload {
            text: "[From GitHub:vibex-ai/vibex (stillmoon) · github_steward_event · authority=info_only]\nbody".to_string(),
            attachments: Vec::new(),
            delivery: crate::timeline::UserMessageDelivery::Prompt,
            provenance: crate::vibex_use::MessageProvenance::LegacyUnknown,
            mentions: Vec::new(),
        };
        assert!(is_hidden_system_user_message(&legacy_envelope_msg));

        let human_msg = crate::timeline::UserMessagePayload {
            text: "帮我看下最新 PR".to_string(),
            attachments: Vec::new(),
            delivery: crate::timeline::UserMessageDelivery::Prompt,
            provenance: crate::vibex_use::MessageProvenance::HumanInput,
            mentions: Vec::new(),
        };
        assert!(!is_hidden_system_user_message(&human_msg));

        assert_eq!(sanitize_bot_preview_text("[[QUIET]]"), None);
        assert_eq!(sanitize_bot_preview_text("  [[quiet]] \n"), None);
        assert_eq!(
            sanitize_bot_preview_text("[[QUIET]]\n[[NEXT]]\n[[QUIET]]"),
            None
        );
        assert_eq!(sanitize_bot_preview_text("[[Next]]"), None);
        assert_eq!(
            sanitize_bot_preview_text(
                "[From GitHub:vibex-ai/vibex (stillmoon) · github_steward_event · authority=info_only]\nhello"
            ),
            None
        );
        assert_eq!(
            sanitize_bot_preview_text(
                "[Group Chat: Eng Room · You are: @Steward · Lead: @Lead · Members: @Steward]\n[Room rules]"
            ),
            None
        );
        assert!(is_internal_provenance_envelope_text(
            "[From GitLab:team/repo · gitlab_steward_ev…"
        ));
        assert!(is_internal_provenance_envelope_text(
            "[From Remote Worker Coordinator · job-9] done"
        ));
        assert!(is_internal_provenance_envelope_text(
            "[From OpsBot@gpu-box · peer_bot:consult · …"
        ));
        assert!(is_internal_provenance_envelope_text(
            "[From Cloud Assistant · cloud_assistant_handoff_res…"
        ));
        assert_eq!(
            sanitize_bot_preview_text("First line[[NEXT]]Second\nline"),
            Some("First line Second line".to_string())
        );

        assert!(!BotSessionKind::Home.suppresses_terminal_notifications());
        assert!(!BotSessionKind::CloudMirror.suppresses_terminal_notifications());
        for kind in [
            BotSessionKind::Thread,
            BotSessionKind::ImThread,
            BotSessionKind::RoutineRun,
            BotSessionKind::LookAroundRun,
            BotSessionKind::TidyUpRun,
            BotSessionKind::StandbyTopic,
            BotSessionKind::PeerConsult,
        ] {
            assert!(
                kind.suppresses_terminal_notifications(),
                "{kind:?} must suppress standalone terminal notifications"
            );
        }
        assert!(BotSessionKind::RoutineRun.is_internal_background());
        assert!(BotSessionKind::LookAroundRun.is_internal_background());
        assert!(BotSessionKind::TidyUpRun.is_internal_background());
        assert!(BotSessionKind::StandbyTopic.is_internal_background());
        assert!(BotSessionKind::PeerConsult.is_internal_background());
        assert!(!BotSessionKind::Home.is_internal_background());
    }

    #[test]
    fn bot_pr_watch_trigger_and_needs_you_entry_serde_backward_compat() {
        // Legacy BotPrWatchTrigger JSON without dedup/deadline fields deserializes cleanly.
        let legacy_trigger = serde_json::json!({
            "repo": "vibex-ai/vibex",
            "prNumber": 34,
            "ownerLogin": "owner"
        });
        let trigger: BotPrWatchTrigger =
            serde_json::from_value(legacy_trigger).expect("deserialize legacy trigger");
        assert_eq!(trigger.last_failed_head_sha, None);
        assert_eq!(trigger.last_failed_run_id, None);
        assert_eq!(trigger.last_failed_fingerprint, None);
        assert_eq!(trigger.expires_at_ms, None);

        // None optional fields are omitted when serialized.
        let serialized = serde_json::to_value(&trigger).expect("serialize trigger");
        assert!(serialized.get("lastFailedHeadSha").is_none());
        assert!(serialized.get("lastFailedRunId").is_none());
        assert!(serialized.get("lastFailedFingerprint").is_none());
        assert!(serialized.get("expiresAtMs").is_none());

        // Legacy BotNeedsYouEntry JSON without questionDetail/linkedPrUrl deserializes cleanly.
        let bot_id = BotId::new();
        let session_id = VibexSessionId::new();
        let legacy_entry = serde_json::json!({
            "id": "item:1",
            "botId": bot_id.as_str(),
            "botName": "Bot",
            "itemId": null,
            "itemNumber": 34,
            "sessionId": session_id.as_str(),
            "workerSessionId": null,
            "title": "#34 Original title",
            "detail": "PR CI failed",
            "approvalRequestId": null,
            "unread": true,
            "createdAtMs": 12345
        });
        let entry: BotNeedsYouEntry =
            serde_json::from_value(legacy_entry).expect("deserialize legacy needs_you entry");
        assert_eq!(entry.question_detail, None);
        assert_eq!(entry.linked_pr_url, None);

        let entry_json = serde_json::to_value(&entry).expect("serialize needs_you entry");
        assert!(entry_json.get("questionDetail").is_none());
        assert!(entry_json.get("linkedPrUrl").is_none());
    }

    #[test]
    fn bot_item_question_serde_session_id_backward_compat_and_roundtrip() {
        // Legacy serialized question_json without `sessionId` deserializes cleanly.
        let legacy_json = serde_json::json!({
            "prompt": "Proceed with deployment?",
            "detail": "All checks are green.",
            "workerSessionId": null,
            "approvalRequestId": null,
            "options": ["Proceed", "Hold"]
        });
        let legacy: BotItemQuestion =
            serde_json::from_value(legacy_json).expect("deserialize legacy BotItemQuestion");
        assert_eq!(legacy.prompt, "Proceed with deployment?");
        assert_eq!(legacy.detail.as_deref(), Some("All checks are green."));
        assert_eq!(legacy.session_id, None);
        assert_eq!(legacy.options, vec!["Proceed", "Hold"]);

        // None `session_id` is omitted from serialized JSON.
        let legacy_ser = serde_json::to_value(&legacy).expect("serialize legacy BotItemQuestion");
        assert!(legacy_ser.get("sessionId").is_none());

        // Populated `session_id` round-trips cleanly under camelCase `sessionId`.
        let asking_sid = VibexSessionId::new();
        let with_session = BotItemQuestion {
            prompt: "Choose rollout strategy".to_string(),
            detail: Some("Canary or full rollout?".to_string()),
            session_id: Some(asking_sid.clone()),
            worker_session_id: None,
            approval_request_id: None,
            options: vec!["Canary".to_string(), "Full".to_string()],
        };
        let encoded = serde_json::to_value(&with_session).expect("serialize BotItemQuestion");
        assert_eq!(encoded["sessionId"], asking_sid.as_str());
        let decoded: BotItemQuestion =
            serde_json::from_value(encoded).expect("deserialize BotItemQuestion with sessionId");
        assert_eq!(decoded, with_session);
    }

    #[test]
    fn remote_bot_action_list_remote_discoverable_peer_bots_contract() {
        let action = RemoteBotAction::ListRemoteDiscoverablePeerBots {
            instance_id: "peer_mac_studio".to_string(),
        };
        assert!(!action.is_mutation());
        assert!(action.is_read_only());
        assert!(!action.is_peer_federation_action());

        let encoded = serde_json::to_value(&action).expect("serialize action");
        let decoded: RemoteBotAction = serde_json::from_value(encoded).expect("deserialize action");
        assert_eq!(decoded, action);
    }
}
