//! Platform-neutral post-update "What's New" catalog, validation, and trigger
//! state machine shared across Vibex Desktop, Mobile, and TUI clients.
//!
//! Each release authors one concise structured JSON document under
//! `crates/vibex-ui/whats-new/<version>.json`, embedded at compile time by
//! `build.rs` (bounded to the newest [`MAX_RETAINED_RELEASES`] versions).
//! Clients own their own local read watermark and call
//! [`evaluate_bundled_launch_whats_new`] on startup without network access or
//! runtime/Relay coupling.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::OnceLock;

use semver::Version;
use serde::{Deserialize, Serialize};
use url::Url;

mod bundled_catalog {
    include!(concat!(env!("OUT_DIR"), "/bundled_whats_new.rs"));
}

/// Supported schema version for `whats-new/<version>.json`.
pub const WHATS_NEW_SCHEMA_VERSION: u32 = 1;
/// Maximum number of highlight/tip items allowed in a single release entry.
pub const MAX_ITEMS_PER_RELEASE: usize = 5;
/// Maximum number of recent releases embedded into the client binary.
pub const MAX_RETAINED_RELEASES: usize = 15;
/// Default number of releases expanded before folding older entries in multi-version upgrades.
pub const DEFAULT_EXPANDED_RELEASES: usize = 2;

/// Character bounds enforced on authored localized copy.
pub const MAX_TITLE_CHARS_EN: usize = 70;
pub const MAX_TITLE_CHARS_CJK: usize = 40;
pub const MAX_SUMMARY_CHARS_EN: usize = 160;
pub const MAX_SUMMARY_CHARS_CJK: usize = 85;
pub const MAX_ACTION_LABEL_CHARS_EN: usize = 24;
pub const MAX_ACTION_LABEL_CHARS_CJK: usize = 10;
/// Maximum number of rich detail blocks attached to a single What's New item.
pub const MAX_DETAIL_BLOCKS_PER_ITEM: usize = 6;
/// Character bounds enforced on expandable detail text blocks and media captions.
pub const MAX_DETAIL_TEXT_CHARS_EN: usize = 1200;
pub const MAX_DETAIL_TEXT_CHARS_CJK: usize = 600;
pub const MAX_DETAIL_CAPTION_CHARS_EN: usize = 140;
pub const MAX_DETAIL_CAPTION_CHARS_CJK: usize = 70;

const OFFICIAL_RELEASES_BASE: &str = "https://github.com/vibex-ai/vibex/releases";
const OFFICIAL_NIGHTLY_RELEASES_BASE: &str = "https://github.com/vibex-ai/vibex-nightly/releases";

/// Client surface that can display What's New entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatsNewSurface {
    Desktop,
    Mobile,
    Tui,
}

/// Presentation weight for a release's post-update notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatsNewPresentation {
    Silent = 0,
    Subtle = 1,
    Modal = 2,
}

/// Semantic category badge rendered beside an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatsNewItemKind {
    Highlight,
    Tip,
    Fix,
    Breaking,
}

/// Typed Settings destination reachable from a What's New action button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatsNewSettingsTarget {
    General,
    Appearance,
    Layout,
    Workbench,
    Session,
    Speech,
    Notifications,
    About,
}

/// Closed set of safe in-app actions a What's New item may trigger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WhatsNewActionKind {
    OpenSettingsSection { section: WhatsNewSettingsTarget },
    OpenPlugins,
    OpenBotLink,
    OpenPairing,
    OpenReleaseNotes,
}

/// Localized copy with mandatory English and optional Chinese variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedText {
    pub en: String,
    #[serde(rename = "zh-CN", default, skip_serializing_if = "Option::is_none")]
    pub zh_cn: Option<String>,
    #[serde(rename = "zh-TW", default, skip_serializing_if = "Option::is_none")]
    pub zh_tw: Option<String>,
}

impl LocalizedText {
    /// Resolves the best matching text for a BCP-47 locale tag (`en`, `zh-CN`,
    /// `zh-TW`, `zh-Hant`, etc.), falling back cleanly to Simplified Chinese
    /// and then English.
    pub fn resolve(&self, locale: &str) -> &str {
        let normalized = locale.trim().to_ascii_lowercase();
        let zh_tw = self
            .zh_tw
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let zh_cn = self
            .zh_cn
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if normalized.starts_with("zh") {
            let traditional = normalized.contains("tw")
                || normalized.contains("hk")
                || normalized.contains("mo")
                || normalized.contains("hant");
            if traditional {
                zh_tw.or(zh_cn).unwrap_or(self.en.trim())
            } else {
                zh_cn.unwrap_or(self.en.trim())
            }
        } else {
            self.en.trim()
        }
    }
}

/// Optional call-to-action button attached to a What's New item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhatsNewAction {
    #[serde(flatten)]
    pub kind: WhatsNewActionKind,
    pub label: LocalizedText,
}

/// Optional expandable rich detail payload attached to a [`WhatsNewItem`].
///
/// Authors may compose ordered blocks mixing localized Markdown/text and
/// static or animated images (PNG, JPEG, WebP, SVG, animated GIF / WebP).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewDetail {
    /// Ordered rich content blocks rendered when the user expands the item.
    pub blocks: Vec<WhatsNewDetailBlock>,
}

impl WhatsNewDetail {
    /// Returns `true` when any detail block contains an image or animation.
    pub fn has_media(&self) -> bool {
        self.blocks
            .iter()
            .any(|block| matches!(block, WhatsNewDetailBlock::Image { .. }))
    }

    /// Returns `true` when any detail block contains an animated image (GIF / animated WebP).
    pub fn has_animated_media(&self) -> bool {
        self.blocks
            .iter()
            .any(WhatsNewDetailBlock::is_animated_media)
    }
}

/// One rich content block inside an expanded [`WhatsNewItem`] detail drawer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WhatsNewDetailBlock {
    /// Localized rich text / Markdown block (paragraphs, emphasis, inline code,
    /// bullet lists, and clickable links).
    Text { content: LocalizedText },
    /// Static or animated image (PNG, JPEG, WebP, SVG, animated GIF / WebP).
    Image {
        /// Image source: `https://...` URL, bundled `media/<rel-path>` under
        /// `crates/vibex-ui/whats-new/media/`, or `data:image/...` URI.
        /// Used for English and all non-Chinese locales (and as fallback when
        /// `zh_src` is omitted).
        src: String,
        /// Optional dark-theme variant source (falls back to `src` when unset).
        #[serde(rename = "darkSrc", default, skip_serializing_if = "Option::is_none")]
        dark_src: Option<String>,
        /// Optional Simplified Chinese media variant used for both Simplified
        /// and Traditional Chinese locales (`zh`, `zh-CN`, `zh-TW`, `zh-HK`,
        /// `zh-Hans`, `zh-Hant`).
        #[serde(rename = "zhSrc", default, skip_serializing_if = "Option::is_none")]
        zh_src: Option<String>,
        /// Optional dark-theme Chinese variant source (falls back to `zhSrc`,
        /// then `darkSrc`, then `src`).
        #[serde(rename = "zhDarkSrc", default, skip_serializing_if = "Option::is_none")]
        zh_dark_src: Option<String>,
        /// Optional explicit flag marking animated media (GIF / animated WebP)
        /// for displaying a subtle animated badge; also auto-inferred from
        /// `.gif` / `image/gif` when omitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        animated: Option<bool>,
        /// Optional localized accessibility alt text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alt: Option<LocalizedText>,
        /// Optional localized caption rendered beneath the media frame.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<LocalizedText>,
        /// Optional aspect ratio hint (`"16:9"`, `"16:10"`, `"4:3"`, `"2:1"`,
        /// `"auto"`, or `"W:H"`). Defaults to `16:9`.
        #[serde(
            rename = "aspectRatio",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        aspect_ratio: Option<String>,
    },
}

impl WhatsNewDetailBlock {
    /// Returns `true` when this block represents animated media (explicitly
    /// flagged or inferred from `.gif` / `data:image/gif`).
    pub fn is_animated_media(&self) -> bool {
        match self {
            Self::Text { .. } => false,
            Self::Image {
                src,
                dark_src,
                zh_src,
                zh_dark_src,
                animated,
                ..
            } => animated.unwrap_or_else(|| {
                looks_like_animated_media_src(src)
                    || dark_src
                        .as_deref()
                        .is_some_and(looks_like_animated_media_src)
                    || zh_src.as_deref().is_some_and(looks_like_animated_media_src)
                    || zh_dark_src
                        .as_deref()
                        .is_some_and(looks_like_animated_media_src)
            }),
        }
    }

    /// Resolves the best matching loadable media URI for an image block given
    /// the active interface `locale` (BCP-47 tag) and `dark_mode`.
    ///
    /// Chinese locales (`zh*`, including both Simplified and Traditional) use
    /// `zhDarkSrc` / `zhSrc` when provided; English and all other locales use
    /// `darkSrc` / `src`.
    pub fn resolve_media_uri(&self, locale: &str, dark_mode: bool) -> Option<String> {
        match self {
            Self::Text { .. } => None,
            Self::Image {
                src,
                dark_src,
                zh_src,
                zh_dark_src,
                ..
            } => resolve_whats_new_media_uri_for_locale(
                src,
                dark_src.as_deref(),
                zh_src.as_deref(),
                zh_dark_src.as_deref(),
                locale,
                dark_mode,
            ),
        }
    }

    /// Resolves the numeric width/height aspect ratio for an image block
    /// (defaulting to `16.0 / 9.0` for consistent framing without layout jump).
    pub fn aspect_ratio_value(&self) -> f32 {
        match self {
            Self::Text { .. } => 16.0 / 9.0,
            Self::Image { aspect_ratio, .. } => aspect_ratio
                .as_deref()
                .and_then(parse_aspect_ratio_hint)
                .flatten()
                .unwrap_or(16.0 / 9.0),
        }
    }
}

/// One highlight, tip, fix, or breaking-change card inside a release summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewItem {
    pub id: String,
    pub kind: WhatsNewItemKind,
    pub surfaces: Vec<WhatsNewSurface>,
    pub title: LocalizedText,
    pub summary: LocalizedText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<WhatsNewDetail>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<WhatsNewAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_host_min_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_if_feature_active: Option<String>,
}

impl WhatsNewItem {
    /// Returns `true` when this item targets `surface`.
    pub fn applies_to(&self, surface: WhatsNewSurface) -> bool {
        self.surfaces.contains(&surface)
    }

    /// Returns `true` when this item has expandable rich detail blocks.
    pub fn has_detail(&self) -> bool {
        self.detail
            .as_ref()
            .is_some_and(|detail| !detail.blocks.is_empty())
    }

    /// Returns the required minimum host version when `connected_host_version`
    /// is known, valid SemVer, and strictly older than `requires_host_min_version`.
    ///
    /// Fails quiet (`None`) when disconnected or when either version cannot be
    /// parsed, avoiding spurious upgrade warnings.
    pub fn host_upgrade_required(&self, connected_host_version: Option<&str>) -> Option<&str> {
        let required_raw = self.requires_host_min_version.as_deref()?.trim();
        let required = Version::parse(required_raw).ok()?;
        let host_raw = connected_host_version?.trim();
        let host = Version::parse(host_raw.strip_prefix('v').unwrap_or(host_raw)).ok()?;
        (host < required).then_some(required_raw)
    }
}

/// Bundled What's New summary for a single release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewEntry {
    pub schema: u32,
    pub version: String,
    pub presentation: WhatsNewPresentation,
    pub items: Vec<WhatsNewItem>,
}

impl WhatsNewEntry {
    /// Parses `self.version` as a SemVer value.
    pub fn parsed_version(&self) -> Option<Version> {
        parse_version(&self.version)
    }

    /// Effective presentation after accounting for empty item lists.
    pub fn effective_presentation(&self) -> WhatsNewPresentation {
        if self.items.is_empty() {
            WhatsNewPresentation::Silent
        } else {
            self.presentation
        }
    }

    /// Clones this entry keeping only items that apply to `surface`.
    pub fn filter_for_surface(&self, surface: WhatsNewSurface) -> Option<Self> {
        let items: Vec<WhatsNewItem> = self
            .items
            .iter()
            .filter(|item| item.applies_to(surface))
            .cloned()
            .collect();
        if items.is_empty() {
            return None;
        }
        Some(Self {
            schema: self.schema,
            version: self.version.clone(),
            presentation: self.presentation,
            items,
        })
    }
}

/// Validation failure returned by [`parse_and_validate_entry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsNewValidationError {
    pub message: String,
}

impl WhatsNewValidationError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for WhatsNewValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WhatsNewValidationError {}

/// Release channel classification inferred from a client's package version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseBuildKind {
    Stable,
    Rc,
    Preview,
    Nightly,
    Development,
}

impl ReleaseBuildKind {
    /// Classifies `version` into a release channel.
    ///
    /// - Pure `X.Y.Z` -> [`Self::Stable`]
    /// - `X.Y.Z-rc.*` -> [`Self::Rc`]
    /// - `X.Y.Z-preview.*` -> [`Self::Preview`]
    /// - `X.Y.Z-nightly.*` -> [`Self::Nightly`]
    /// - Unparseable or other prereleases (e.g. `-dev`, `-alpha`) -> [`Self::Development`]
    pub fn from_version_str(version: &str) -> Self {
        let Some(parsed) = parse_version(version) else {
            return Self::Development;
        };
        if parsed.pre.is_empty() {
            return Self::Stable;
        }
        match parsed.pre.as_str().split('.').next() {
            Some("rc") => Self::Rc,
            Some("preview") => Self::Preview,
            Some("nightly") => Self::Nightly,
            _ => Self::Development,
        }
    }
}

/// Preview override mode for local QA and UI driver inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhatsNewPreviewMode {
    Modal,
    Subtle,
    Multi,
}

impl WhatsNewPreviewMode {
    /// Parses the `VIBEX_FORCE_WHATS_NEW` environment value.
    pub fn parse_env(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "" | "0" | "false" | "off" => None,
            "1" | "true" | "modal" => Some(Self::Modal),
            "subtle" => Some(Self::Subtle),
            "multi" => Some(Self::Multi),
            _ => None,
        }
    }
}

/// Inputs to the pure launch-time What's New evaluation.
#[derive(Debug, Clone)]
pub struct LaunchWhatsNewInput<'a> {
    pub surface: WhatsNewSurface,
    pub current_version: &'a str,
    pub build_kind: ReleaseBuildKind,
    pub show_after_update: bool,
    pub is_fresh_install: bool,
    pub last_seen_version: Option<&'a str>,
    pub dismissed_tip_ids: &'a BTreeSet<String>,
    pub active_features: &'a BTreeSet<String>,
}

/// Outcome returned by [`evaluate_launch_whats_new`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchWhatsNewDecision {
    /// Do not display anything on launch. When `silent_mark_seen` is `Some(v)`,
    /// persist `advance_seen_version(last_seen, v)` immediately so future
    /// upgrades have an accurate starting watermark.
    Silent { silent_mark_seen: Option<String> },
    /// Show the non-blocking subtle indicator (Desktop floating sidebar card / Mobile banner).
    ShowSubtle {
        entries: Vec<WhatsNewEntry>,
        since_version: Option<String>,
    },
    /// Show the focused modal (Desktop Dialog / Mobile Bottom Sheet).
    ShowModal {
        entries: Vec<WhatsNewEntry>,
        since_version: Option<String>,
    },
}

impl LaunchWhatsNewDecision {
    /// Returns the entries to render when this decision displays UI.
    pub fn entries(&self) -> &[WhatsNewEntry] {
        match self {
            Self::Silent { .. } => &[],
            Self::ShowSubtle { entries, .. } | Self::ShowModal { entries, .. } => entries,
        }
    }

    /// Returns the previous version label for multi-version subtitles, if any.
    pub fn since_version(&self) -> Option<&str> {
        match self {
            Self::Silent { .. } => None,
            Self::ShowSubtle { since_version, .. } | Self::ShowModal { since_version, .. } => {
                since_version.as_deref()
            }
        }
    }
}

/// Parses and strictly validates one `whats-new/<version>.json` payload.
pub fn parse_and_validate_entry(
    expected_version: Option<&str>,
    raw_json: &str,
) -> Result<WhatsNewEntry, WhatsNewValidationError> {
    let entry: WhatsNewEntry = serde_json::from_str(raw_json)
        .map_err(|err| WhatsNewValidationError::new(format!("invalid JSON: {err}")))?;
    validate_entry(&entry, expected_version)?;
    Ok(entry)
}

/// Validates all schema, SemVer, locale, length, and copy invariants on `entry`.
pub fn validate_entry(
    entry: &WhatsNewEntry,
    expected_version: Option<&str>,
) -> Result<(), WhatsNewValidationError> {
    if entry.schema != WHATS_NEW_SCHEMA_VERSION {
        return Err(WhatsNewValidationError::new(format!(
            "unsupported schema version {} (expected {WHATS_NEW_SCHEMA_VERSION})",
            entry.schema
        )));
    }
    let version = entry.version.trim();
    if version != entry.version || version.contains('+') {
        return Err(WhatsNewValidationError::new(format!(
            "version `{}` must be trimmed SemVer without build metadata",
            entry.version
        )));
    }
    if Version::parse(version).is_err() {
        return Err(WhatsNewValidationError::new(format!(
            "version `{version}` is not valid SemVer"
        )));
    }
    if let Some(expected) = expected_version
        && version != expected
    {
        return Err(WhatsNewValidationError::new(format!(
            "entry version `{version}` does not match expected `{expected}`"
        )));
    }
    if entry.items.len() > MAX_ITEMS_PER_RELEASE {
        return Err(WhatsNewValidationError::new(format!(
            "release `{version}` has {} items (max {MAX_ITEMS_PER_RELEASE})",
            entry.items.len()
        )));
    }
    if entry.items.is_empty() && entry.presentation != WhatsNewPresentation::Silent {
        return Err(WhatsNewValidationError::new(format!(
            "release `{version}` has empty items and must set presentation to `silent`"
        )));
    }

    let mut seen_ids = HashSet::new();
    for item in &entry.items {
        if !is_kebab_case(&item.id) {
            return Err(WhatsNewValidationError::new(format!(
                "item id `{}` in `{version}` must be lowercase kebab-case",
                item.id
            )));
        }
        if !seen_ids.insert(item.id.as_str()) {
            return Err(WhatsNewValidationError::new(format!(
                "duplicate item id `{}` in `{version}`",
                item.id
            )));
        }
        if item.surfaces.is_empty() {
            return Err(WhatsNewValidationError::new(format!(
                "item `{}` in `{version}` must list at least one surface",
                item.id
            )));
        }
        let mut seen_surfaces = HashSet::new();
        for &surface in &item.surfaces {
            if !seen_surfaces.insert(surface) {
                return Err(WhatsNewValidationError::new(format!(
                    "item `{}` in `{version}` lists duplicate surface `{surface:?}`",
                    item.id
                )));
            }
        }

        validate_localized_text(
            &item.title,
            &format!("{version}/{}.title", item.id),
            MAX_TITLE_CHARS_EN,
            MAX_TITLE_CHARS_CJK,
            false,
        )?;
        validate_localized_text(
            &item.summary,
            &format!("{version}/{}.summary", item.id),
            MAX_SUMMARY_CHARS_EN,
            MAX_SUMMARY_CHARS_CJK,
            false,
        )?;
        if let Some(detail) = &item.detail {
            validate_detail(detail, &format!("{version}/{}.detail", item.id))?;
        }
        if let Some(action) = &item.action {
            validate_localized_text(
                &action.label,
                &format!("{version}/{}.action.label", item.id),
                MAX_ACTION_LABEL_CHARS_EN,
                MAX_ACTION_LABEL_CHARS_CJK,
                true,
            )?;
        }
        if let Some(min_host) = &item.requires_host_min_version
            && (min_host.trim() != min_host || Version::parse(min_host).is_err())
        {
            return Err(WhatsNewValidationError::new(format!(
                "item `{}` in `{version}` has invalid requiresHostMinVersion `{min_host}`",
                item.id
            )));
        }
        if let Some(flag) = &item.skip_if_feature_active
            && !is_feature_flag_key(flag)
        {
            return Err(WhatsNewValidationError::new(format!(
                "item `{}` in `{version}` has invalid skipIfFeatureActive `{flag}`",
                item.id
            )));
        }
    }

    Ok(())
}

/// Returns the compile-time embedded What's New catalog, sorted newest SemVer first.
pub fn bundled_entries() -> &'static [WhatsNewEntry] {
    static CATALOG: OnceLock<Vec<WhatsNewEntry>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut parsed = Vec::with_capacity(bundled_catalog::BUNDLED_WHATS_NEW_FILES.len());
        for &(expected_version, raw_json) in bundled_catalog::BUNDLED_WHATS_NEW_FILES {
            if let Ok(entry) = parse_and_validate_entry(Some(expected_version), raw_json) {
                parsed.push(entry);
            }
        }
        sort_entries_descending(&mut parsed);
        parsed
    })
}

/// Looks up a compile-time embedded media asset under `crates/vibex-ui/whats-new/media/`
/// by its logical `media/<rel-path>` reference, returning `(mime_type, bytes)`.
pub fn bundled_whats_new_media(path: &str) -> Option<(&'static str, &'static [u8])> {
    let normalized = path.trim().trim_start_matches("./");
    bundled_catalog::BUNDLED_WHATS_NEW_MEDIA
        .iter()
        .find(|&&(candidate, _, _)| candidate == normalized)
        .map(|&(_, mime, bytes)| (mime, bytes))
}

/// Resolves a What's New image source (supporting optional `dark_src`,
/// compile-time bundled `media/<rel-path>`, `https://` URLs, and inline
/// `data:image/...` URIs) into a loadable URI for NSH `ImageSrc::from(...)`.
pub fn resolve_whats_new_media_uri(
    src: &str,
    dark_src: Option<&str>,
    dark_mode: bool,
) -> Option<String> {
    resolve_whats_new_media_uri_for_locale(src, dark_src, None, None, "en", dark_mode)
}

/// Locale- and theme-aware media URI resolver for What's New image blocks.
///
/// Chinese locales (`zh`, `zh-CN`, `zh-TW`, `zh-HK`, `zh-Hans`, `zh-Hant`)
/// prefer `zh_dark_src` / `zh_src` when available; English and all other
/// locales prefer `dark_src` / `src`.
pub fn resolve_whats_new_media_uri_for_locale(
    src: &str,
    dark_src: Option<&str>,
    zh_src: Option<&str>,
    zh_dark_src: Option<&str>,
    locale: &str,
    dark_mode: bool,
) -> Option<String> {
    fn non_empty(opt: Option<&str>) -> Option<&str> {
        opt.map(str::trim).filter(|s| !s.is_empty())
    }
    let is_zh = locale.trim().to_ascii_lowercase().starts_with("zh");
    let chosen = if is_zh {
        if dark_mode {
            non_empty(zh_dark_src)
                .or_else(|| non_empty(zh_src))
                .or_else(|| non_empty(dark_src))
                .unwrap_or_else(|| src.trim())
        } else {
            non_empty(zh_src).unwrap_or_else(|| src.trim())
        }
    } else if dark_mode {
        non_empty(dark_src).unwrap_or_else(|| src.trim())
    } else {
        src.trim()
    };
    if chosen.is_empty() {
        return None;
    }
    if chosen.starts_with("media/") {
        return bundled_media_data_uri(chosen).map(str::to_string);
    }
    if chosen.starts_with("https://") || chosen.starts_with("data:image/") {
        return Some(chosen.to_string());
    }
    None
}

fn bundled_media_data_uri(path: &str) -> Option<&'static str> {
    static DATA_URIS: OnceLock<HashMap<&'static str, String>> = OnceLock::new();
    let map = DATA_URIS.get_or_init(|| {
        let mut out = HashMap::with_capacity(bundled_catalog::BUNDLED_WHATS_NEW_MEDIA.len());
        for &(rel_path, mime, bytes) in bundled_catalog::BUNDLED_WHATS_NEW_MEDIA {
            out.insert(rel_path, encode_media_data_uri(mime, bytes));
        }
        out
    });
    map.get(path.trim().trim_start_matches("./"))
        .map(String::as_str)
}

fn encode_media_data_uri(mime: &str, bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(mime.len() + 16 + bytes.len().div_ceil(3) * 4);
    out.push_str("data:");
    out.push_str(mime);
    out.push_str(";base64,");

    let (chunks, rem) = bytes.as_chunks::<3>();
    for &[b0, b1, b2] in chunks {
        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
    }
    match rem {
        [b0] => {
            let n = (*b0 as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [b0, b1] => {
            let n = ((*b0 as u32) << 16) | ((*b1 as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// Evaluates whether and what to show on launch using the compile-time bundled catalog.
pub fn evaluate_bundled_launch_whats_new(
    input: &LaunchWhatsNewInput<'_>,
) -> LaunchWhatsNewDecision {
    evaluate_launch_whats_new(bundled_entries(), input)
}

/// Evaluates whether and what to show on launch against an arbitrary catalog slice.
pub fn evaluate_launch_whats_new(
    entries: &[WhatsNewEntry],
    input: &LaunchWhatsNewInput<'_>,
) -> LaunchWhatsNewDecision {
    let current_trimmed = input.current_version.trim();
    if matches!(
        input.build_kind,
        ReleaseBuildKind::Development | ReleaseBuildKind::Nightly
    ) {
        return LaunchWhatsNewDecision::Silent {
            silent_mark_seen: None,
        };
    }
    let Some(current) = parse_version(current_trimmed) else {
        return LaunchWhatsNewDecision::Silent {
            silent_mark_seen: None,
        };
    };

    if input.is_fresh_install || !input.show_after_update {
        return LaunchWhatsNewDecision::Silent {
            silent_mark_seen: Some(current_trimmed.to_string()),
        };
    }

    let parsed_seen = input.last_seen_version.and_then(parse_version);
    if let Some(seen) = parsed_seen.as_ref()
        && *seen >= current
    {
        return LaunchWhatsNewDecision::Silent {
            silent_mark_seen: None,
        };
    }

    let mut matched: Vec<WhatsNewEntry> = entries
        .iter()
        .filter_map(|entry| {
            let entry_ver = entry.parsed_version()?;
            let in_range = match parsed_seen.as_ref() {
                Some(seen) => entry_ver > *seen && entry_ver <= current,
                None => entry_ver == current,
            };
            if !in_range || entry.effective_presentation() == WhatsNewPresentation::Silent {
                return None;
            }
            let items: Vec<WhatsNewItem> = entry
                .items
                .iter()
                .filter(|item| {
                    item.applies_to(input.surface)
                        && !input.dismissed_tip_ids.contains(&item.id)
                        && item
                            .skip_if_feature_active
                            .as_deref()
                            .is_none_or(|flag| !input.active_features.contains(flag))
                })
                .cloned()
                .collect();
            if items.is_empty() {
                return None;
            }
            Some(WhatsNewEntry {
                schema: entry.schema,
                version: entry.version.clone(),
                presentation: entry.presentation,
                items,
            })
        })
        .collect();

    sort_entries_descending(&mut matched);

    let effective = matched
        .iter()
        .map(WhatsNewEntry::effective_presentation)
        .max()
        .unwrap_or(WhatsNewPresentation::Silent);

    let since_version = parsed_seen.as_ref().map(|seen| seen.to_string());

    match effective {
        WhatsNewPresentation::Silent => LaunchWhatsNewDecision::Silent {
            silent_mark_seen: Some(current_trimmed.to_string()),
        },
        WhatsNewPresentation::Subtle => LaunchWhatsNewDecision::ShowSubtle {
            entries: matched,
            since_version,
        },
        WhatsNewPresentation::Modal => LaunchWhatsNewDecision::ShowModal {
            entries: matched,
            since_version,
        },
    }
}

/// Returns all surface-relevant entries up to and including `current_version`
/// (newest-first), ignoring dismissed tips and active-feature filters, for
/// manual re-entry from `Settings -> About`.
pub fn entries_up_to(
    entries: &[WhatsNewEntry],
    surface: WhatsNewSurface,
    current_version: &str,
) -> Vec<WhatsNewEntry> {
    let current = parse_version(current_version);
    let mut matched: Vec<WhatsNewEntry> = entries
        .iter()
        .filter_map(|entry| {
            let entry_ver = entry.parsed_version()?;
            if let Some(curr) = current.as_ref()
                && entry_ver > *curr
            {
                return None;
            }
            entry.filter_for_surface(surface)
        })
        .collect();
    sort_entries_descending(&mut matched);
    matched
}

/// Convenience wrapper over [`entries_up_to`] using [`bundled_entries`].
pub fn bundled_entries_up_to(
    surface: WhatsNewSurface,
    current_version: &str,
) -> Vec<WhatsNewEntry> {
    entries_up_to(bundled_entries(), surface, current_version)
}

/// Builds a preview decision for `VIBEX_FORCE_WHATS_NEW` / UI driver without
/// requiring an actual version upgrade or mutating any watermark.
pub fn build_preview_decision(
    entries: &[WhatsNewEntry],
    surface: WhatsNewSurface,
    current_version: &str,
    mode: WhatsNewPreviewMode,
) -> LaunchWhatsNewDecision {
    let mut available = entries_up_to(entries, surface, current_version);
    if available.is_empty() {
        available = entries
            .iter()
            .filter_map(|entry| entry.filter_for_surface(surface))
            .collect();
        sort_entries_descending(&mut available);
    }
    if available.is_empty() {
        return LaunchWhatsNewDecision::Silent {
            silent_mark_seen: None,
        };
    }
    match mode {
        WhatsNewPreviewMode::Modal => {
            available.truncate(1);
            LaunchWhatsNewDecision::ShowModal {
                entries: available,
                since_version: None,
            }
        }
        WhatsNewPreviewMode::Subtle => {
            available.truncate(1);
            LaunchWhatsNewDecision::ShowSubtle {
                entries: available,
                since_version: None,
            }
        }
        WhatsNewPreviewMode::Multi => {
            available.truncate(3);
            let since_version = available.last().and_then(|oldest| {
                let mut prev = oldest.parsed_version()?;
                if prev.patch > 0 {
                    prev.patch -= 1;
                } else if prev.minor > 0 {
                    prev.minor -= 1;
                } else if prev.major > 0 {
                    prev.major -= 1;
                }
                Some(prev.to_string())
            });
            LaunchWhatsNewDecision::ShowModal {
                entries: available,
                since_version,
            }
        }
    }
}

/// Monotonically advances the stored watermark so downgrades never regress it.
pub fn advance_seen_version(existing: Option<&str>, current: &str) -> String {
    let current_trimmed = current.trim();
    match (
        existing.and_then(parse_version),
        parse_version(current_trimmed),
    ) {
        (Some(prev), Some(curr)) if prev > curr => prev.to_string(),
        _ => current_trimmed.to_string(),
    }
}

/// Splits a descending entry list into `(expanded, folded)` slices using
/// `expanded_limit` (typically [`DEFAULT_EXPANDED_RELEASES`]).
pub fn split_expanded_and_folded<T>(entries: &[T], expanded_limit: usize) -> (&[T], &[T]) {
    let split_at = entries.len().min(expanded_limit);
    entries.split_at(split_at)
}

/// Official GitHub release page URL for `version` and `build_kind`.
pub fn release_notes_url(version: &str, build_kind: ReleaseBuildKind) -> String {
    let base = match build_kind {
        ReleaseBuildKind::Nightly => OFFICIAL_NIGHTLY_RELEASES_BASE,
        ReleaseBuildKind::Stable
        | ReleaseBuildKind::Rc
        | ReleaseBuildKind::Preview
        | ReleaseBuildKind::Development => OFFICIAL_RELEASES_BASE,
    };
    let trimmed = version.trim().strip_prefix('v').unwrap_or(version.trim());
    if parse_version(trimmed).is_some() {
        format!("{base}/tag/v{trimmed}")
    } else {
        base.to_string()
    }
}

fn parse_version(raw: &str) -> Option<Version> {
    let trimmed = raw.trim();
    let trimmed = trimmed.strip_prefix('v').unwrap_or(trimmed);
    if trimmed.contains('+') {
        return None;
    }
    Version::parse(trimmed).ok()
}

fn sort_entries_descending(entries: &mut [WhatsNewEntry]) {
    entries.sort_by(|a, b| {
        b.parsed_version()
            .cmp(&a.parsed_version())
            .then_with(|| a.version.cmp(&b.version))
    });
}

fn is_kebab_case(value: &str) -> bool {
    if value.is_empty() || value.len() > 64 {
        return false;
    }
    let mut prev_hyphen = true;
    for byte in value.bytes() {
        if byte == b'-' {
            if prev_hyphen {
                return false;
            }
            prev_hyphen = true;
        } else if byte.is_ascii_lowercase() || byte.is_ascii_digit() {
            prev_hyphen = false;
        } else {
            return false;
        }
    }
    !prev_hyphen
}

fn is_feature_flag_key(value: &str) -> bool {
    if value.is_empty() || value.len() > 64 {
        return false;
    }
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn validate_localized_text(
    text: &LocalizedText,
    field: &str,
    max_en: usize,
    max_cjk: usize,
    forbid_trailing_ellipsis: bool,
) -> Result<(), WhatsNewValidationError> {
    validate_single_copy(
        &text.en,
        &format!("{field}.en"),
        max_en,
        forbid_trailing_ellipsis,
    )?;
    let zh_cn = text.zh_cn.as_deref().unwrap_or("");
    validate_single_copy(
        zh_cn,
        &format!("{field}.zh-CN"),
        max_cjk,
        forbid_trailing_ellipsis,
    )?;
    if let Some(zh_tw) = text.zh_tw.as_deref() {
        validate_single_copy(
            zh_tw,
            &format!("{field}.zh-TW"),
            max_cjk,
            forbid_trailing_ellipsis,
        )?;
    }
    Ok(())
}

fn validate_single_copy(
    value: &str,
    field: &str,
    max_chars: usize,
    forbid_trailing_ellipsis: bool,
) -> Result<(), WhatsNewValidationError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(WhatsNewValidationError::new(format!(
            "`{field}` must not be empty"
        )));
    }
    if contains_placeholder_marker(trimmed) {
        return Err(WhatsNewValidationError::new(format!(
            "`{field}` contains an unfinished placeholder marker"
        )));
    }
    let char_count = trimmed.chars().count();
    if char_count > max_chars {
        return Err(WhatsNewValidationError::new(format!(
            "`{field}` exceeds {max_chars} chars (got {char_count})"
        )));
    }
    if forbid_trailing_ellipsis && (trimmed.ends_with('…') || trimmed.ends_with("...")) {
        return Err(WhatsNewValidationError::new(format!(
            "`{field}` must not end with a trailing ellipsis"
        )));
    }
    Ok(())
}

fn contains_placeholder_marker(value: &str) -> bool {
    if value.contains("<!--") || value.contains("-->") {
        return true;
    }
    value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| token == "TODO" || token == "TBD")
}

fn validate_detail(detail: &WhatsNewDetail, field: &str) -> Result<(), WhatsNewValidationError> {
    if detail.blocks.is_empty() {
        return Err(WhatsNewValidationError::new(format!(
            "`{field}.blocks` must contain at least one block"
        )));
    }
    if detail.blocks.len() > MAX_DETAIL_BLOCKS_PER_ITEM {
        return Err(WhatsNewValidationError::new(format!(
            "`{field}.blocks` has {} blocks (max {MAX_DETAIL_BLOCKS_PER_ITEM})",
            detail.blocks.len()
        )));
    }
    for (idx, block) in detail.blocks.iter().enumerate() {
        let block_field = format!("{field}.blocks[{idx}]");
        match block {
            WhatsNewDetailBlock::Text { content } => {
                validate_localized_text(
                    content,
                    &format!("{block_field}.content"),
                    MAX_DETAIL_TEXT_CHARS_EN,
                    MAX_DETAIL_TEXT_CHARS_CJK,
                    false,
                )?;
            }
            WhatsNewDetailBlock::Image {
                src,
                dark_src,
                zh_src,
                zh_dark_src,
                alt,
                caption,
                aspect_ratio,
                ..
            } => {
                validate_media_src(src, &format!("{block_field}.src"))?;
                if let Some(dark) = dark_src {
                    validate_media_src(dark, &format!("{block_field}.darkSrc"))?;
                }
                if let Some(zh) = zh_src {
                    validate_media_src(zh, &format!("{block_field}.zhSrc"))?;
                }
                if let Some(zh_dark) = zh_dark_src {
                    validate_media_src(zh_dark, &format!("{block_field}.zhDarkSrc"))?;
                }
                if let Some(alt_text) = alt {
                    validate_localized_text(
                        alt_text,
                        &format!("{block_field}.alt"),
                        MAX_DETAIL_CAPTION_CHARS_EN,
                        MAX_DETAIL_CAPTION_CHARS_CJK,
                        false,
                    )?;
                }
                if let Some(cap) = caption {
                    validate_localized_text(
                        cap,
                        &format!("{block_field}.caption"),
                        MAX_DETAIL_CAPTION_CHARS_EN,
                        MAX_DETAIL_CAPTION_CHARS_CJK,
                        false,
                    )?;
                }
                if let Some(ratio) = aspect_ratio
                    && parse_aspect_ratio_hint(ratio).is_none()
                {
                    return Err(WhatsNewValidationError::new(format!(
                        "`{block_field}.aspectRatio` `{ratio}` must be `auto` or `W:H` with ratio in 0.5..=3.5"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn validate_media_src(src: &str, field: &str) -> Result<(), WhatsNewValidationError> {
    let trimmed = src.trim();
    if trimmed.is_empty() || trimmed != src {
        return Err(WhatsNewValidationError::new(format!(
            "`{field}` must be a trimmed non-empty media source"
        )));
    }
    if trimmed.starts_with("https://") {
        let parsed = Url::parse(trimmed).map_err(|err| {
            WhatsNewValidationError::new(format!("`{field}` is not a valid HTTPS URL: {err}"))
        })?;
        if parsed.scheme() != "https" || parsed.host_str().is_none() {
            return Err(WhatsNewValidationError::new(format!(
                "`{field}` must use https:// with a valid host"
            )));
        }
        return Ok(());
    }
    if let Some(rel) = trimmed.strip_prefix("media/") {
        if rel.is_empty()
            || rel.starts_with('/')
            || rel.contains('\\')
            || rel
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err(WhatsNewValidationError::new(format!(
                "`{field}` has unsafe bundled media path `{trimmed}`"
            )));
        }
        let allowed_ext = [".png", ".jpg", ".jpeg", ".webp", ".gif", ".svg"]
            .iter()
            .any(|ext| rel.to_ascii_lowercase().ends_with(ext));
        if !allowed_ext {
            return Err(WhatsNewValidationError::new(format!(
                "`{field}` `{trimmed}` must use a supported image/animation extension (.png, .jpg, .jpeg, .webp, .gif, .svg)"
            )));
        }
        return Ok(());
    }
    if trimmed.starts_with("data:image/") {
        let allowed_prefix = [
            "data:image/png;",
            "data:image/jpeg;",
            "data:image/jpg;",
            "data:image/webp;",
            "data:image/gif;",
            "data:image/svg+xml;",
            "data:image/svg+xml,",
        ]
        .iter()
        .any(|prefix| trimmed.starts_with(prefix));
        if !allowed_prefix {
            return Err(WhatsNewValidationError::new(format!(
                "`{field}` uses an unsupported image data URI"
            )));
        }
        return Ok(());
    }
    Err(WhatsNewValidationError::new(format!(
        "`{field}` must start with `https://`, `media/`, or `data:image/`"
    )))
}

fn looks_like_animated_media_src(src: &str) -> bool {
    let lower = src.trim().to_ascii_lowercase();
    if lower.starts_with("data:image/gif") {
        return true;
    }
    let path_only = lower.split(['?', '#']).next().unwrap_or(&lower);
    path_only.ends_with(".gif")
}

/// Parses `"auto"` -> `Some(None)` or `"W:H"` -> `Some(Some(ratio))` if valid.
/// Returns `None` when invalid.
fn parse_aspect_ratio_hint(raw: &str) -> Option<Option<f32>> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("auto") {
        return Some(None);
    }
    let (w_str, h_str) = trimmed.split_once(':')?;
    let w: f32 = w_str.trim().parse().ok()?;
    let h: f32 = h_str.trim().parse().ok()?;
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let ratio = w / h;
    if !(0.5..=3.5).contains(&ratio) {
        return None;
    }
    Some(Some(ratio))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_text(en: &str, zh_cn: &str, zh_tw: Option<&str>) -> LocalizedText {
        LocalizedText {
            en: en.to_string(),
            zh_cn: Some(zh_cn.to_string()),
            zh_tw: zh_tw.map(str::to_string),
        }
    }

    fn sample_item(id: &str, surfaces: &[WhatsNewSurface]) -> WhatsNewItem {
        WhatsNewItem {
            id: id.to_string(),
            kind: WhatsNewItemKind::Highlight,
            surfaces: surfaces.to_vec(),
            title: sample_text("Feature title", "功能标题", Some("功能標題")),
            summary: sample_text("Short summary.", "简短功能说明。", Some("簡短功能說明。")),
            detail: None,
            action: None,
            requires_host_min_version: None,
            skip_if_feature_active: None,
        }
    }

    fn sample_entry(
        version: &str,
        presentation: WhatsNewPresentation,
        items: Vec<WhatsNewItem>,
    ) -> WhatsNewEntry {
        WhatsNewEntry {
            schema: WHATS_NEW_SCHEMA_VERSION,
            version: version.to_string(),
            presentation,
            items,
        }
    }

    fn default_input<'a>(
        surface: WhatsNewSurface,
        current_version: &'a str,
        last_seen_version: Option<&'a str>,
        dismissed: &'a BTreeSet<String>,
        active: &'a BTreeSet<String>,
    ) -> LaunchWhatsNewInput<'a> {
        LaunchWhatsNewInput {
            surface,
            current_version,
            build_kind: ReleaseBuildKind::from_version_str(current_version),
            show_after_update: true,
            is_fresh_install: false,
            last_seen_version,
            dismissed_tip_ids: dismissed,
            active_features: active,
        }
    }

    #[test]
    fn bundled_catalog_entries_are_valid_and_sorted() {
        assert!(
            !bundled_catalog::BUNDLED_WHATS_NEW_FILES.is_empty(),
            "expected at least one bundled whats-new file"
        );
        assert!(bundled_catalog::BUNDLED_WHATS_NEW_FILES.len() <= MAX_RETAINED_RELEASES);

        let mut prev_version: Option<Version> = None;
        for &(expected_version, raw_json) in bundled_catalog::BUNDLED_WHATS_NEW_FILES {
            let entry =
                parse_and_validate_entry(Some(expected_version), raw_json).unwrap_or_else(|err| {
                    panic!("invalid bundled whats-new `{expected_version}`: {err}")
                });
            let parsed = entry.parsed_version().expect("valid semver");
            if let Some(prev) = &prev_version {
                assert!(
                    parsed < *prev,
                    "bundled catalog must be strictly descending: {prev} vs {parsed}"
                );
            }
            prev_version = Some(parsed);
        }

        let catalog = bundled_entries();
        assert_eq!(
            catalog.len(),
            bundled_catalog::BUNDLED_WHATS_NEW_FILES.len()
        );
        assert!(catalog.iter().any(|entry| entry.version == "0.2.1"));
    }

    #[test]
    fn locale_fallback_ladder_covers_zh_variants_and_defaults_to_english() {
        let full = sample_text("English", "简体中文", Some("繁體中文"));
        assert_eq!(full.resolve("en"), "English");
        assert_eq!(full.resolve("en-US"), "English");
        assert_eq!(full.resolve("fr-FR"), "English");
        assert_eq!(full.resolve("zh"), "简体中文");
        assert_eq!(full.resolve("zh-CN"), "简体中文");
        assert_eq!(full.resolve("zh-Hans"), "简体中文");
        assert_eq!(full.resolve("zh-TW"), "繁體中文");
        assert_eq!(full.resolve("zh-HK"), "繁體中文");
        assert_eq!(full.resolve("zh-Hant"), "繁體中文");

        let no_tw = sample_text("English", "简体中文", None);
        assert_eq!(no_tw.resolve("zh-TW"), "简体中文");
        assert_eq!(no_tw.resolve("zh-CN"), "简体中文");

        let en_only = LocalizedText {
            en: "English".to_string(),
            zh_cn: Some("   ".to_string()),
            zh_tw: None,
        };
        assert_eq!(en_only.resolve("zh-CN"), "English");
        assert_eq!(en_only.resolve("zh-TW"), "English");
    }

    #[test]
    fn fresh_install_stays_silent_and_stamps_current_version() {
        let catalog = vec![sample_entry(
            "0.2.2",
            WhatsNewPresentation::Modal,
            vec![sample_item("bot-link", &[WhatsNewSurface::Desktop])],
        )];
        let empty = BTreeSet::new();
        let mut input = default_input(WhatsNewSurface::Desktop, "0.2.2", None, &empty, &empty);
        input.is_fresh_install = true;

        assert_eq!(
            evaluate_launch_whats_new(&catalog, &input),
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: Some("0.2.2".to_string()),
            }
        );
    }

    #[test]
    fn legacy_upgrade_without_watermark_shows_only_current_version() {
        let catalog = vec![
            sample_entry(
                "0.2.2",
                WhatsNewPresentation::Modal,
                vec![sample_item("new-in-022", &[WhatsNewSurface::Desktop])],
            ),
            sample_entry(
                "0.2.1",
                WhatsNewPresentation::Modal,
                vec![sample_item("old-in-021", &[WhatsNewSurface::Desktop])],
            ),
        ];
        let empty = BTreeSet::new();
        let input = default_input(WhatsNewSurface::Desktop, "0.2.2", None, &empty, &empty);

        let decision = evaluate_launch_whats_new(&catalog, &input);
        match decision {
            LaunchWhatsNewDecision::ShowModal {
                entries,
                since_version,
            } => {
                assert_eq!(since_version, None);
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].version, "0.2.2");
            }
            other => panic!("expected ShowModal for current version only, got {other:?}"),
        }
    }

    #[test]
    fn multi_version_upgrade_aggregates_and_picks_highest_presentation() {
        let catalog = vec![
            sample_entry(
                "0.2.4",
                WhatsNewPresentation::Subtle,
                vec![sample_item("fix-024", &[WhatsNewSurface::Desktop])],
            ),
            sample_entry(
                "0.2.3",
                WhatsNewPresentation::Modal,
                vec![sample_item("feat-023", &[WhatsNewSurface::Desktop])],
            ),
            sample_entry("0.2.2", WhatsNewPresentation::Silent, Vec::new()),
            sample_entry(
                "0.2.1",
                WhatsNewPresentation::Modal,
                vec![sample_item("seen-021", &[WhatsNewSurface::Desktop])],
            ),
        ];
        let empty = BTreeSet::new();
        let input = default_input(
            WhatsNewSurface::Desktop,
            "0.2.4",
            Some("0.2.1"),
            &empty,
            &empty,
        );

        let decision = evaluate_launch_whats_new(&catalog, &input);
        match decision {
            LaunchWhatsNewDecision::ShowModal {
                entries,
                since_version,
            } => {
                assert_eq!(since_version.as_deref(), Some("0.2.1"));
                let versions: Vec<&str> = entries.iter().map(|e| e.version.as_str()).collect();
                assert_eq!(versions, vec!["0.2.4", "0.2.3"]);
            }
            other => panic!("expected ShowModal, got {other:?}"),
        }
    }

    #[test]
    fn surface_filtering_silences_release_with_no_matching_surface_items() {
        let catalog = vec![sample_entry(
            "0.2.2",
            WhatsNewPresentation::Modal,
            vec![sample_item("desktop-only", &[WhatsNewSurface::Desktop])],
        )];
        let empty = BTreeSet::new();
        let input = default_input(
            WhatsNewSurface::Mobile,
            "0.2.2",
            Some("0.2.1"),
            &empty,
            &empty,
        );

        assert_eq!(
            evaluate_launch_whats_new(&catalog, &input),
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: Some("0.2.2".to_string()),
            }
        );
    }

    #[test]
    fn patch_release_returns_subtle_presentation() {
        let catalog = vec![sample_entry(
            "0.2.2",
            WhatsNewPresentation::Subtle,
            vec![sample_item("patch-fix", &[WhatsNewSurface::Desktop])],
        )];
        let empty = BTreeSet::new();
        let input = default_input(
            WhatsNewSurface::Desktop,
            "0.2.2",
            Some("0.2.1"),
            &empty,
            &empty,
        );

        match evaluate_launch_whats_new(&catalog, &input) {
            LaunchWhatsNewDecision::ShowSubtle {
                entries,
                since_version,
            } => {
                assert_eq!(since_version.as_deref(), Some("0.2.1"));
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].version, "0.2.2");
            }
            other => panic!("expected ShowSubtle, got {other:?}"),
        }
    }

    #[test]
    fn same_version_and_downgrade_stay_silent_and_watermark_is_monotonic() {
        let catalog = vec![sample_entry(
            "0.2.2",
            WhatsNewPresentation::Modal,
            vec![sample_item("feat-022", &[WhatsNewSurface::Desktop])],
        )];
        let empty = BTreeSet::new();

        let same = default_input(
            WhatsNewSurface::Desktop,
            "0.2.2",
            Some("0.2.2"),
            &empty,
            &empty,
        );
        assert_eq!(
            evaluate_launch_whats_new(&catalog, &same),
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: None,
            }
        );

        let downgraded = default_input(
            WhatsNewSurface::Desktop,
            "0.2.2",
            Some("0.2.3"),
            &empty,
            &empty,
        );
        assert_eq!(
            evaluate_launch_whats_new(&catalog, &downgraded),
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: None,
            }
        );

        assert_eq!(advance_seen_version(Some("0.2.3"), "0.2.2"), "0.2.3");
        assert_eq!(advance_seen_version(Some("0.2.1"), "0.2.3"), "0.2.3");
        assert_eq!(advance_seen_version(None, "0.2.1"), "0.2.1");
    }

    #[test]
    fn nightly_and_dev_builds_stay_silent_without_mutating_watermark() {
        let catalog = vec![sample_entry(
            "0.2.2",
            WhatsNewPresentation::Modal,
            vec![sample_item("feat-022", &[WhatsNewSurface::Desktop])],
        )];
        let empty = BTreeSet::new();

        let nightly = default_input(
            WhatsNewSurface::Desktop,
            "0.2.2-nightly.1.20261229",
            Some("0.2.1"),
            &empty,
            &empty,
        );
        assert_eq!(nightly.build_kind, ReleaseBuildKind::Nightly);
        assert_eq!(
            evaluate_launch_whats_new(&catalog, &nightly),
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: None,
            }
        );

        let dev = default_input(
            WhatsNewSurface::Desktop,
            "0.2.2-dev.1",
            Some("0.2.1"),
            &empty,
            &empty,
        );
        assert_eq!(dev.build_kind, ReleaseBuildKind::Development);
        assert_eq!(
            evaluate_launch_whats_new(&catalog, &dev),
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: None,
            }
        );
    }

    #[test]
    fn preference_disabled_silently_advances_watermark() {
        let catalog = vec![sample_entry(
            "0.2.2",
            WhatsNewPresentation::Modal,
            vec![sample_item("feat-022", &[WhatsNewSurface::Desktop])],
        )];
        let empty = BTreeSet::new();
        let mut input = default_input(
            WhatsNewSurface::Desktop,
            "0.2.2",
            Some("0.2.1"),
            &empty,
            &empty,
        );
        input.show_after_update = false;

        assert_eq!(
            evaluate_launch_whats_new(&catalog, &input),
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: Some("0.2.2".to_string()),
            }
        );
    }

    #[test]
    fn dismissed_tips_and_active_features_filter_launch_but_not_manual_history() {
        let mut tip = sample_item("frosted-tip", &[WhatsNewSurface::Desktop]);
        tip.kind = WhatsNewItemKind::Tip;
        tip.skip_if_feature_active = Some("sidebar_frosted_glass".to_string());
        let dismissed_item = sample_item("already-dismissed", &[WhatsNewSurface::Desktop]);

        let catalog = vec![sample_entry(
            "0.2.2",
            WhatsNewPresentation::Modal,
            vec![tip, dismissed_item],
        )];
        let dismissed = BTreeSet::from(["already-dismissed".to_string()]);
        let active = BTreeSet::from(["sidebar_frosted_glass".to_string()]);
        let input = default_input(
            WhatsNewSurface::Desktop,
            "0.2.2",
            Some("0.2.1"),
            &dismissed,
            &active,
        );

        assert_eq!(
            evaluate_launch_whats_new(&catalog, &input),
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: Some("0.2.2".to_string()),
            }
        );

        let manual = entries_up_to(&catalog, WhatsNewSurface::Desktop, "0.2.2");
        assert_eq!(manual.len(), 1);
        assert_eq!(manual[0].items.len(), 2);
    }

    #[test]
    fn host_upgrade_required_compares_semver_and_fails_quiet() {
        let mut item = sample_item("bot-link", &[WhatsNewSurface::Mobile]);
        item.requires_host_min_version = Some("0.2.2".to_string());

        assert_eq!(item.host_upgrade_required(Some("0.2.1")), Some("0.2.2"));
        assert_eq!(item.host_upgrade_required(Some("v0.2.1")), Some("0.2.2"));
        assert_eq!(item.host_upgrade_required(Some("0.2.2")), None);
        assert_eq!(item.host_upgrade_required(Some("0.3.0")), None);
        assert_eq!(item.host_upgrade_required(None), None);
        assert_eq!(item.host_upgrade_required(Some("not-a-version")), None);
    }

    #[test]
    fn split_expanded_and_folded_respects_default_limit() {
        let versions = ["0.2.4", "0.2.3", "0.2.2", "0.2.1"];
        let (expanded, folded) = split_expanded_and_folded(&versions, DEFAULT_EXPANDED_RELEASES);
        assert_eq!(expanded, &["0.2.4", "0.2.3"]);
        assert_eq!(folded, &["0.2.2", "0.2.1"]);

        let short = ["0.2.1"];
        let (expanded, folded) = split_expanded_and_folded(&short, DEFAULT_EXPANDED_RELEASES);
        assert_eq!(expanded, &["0.2.1"]);
        assert!(folded.is_empty());
    }

    #[test]
    fn validation_rejects_trailing_ellipsis_placeholders_empty_non_silent_and_overflow() {
        let bad_ellipsis = r#"{
            "schema": 1,
            "version": "0.2.2",
            "presentation": "modal",
            "items": [{
                "id": "bad-cta",
                "kind": "tip",
                "surfaces": ["desktop"],
                "title": { "en": "Title", "zh-CN": "标题" },
                "summary": { "en": "Summary", "zh-CN": "摘要" },
                "action": {
                    "kind": "open_plugins",
                    "label": { "en": "Open…", "zh-CN": "打开" }
                }
            }]
        }"#;
        assert!(parse_and_validate_entry(Some("0.2.2"), bad_ellipsis).is_err());

        let bad_empty_modal = r#"{
            "schema": 1,
            "version": "0.2.2",
            "presentation": "modal",
            "items": []
        }"#;
        assert!(parse_and_validate_entry(Some("0.2.2"), bad_empty_modal).is_err());

        let good_empty_silent = r#"{
            "schema": 1,
            "version": "0.2.2",
            "presentation": "silent",
            "items": []
        }"#;
        assert!(parse_and_validate_entry(Some("0.2.2"), good_empty_silent).is_ok());

        let bad_placeholder = r#"{
            "schema": 1,
            "version": "0.2.2",
            "presentation": "modal",
            "items": [{
                "id": "todo-item",
                "kind": "highlight",
                "surfaces": ["desktop"],
                "title": { "en": "TODO add title", "zh-CN": "标题" },
                "summary": { "en": "Summary", "zh-CN": "摘要" }
            }]
        }"#;
        assert!(parse_and_validate_entry(Some("0.2.2"), bad_placeholder).is_err());
    }

    #[test]
    fn preview_mode_and_release_notes_url_work() {
        assert_eq!(
            WhatsNewPreviewMode::parse_env("1"),
            Some(WhatsNewPreviewMode::Modal)
        );
        assert_eq!(
            WhatsNewPreviewMode::parse_env("subtle"),
            Some(WhatsNewPreviewMode::Subtle)
        );
        assert_eq!(
            WhatsNewPreviewMode::parse_env("multi"),
            Some(WhatsNewPreviewMode::Multi)
        );
        assert_eq!(WhatsNewPreviewMode::parse_env("0"), None);

        let preview = build_preview_decision(
            bundled_entries(),
            WhatsNewSurface::Desktop,
            "0.2.1",
            WhatsNewPreviewMode::Subtle,
        );
        assert!(matches!(preview, LaunchWhatsNewDecision::ShowSubtle { .. }));
        assert_eq!(preview.entries().len(), 1);

        assert_eq!(
            release_notes_url("0.2.1", ReleaseBuildKind::Stable),
            "https://github.com/vibex-ai/vibex/releases/tag/v0.2.1"
        );
        assert_eq!(
            release_notes_url("0.2.2-nightly.1.20261229", ReleaseBuildKind::Nightly),
            "https://github.com/vibex-ai/vibex-nightly/releases/tag/v0.2.2-nightly.1.20261229"
        );
    }

    #[test]
    fn detail_blocks_validate_text_static_and_animated_images() {
        let valid_json = r#"{
            "schema": 1,
            "version": "0.2.2",
            "presentation": "modal",
            "items": [{
                "id": "rich-feature",
                "kind": "highlight",
                "surfaces": ["desktop"],
                "title": { "en": "Rich preview", "zh-CN": "富媒体预览" },
                "summary": { "en": "Expand to see text, image, and GIF.", "zh-CN": "点击展开查看图文与动图。" },
                "detail": {
                    "blocks": [
                        {
                            "type": "text",
                            "content": {
                                "en": "Try **live themes** with instant preview.",
                                "zh-CN": "支持**实时主题试穿**，无需重启即可生效。"
                            }
                        },
                        {
                            "type": "image",
                            "src": "https://example.com/demo.gif",
                            "caption": { "en": "Live switch animation", "zh-CN": "实时切换动图演示" },
                            "aspectRatio": "16:9"
                        },
                        {
                            "type": "image",
                            "src": "media/0.2.2/overview.png",
                            "darkSrc": "media/0.2.2/overview-dark.png",
                            "animated": false,
                            "alt": { "en": "Overview", "zh-CN": "总览" },
                            "aspectRatio": "16:10"
                        }
                    ]
                }
            }]
        }"#;
        let entry = parse_and_validate_entry(Some("0.2.2"), valid_json).expect("valid detail");
        let item = &entry.items[0];
        assert!(item.has_detail());
        let detail = item.detail.as_ref().unwrap();
        assert!(detail.has_media());
        assert!(detail.has_animated_media());
        assert!(detail.blocks[1].is_animated_media());
        assert!(!detail.blocks[2].is_animated_media());
        assert!((detail.blocks[1].aspect_ratio_value() - (16.0 / 9.0)).abs() < 1e-4);
        assert!((detail.blocks[2].aspect_ratio_value() - 1.6).abs() < 1e-4);

        let bad_http_url = valid_json.replace(
            "https://example.com/demo.gif",
            "http://example.com/demo.gif",
        );
        assert!(parse_and_validate_entry(Some("0.2.2"), &bad_http_url).is_err());

        let bad_traversal = valid_json.replace("media/0.2.2/overview.png", "media/../secret.png");
        assert!(parse_and_validate_entry(Some("0.2.2"), &bad_traversal).is_err());

        let bad_ratio = valid_json.replace("\"16:10\"", "\"10:1\"");
        assert!(parse_and_validate_entry(Some("0.2.2"), &bad_ratio).is_err());
    }

    #[test]
    fn bundled_catalog_media_references_exist_and_resolve() {
        for entry in bundled_entries() {
            for item in &entry.items {
                let Some(detail) = &item.detail else { continue };
                for block in &detail.blocks {
                    if let WhatsNewDetailBlock::Image {
                        src,
                        dark_src,
                        zh_src,
                        zh_dark_src,
                        ..
                    } = block
                    {
                        for candidate in [
                            Some(src.as_str()),
                            dark_src.as_deref(),
                            zh_src.as_deref(),
                            zh_dark_src.as_deref(),
                        ]
                        .into_iter()
                        .flatten()
                        {
                            if candidate.starts_with("media/") {
                                assert!(
                                    bundled_whats_new_media(candidate).is_some(),
                                    "missing bundled media `{candidate}` referenced by `{}/{}`",
                                    entry.version,
                                    item.id
                                );
                            }
                        }
                        for (loc, dark) in [
                            ("en", false),
                            ("en", true),
                            ("zh-CN", false),
                            ("zh-CN", true),
                            ("zh-TW", false),
                            ("zh-TW", true),
                        ] {
                            let uri = block
                                .resolve_media_uri(loc, dark)
                                .expect("bundled media URI should resolve");
                            assert!(
                                uri.starts_with("data:image/") || uri.starts_with("https://"),
                                "unexpected URI for `{}/{}` ({loc}, dark={dark}): {uri}",
                                entry.version,
                                item.id
                            );
                        }
                    }
                }
            }
        }
    }
}
