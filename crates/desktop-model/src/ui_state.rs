use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use vibex_core::{
    AgentCommandSourceKind, AgentCommandTrigger, AgentId, AgentToolPreferences, MessageAttachment,
    PromptId, RuntimeAuthSource, RuntimeModelSelection, SessionRuntimeSelection,
};

use crate::{
    AgentSortStrategy, NewSessionLocation, SidebarHierarchyMode, SidebarOrganizationState,
    SidebarSessionSort, ThemeSelection,
};

pub const DESKTOP_UI_STATE_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_UI_STATE_WRITE_DELAY_MS: u64 = 200;
pub const MIN_UI_STATE_WRITE_DELAY_MS: u64 = 100;
pub const MAX_UI_STATE_WRITE_DELAY_MS: u64 = 300;
pub const DEFAULT_CORRUPT_BACKUP_LIMIT: usize = 3;
pub const RUNTIME_SELECTION_PREFERENCE_LIMIT: usize = 256;
pub const RUNTIME_MODEL_FAVORITE_LIMIT: usize = 256;
/// Agent + auth source + model triples whose use count is remembered. The
/// picker's ordering reads these counts; a bounded history keeps the UI-state
/// file from growing without limit.
pub const RUNTIME_SELECTION_USAGE_LIMIT: usize = 512;
pub const KEYBOARD_SHORTCUT_OVERRIDE_LIMIT: usize = 64;
/// Messages the persisted pre-send queue may hold. The queue is a handful of
/// messages the reader lined up, not a second message history.
pub const COMPOSER_QUEUE_LIMIT: usize = 64;
/// Attachments one queued message may carry. Matches the Composer's own bound
/// on an inline draft.
pub const COMPOSER_QUEUE_ATTACHMENT_LIMIT: usize = 32;
const COMPOSER_QUEUE_TEXT_MAX_CHARS: usize = 32_768;
const COMPOSER_QUEUE_ATTACHMENT_URI_MAX_CHARS: usize = 4_096;
/// Maximum number of saved Composer prompt drafts retained across scopes.
pub const COMPOSER_PROMPT_DRAFT_LIMIT: usize = 50;
/// Maximum character count retained per saved Composer prompt draft.
pub const COMPOSER_PROMPT_DRAFT_TEXT_MAX_CHARS: usize = 32_768;
/// Maximum attachment count retained per saved Composer prompt draft.
pub const COMPOSER_PROMPT_DRAFT_ATTACHMENT_LIMIT: usize = 32;
/// Maximum inline reference token count retained per saved Composer prompt draft.
pub const COMPOSER_PROMPT_DRAFT_TOKEN_LIMIT: usize = 128;
/// URI prefix referencing a managed content-addressed draft attachment file
/// under `<runtime-home>/draft-attachments/<sha256>.<ext>`.
pub const COMPOSER_DRAFT_BLOB_URI_PREFIX: &str = "vibex-draft-blob:";
/// Ceiling for an inline `data:` attachment URI persisted in the queue.
///
/// Matches the 10 MiB remote inline image budget (base64 expands by 4/3 plus
/// header). Slicing a `data:` URI mid-payload always corrupts the image bytes,
/// so over-budget `data:` URIs are dropped instead of truncated.
const COMPOSER_QUEUE_DATA_URI_MAX_CHARS: usize = 14 * 1024 * 1024;
/// Starred project directories offered as quick locations by the directory
/// picker. Small on purpose: the rail is a shortcut, not a history.
pub const PROJECT_DIRECTORY_FAVORITE_LIMIT: usize = 12;
/// Agent sessions whose multi-tab preview layout is remembered while another
/// session is selected. Bounded so a long session history cannot grow the
/// UI-state file without limit.
pub const SCOPED_LAYOUT_LIMIT: usize = 64;
/// Maximum number of dismissed What's New tip IDs persisted in desktop UI state.
pub const WHATS_NEW_DISMISSED_TIP_LIMIT: usize = 128;
/// How many runtime authorities may keep an ad-hoc split in
/// [`DesktopUiStateV1::session_split`].
pub const SESSION_SPLIT_AUTHORITY_LIMIT: usize = 32;
/// Hard ceiling for reading `desktop-ui-state.json` from disk. Any larger file
/// is treated as corrupt state so startup/recovery never allocates unbounded memory.
pub const MAX_UI_STATE_FILE_BYTES: u64 = 32 * 1024 * 1024;

static UI_STATE_TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Error)]
pub enum UiStateError {
    #[error("desktop UI state I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("desktop UI state JSON is invalid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("desktop UI state schema version {0} is unsupported")]
    UnsupportedVersion(u64),
    #[error("desktop UI state failed validation: {0}")]
    Validation(&'static str),
}

impl UiStateError {
    /// Return a bounded, stable category for command/diagnostic boundaries.
    /// The display string can contain paths, schema text, or user-controlled
    /// keys and must never be copied into release diagnostics.
    pub fn stable_code(&self) -> &'static str {
        match self {
            Self::Io(_) => "storage/desktop_ui_state_io",
            Self::Json(_) => "validation/desktop_ui_state_json_invalid",
            Self::UnsupportedVersion(_) => "validation/desktop_ui_state_version_unsupported",
            Self::Validation(_) => "validation/desktop_ui_state_invalid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    Light,
    Dark,
    #[default]
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LocaleMode {
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
    De,
    Fr,
    Es,
    PtBr,
    Ru,
    #[default]
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StartupDestination {
    #[default]
    RestoreWorkbench,
    NewSession,
}

/// What closing Vibex's main window does.
///
/// The two behaviours are a product decision rather than a boolean accident:
/// the window either goes away while the Agent keeps running in the system
/// tray, or closing it ends the application. Older state files spelled this
/// preference as a `closeToTray` boolean, which [`CloseBehavior`] still
/// decodes, so an explicit "quit directly" choice survives the rename.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloseBehavior {
    /// Closing the window hides it; Vibex keeps running in the system tray.
    #[default]
    RunInBackground,
    /// Closing the window ends the application.
    Quit,
}

impl CloseBehavior {
    pub const fn runs_in_background(self) -> bool {
        matches!(self, Self::RunInBackground)
    }

    pub const fn quits_on_close(self) -> bool {
        matches!(self, Self::Quit)
    }
}

impl<'de> Deserialize<'de> for CloseBehavior {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Legacy(bool),
            Named(Named),
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Named {
            RunInBackground,
            Quit,
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Legacy(close_to_tray) => {
                if close_to_tray {
                    Self::RunInBackground
                } else {
                    Self::Quit
                }
            }
            Wire::Named(Named::RunInBackground) => Self::RunInBackground,
            Wire::Named(Named::Quit) => Self::Quit,
        })
    }
}

/// Where the multi-tab preview panel opens.
///
/// The inline mode keeps the panel in the workbench column beside the
/// conversation, which is what a fresh install starts with; the window mode
/// gives it a window of its own so the tabs can be browsed and edited next to
/// the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PreviewWindowMode {
    #[default]
    Inline,
    Window,
}

impl PreviewWindowMode {
    pub const fn is_window(self) -> bool {
        matches!(self, Self::Window)
    }
}

/// How open tabs are arranged in an editor pane header.
///
/// The single-row mode keeps tabs on one horizontally scrollable strip, which
/// is what a fresh install starts with; the multi-row mode wraps tabs across
/// stacked rows so open tabs stay visible without horizontal scrolling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EditorTabDisplayMode {
    #[default]
    SingleRow,
    MultiRow,
}

impl EditorTabDisplayMode {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::SingleRow)
    }

    pub const fn is_multi_row(self) -> bool {
        matches!(self, Self::MultiRow)
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::SingleRow => Self::MultiRow,
            Self::MultiRow => Self::SingleRow,
        }
    }
}

/// Which key scopes the workbench state a session restores.
///
/// The right rail, the integrated panel, and the multi-tab preview are all
/// presentation state that belongs to a place, not to the runtime: the same
/// files, Git changes, and terminals can be looked at from several sessions.
/// This setting decides whether looking at them from another session continues
/// where the previous one left off or starts a separate view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceStateScope {
    /// Every session of one project checkout shares the state. Sessions in
    /// another worktree of the same project keep their own, because preview
    /// tabs and file-tree paths are relative to the checkout root.
    #[default]
    Project,
    /// Every session keeps its own state and restores it when it is selected
    /// again.
    Session,
    /// Every session of one session group shares the state. The group is a
    /// single Worktree, so preview tabs and file-tree paths stay meaningful
    /// across its panes; a session that belongs to no group — or that an
    /// ad-hoc split is showing, which may hold several Worktrees — keeps its
    /// workspace's state.
    Group,
}

impl WorkspaceStateScope {
    /// Whether the scope isolates each session.
    pub const fn is_session(self) -> bool {
        matches!(self, Self::Session)
    }

    /// Whether the scope shares state across one session group.
    pub const fn is_group(self) -> bool {
        matches!(self, Self::Group)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ComposerQueueSendMode {
    #[default]
    Automatic,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MessageSendKey {
    #[default]
    Enter,
    CommandEnter,
}

/// Controls where in a session the currently generated reasoning is shown.
///
/// The default keeps the existing compact experience: only the latest
/// in-flight reasoning is shown at the bottom of the turn. Timeline mode keeps
/// each reasoning run in its original position while still treating the
/// trailing run as live content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningDisplayMode {
    #[default]
    LatestAtBottom,
    Timeline,
}

/// Controls how an expanded reasoning body is drawn while it is still arriving.
///
/// `Full` renders every row the thought has produced, so a long thought grows
/// the timeline row as it streams. `Window` holds the body to a fixed-height
/// viewport on its newest rows instead: a thought that outgrows the window
/// pushes its oldest rows off the top rather than growing the row, which is the
/// shape the TUI draws a running thought in. A thought the Agent has finished
/// with is not streaming any more, so both modes render it in full — the window
/// is for content that is still moving, and the reader who expands a settled
/// thought asked to read all of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningExpansionMode {
    Full,
    #[default]
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerminalWorkingDirectory {
    #[default]
    CurrentWorktree,
    ProjectRoot,
    CurrentFile,
}

/// How the Composer's terminal button puts a terminal on screen.
///
/// `BottomPanel` slides a full-width panel in under the Composer and lifts the
/// input by the panel's height, which is what a fresh install starts with. The
/// `Composer` mode is the older single-surface behavior: the input itself is
/// replaced by the terminal until the reader goes back to the conversation.
/// How the new-session page will run the Agent it is about to create.
///
/// The choice is not a preference a session can change later: a terminal-mode
/// session is born in its PTY and stays there, because the Agent owns the
/// conversation inside it. That is why this lives on the draft rather than on a
/// created session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NewSessionTransport {
    /// Vibex drives the Agent over ACP and draws the structured timeline.
    #[default]
    Acp,
    /// The Agent CLI runs in a terminal and owns its own interface.
    Terminal,
}

impl NewSessionTransport {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Terminal)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerminalOpenMode {
    #[default]
    BottomPanel,
    Composer,
}

impl TerminalOpenMode {
    /// Whether the terminal takes the Composer's place instead of riding a
    /// panel under it.
    pub const fn replaces_composer(self) -> bool {
        matches!(self, Self::Composer)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SidebarProjectLogo {
    #[default]
    Boxes,
    Code,
    Terminal,
    Database,
    GitBranch,
    Hash,
    Book,
    Sparkles,
    Folder,
    Briefcase,
    Box,
    Globe,
    Server,
    Cpu,
    Layers,
    Braces,
    Rocket,
    Wrench,
    Gift,
    Chart,
    Palette,
    Gauge,
    Workflow,
    Package,
}

impl SidebarProjectLogo {
    pub const ALL: [Self; 24] = [
        Self::Boxes,
        Self::Code,
        Self::Terminal,
        Self::Database,
        Self::GitBranch,
        Self::Hash,
        Self::Book,
        Self::Sparkles,
        Self::Folder,
        Self::Briefcase,
        Self::Box,
        Self::Globe,
        Self::Server,
        Self::Cpu,
        Self::Layers,
        Self::Braces,
        Self::Rocket,
        Self::Wrench,
        Self::Gift,
        Self::Chart,
        Self::Palette,
        Self::Gauge,
        Self::Workflow,
        Self::Package,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SidebarProjectLogoColor {
    #[default]
    Neutral,
    Blue,
    Cyan,
    Green,
    Yellow,
    Orange,
    Red,
    Magenta,
}

impl SidebarProjectLogoColor {
    pub const ALL: [Self; 8] = [
        Self::Neutral,
        Self::Blue,
        Self::Cyan,
        Self::Green,
        Self::Yellow,
        Self::Orange,
        Self::Red,
        Self::Magenta,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SidebarProjectAppearance {
    pub logo: SidebarProjectLogo,
    pub color: SidebarProjectLogoColor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_logo_file: Option<String>,
}

impl SidebarProjectAppearance {
    /// The appearance a project row draws with until the reader chooses one.
    ///
    /// The temporary session project is the one project that is not a directory
    /// the reader picked as a project, so its row opens on its own mark — the
    /// green sparkle — instead of the neutral default a checkout starts on. A
    /// stored appearance always outranks this, which is why it is resolved here
    /// rather than written into the stored map: a write would freeze the
    /// default and a later choice could never fall back to it again.
    pub fn default_for(project: &vibex_core::ProjectRecord) -> Self {
        if project.is_temporary() {
            Self {
                logo: SidebarProjectLogo::Sparkles,
                color: SidebarProjectLogoColor::Green,
                custom_logo_file: None,
            }
        } else {
            Self::default()
        }
    }
}

pub fn sidebar_project_custom_logo_file_is_valid(file_name: &str) -> bool {
    let Some(digest) = file_name.strip_suffix(".png") else {
        return false;
    };
    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FontSetting {
    pub family: Option<String>,
    pub size: u16,
    pub weight: u16,
}

impl FontSetting {
    fn interface_default() -> Self {
        // DirectWrite on Windows rejects the bundled WOFF2 `Inter Variable`
        // faces; defaulting to `None` resolves to `.SystemUIFont` (Segoe UI /
        // Microsoft YaHei UI) instead of falling back to the bundled monospace
        // face. Non-Windows platforms continue to default to `Inter Variable`.
        #[cfg(target_os = "windows")]
        let family = None;
        #[cfg(not(target_os = "windows"))]
        let family = Some("Inter Variable".to_string());
        Self {
            family,
            size: 14,
            weight: 400,
        }
    }

    fn code_default() -> Self {
        Self {
            family: None,
            size: 13,
            weight: 400,
        }
    }

    fn normalize(&mut self, minimum_size: u16) {
        self.family = self
            .family
            .take()
            .map(|family| family.trim().chars().take(160).collect::<String>())
            .filter(|family| !family.is_empty());
        self.size = self.size.clamp(minimum_size, 24);
        self.weight = self.weight.clamp(100, 900);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceUiState {
    pub theme: ThemeMode,
    pub locale: LocaleMode,
    #[serde(default = "default_window_scale_percent")]
    pub window_scale_percent: u16,
    pub interface_font: FontSetting,
    pub code_font: FontSetting,
    pub reduced_motion: bool,
    /// Show the optional, locally rendered boss arena on the new-session home.
    #[serde(default = "default_show_home_arena")]
    pub show_home_arena: bool,
    /// Whether the workbench stops animating — and stops asking for the
    /// repaints those animations drive — while its window is not active.
    ///
    /// Off by default. The pause is a power optimization, and it costs the user
    /// something visible: a backgrounded window freezes mid-animation and looks
    /// stale the moment it is brought back, so it is a deliberate choice rather
    /// than an unconditional behavior.
    #[serde(default)]
    pub pause_inactive_animation: bool,
    pub high_contrast: bool,
    /// Independently selected light and dark palettes. An absent slot resolves
    /// to the catalog default for that appearance, so state written before
    /// theme selection existed keeps loading unchanged.
    #[serde(default)]
    pub theme_selection: ThemeSelection,
    /// A user image painted behind the workbench, in place of the theme's page
    /// color. Absent keeps the theme in charge of the whole window.
    #[serde(default)]
    pub background_image: BackgroundImageUiState,
    /// Give the docked left sidebar a translucent frosted-glass / acrylic
    /// surface (native vibrancy on macOS, DWM Acrylic on Windows 11, compositor
    /// blur on supported Linux Wayland desktops, and soft translucency
    /// elsewhere). Enabled by default. When a custom wallpaper is also
    /// configured, the sidebar renders over a frosted blurred pass of that
    /// wallpaper.
    #[serde(default = "default_sidebar_frosted_glass")]
    pub sidebar_frosted_glass: bool,
    /// Opacity of the frosted-glass left sidebar tint, in percent (`20..=95`).
    ///
    /// Lower values let more of the blurred desktop or wallpaper shine through
    /// the sidebar; higher values make the sidebar surface firmer.
    #[serde(default = "default_sidebar_frosted_glass_opacity_percent")]
    pub sidebar_frosted_glass_opacity_percent: u16,
    /// Draw the code font's programming ligatures in terminal surfaces.
    ///
    /// Off by default: a ligature collapses several cells' glyphs into one, and
    /// a program that aligns columns assumes the font draws them separately.
    #[serde(default)]
    pub terminal_ligatures: bool,
    /// How opaque the terminal's own background is, in percent.
    ///
    /// Below `100` the page (or the wallpaper) shows through the grid's fill,
    /// which is what makes a terminal read as a window over the workbench
    /// instead of a rectangle pasted onto it.
    #[serde(default = "default_terminal_opacity_percent")]
    pub terminal_opacity_percent: u16,
    /// Spatial surface hierarchy of the main workbench window: elevated rounded
    /// Sheet cards over a continuous Desk baseplate (default), or flush
    /// edge-to-edge tiled panes.
    #[serde(default, skip_serializing_if = "WorkspaceSurfaceStyle::is_default")]
    pub surface_style: WorkspaceSurfaceStyle,
}

/// Spatial surface hierarchy of the desktop workbench window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceSurfaceStyle {
    /// Flush edge-to-edge panes separated by 1 px hairlines.
    Tiled,
    /// Continuous Desk baseplate with elevated rounded Sheet cards.
    #[default]
    FloatingSheets,
}

impl WorkspaceSurfaceStyle {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::FloatingSheets)
    }

    pub const fn is_floating_sheets(self) -> bool {
        matches!(self, Self::FloatingSheets)
    }

    pub const fn is_tiled(self) -> bool {
        matches!(self, Self::Tiled)
    }
}

pub const SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT: u16 = 20;
pub const SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT: u16 = 95;
pub const SIDEBAR_FROSTED_GLASS_DEFAULT_OPACITY_PERCENT: u16 = 65;

const fn default_sidebar_frosted_glass() -> bool {
    true
}

const fn default_sidebar_frosted_glass_opacity_percent() -> u16 {
    SIDEBAR_FROSTED_GLASS_DEFAULT_OPACITY_PERCENT
}

const fn default_terminal_opacity_percent() -> u16 {
    100
}

/// How a user background image is fitted to the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundImageFit {
    /// Fill the window and crop the overflow — the default for photographs.
    #[default]
    Cover,
    /// Show the whole image inside the window, leaving the page color in the
    /// letterbox it cannot reach.
    Contain,
    /// Stretch the image to the window, which only suits artwork authored at
    /// the window's own aspect ratio.
    Fill,
}

impl BackgroundImageFit {
    pub const ALL: [Self; 3] = [Self::Cover, Self::Contain, Self::Fill];
}

/// The user's background image: a managed file name plus how it is painted.
///
/// Only a file name is stored, never an external path and never image bytes.
/// The image itself lives under the runtime home's background directory, so a
/// state file stays small, portable, and safe to decode. A stored name that is
/// not a content-addressed name in a supported format is dropped when the state
/// is normalized, and a file that has gone missing falls back to the theme's
/// page color at paint time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundImageUiState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default)]
    pub fit: BackgroundImageFit,
    /// How much of the theme's page color veils the image, in percent. Zero
    /// shows the image untouched; the ceiling keeps the text that reads over
    /// the surfaces above it on a legible field.
    #[serde(default = "default_background_image_dim_percent")]
    pub dim_percent: u16,
    /// Gaussian blur strength applied to a static wallpaper image, in percent
    /// (`0..=100`). Defaults to a light frosted pass (`15%`) that softens sharp
    /// detail behind text; `0` paints the image sharp.
    #[serde(default = "default_background_image_blur_percent")]
    pub blur_percent: u16,
}

impl Default for BackgroundImageUiState {
    fn default() -> Self {
        Self {
            file: None,
            fit: BackgroundImageFit::default(),
            dim_percent: default_background_image_dim_percent(),
            blur_percent: default_background_image_blur_percent(),
        }
    }
}

impl BackgroundImageUiState {
    /// Whether an image is configured. The file may still be missing on disk;
    /// the renderer treats that as no image rather than as an empty surface.
    pub fn is_configured(&self) -> bool {
        self.file.is_some()
    }

    fn normalize(&mut self) {
        self.file = self
            .file
            .take()
            .filter(|file_name| background_image_file_name_is_valid(file_name));
        self.dim_percent = self.dim_percent.clamp(
            BACKGROUND_IMAGE_MIN_DIM_PERCENT,
            BACKGROUND_IMAGE_MAX_DIM_PERCENT,
        );
        self.blur_percent = self.blur_percent.clamp(
            BACKGROUND_IMAGE_MIN_BLUR_PERCENT,
            BACKGROUND_IMAGE_MAX_BLUR_PERCENT,
        );
    }
}

fn default_background_image_dim_percent() -> u16 {
    40
}

const fn default_background_image_blur_percent() -> u16 {
    BACKGROUND_IMAGE_DEFAULT_BLUR_PERCENT
}

pub const BACKGROUND_IMAGE_MIN_DIM_PERCENT: u16 = 0;
/// The veil never becomes a full cover: at 100 percent the image would be
/// invisible while every surface stayed translucent for nothing.
pub const BACKGROUND_IMAGE_MAX_DIM_PERCENT: u16 = 90;
pub const BACKGROUND_IMAGE_MIN_BLUR_PERCENT: u16 = 0;
pub const BACKGROUND_IMAGE_DEFAULT_BLUR_PERCENT: u16 = 15;
pub const BACKGROUND_IMAGE_MAX_BLUR_PERCENT: u16 = 100;

/// The formats a background image may be stored in.
///
/// Exactly what the desktop image element decodes, minus SVG: a wallpaper is
/// written once at import and never re-parsed per frame, and a format the
/// renderer cannot read would import successfully and then paint nothing. The
/// order is the picker's filter order; `gif` and `webp` may be animations, which
/// the renderer loops.
pub const BACKGROUND_IMAGE_EXTENSIONS: [&str; 8] =
    ["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"];

/// Whether `file_name` is a content-addressed background image name.
///
/// The name is `<sha256>.<extension>`, with a lowercase hex digest and one of
/// [`BACKGROUND_IMAGE_EXTENSIONS`]. Anything else — a relative path, an absolute
/// path, a missing digest, an unsupported format — is rejected, so a state file
/// cannot point the renderer at an arbitrary file.
pub fn background_image_file_name_is_valid(file_name: &str) -> bool {
    let Some((digest, extension)) = file_name.rsplit_once('.') else {
        return false;
    };
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && BACKGROUND_IMAGE_EXTENSIONS.contains(&extension)
}

/// The AI Souls encounters this user has already won, and their best clear
/// times.
///
/// A victory is permanent: it unlocks the defeated guardian's reward effect —
/// the small companion that roams the strip above an Agent session's composer —
/// and that unlock is never taken back, so re-entering an encounter can only
/// ever add to this set. Guardians are stored by their canonical Agent key, the
/// same token a session's Agent id resolves to.
///
/// A clear time only ever improves: a slower win leaves the stored record
/// untouched, and the record is displayed in the duel's top-left clock so a
/// replay shows the pace to beat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArenaUiState {
    /// Canonical Agent keys whose guardian has been defeated at least once.
    #[serde(default)]
    pub unlocked: BTreeSet<String>,
    /// The fastest recorded win against each guardian, in milliseconds, keyed by
    /// the same canonical Agent key as `unlocked`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub best_times: BTreeMap<String, u64>,
}

/// The longest clear time a record may store. An encounter cannot plausibly run
/// for a day, so anything longer is corrupt state rather than a slow victory.
pub const ARENA_BEST_TIME_LIMIT_MS: u64 = 24 * 60 * 60 * 1_000;

impl ArenaUiState {
    /// Whether this guardian's reward effect is unlocked.
    pub fn is_unlocked(&self, guardian: &str) -> bool {
        self.unlocked.contains(guardian)
    }

    /// Records a victory. Returns whether the key was newly unlocked, so a
    /// caller only has to persist the state when something actually changed.
    pub fn unlock(&mut self, guardian: &str) -> bool {
        let guardian = guardian.trim();
        if guardian.is_empty() || guardian.chars().count() > 64 {
            return false;
        }
        self.unlocked.insert(guardian.to_string())
    }

    /// The fastest clear time recorded for this guardian, in milliseconds.
    pub fn best_time(&self, guardian: &str) -> Option<u64> {
        self.best_times.get(guardian.trim()).copied()
    }

    /// Offers a clear time for this guardian. Returns whether it became the new
    /// record, so a caller only has to persist the state when it changed.
    ///
    /// A record must be a positive, plausible duration; a slower or equal win
    /// never replaces the one already stored.
    pub fn record_best(&mut self, guardian: &str, millis: u64) -> bool {
        let guardian = guardian.trim();
        if guardian.is_empty()
            || guardian.chars().count() > 64
            || millis == 0
            || millis > ARENA_BEST_TIME_LIMIT_MS
        {
            return false;
        }
        if self
            .best_times
            .get(guardian)
            .is_some_and(|best| *best <= millis)
        {
            return false;
        }
        self.best_times.insert(guardian.to_string(), millis);
        true
    }

    fn normalize(&mut self) {
        // The same bound `unlock` enforces: Agent keys are short, so anything
        // longer than one is not a key this state ever wrote.
        self.unlocked = std::mem::take(&mut self.unlocked)
            .into_iter()
            .filter_map(|key| {
                let key = key.trim();
                (!key.is_empty() && key.chars().count() <= 64).then(|| key.to_string())
            })
            .take(16)
            .collect();
        self.best_times = std::mem::take(&mut self.best_times)
            .into_iter()
            .filter_map(|(key, millis)| {
                let key = key.trim();
                (!key.is_empty()
                    && key.chars().count() <= 64
                    && millis > 0
                    && millis <= ARENA_BEST_TIME_LIMIT_MS)
                    .then(|| (key.to_string(), millis))
            })
            .take(16)
            .collect();
    }
}

/// How the desktop runtime resolves the outbound route for its network work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NetworkProxyMode {
    /// Follow the operating system configuration and any proxy environment
    /// variables inherited by the process.
    #[default]
    System,
    /// Never use a proxy.
    Direct,
    /// Use [`NetworkProxyUiState::proxy_url`] and
    /// [`NetworkProxyUiState::bypass`].
    Custom,
}

/// Hosts a custom proxy must not be used for, unless the user replaces the
/// list. `localhost`, the loopback addresses, and `<local>` keep the desktop's
/// own runtime, relay, and preview traffic off the proxy by default.
pub const DEFAULT_NETWORK_PROXY_BYPASS: &str = "localhost,127.0.0.1,::1,<local>";

/// Local outbound network proxy preference for the desktop runtime.
///
/// The URL is normalized and validated by the native runtime before it is
/// applied to process environment or HTTP clients. Keeping this as a local
/// UI preference avoids syncing device-specific network credentials remotely.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "NetworkProxyUiStateWire")]
pub struct NetworkProxyUiState {
    pub mode: NetworkProxyMode,
    /// Retained while another mode is selected, so switching back to Custom
    /// does not lose the address the user configured.
    pub proxy_url: Option<String>,
    pub bypass: String,
}

impl Default for NetworkProxyUiState {
    fn default() -> Self {
        Self {
            mode: NetworkProxyMode::System,
            proxy_url: None,
            bypass: DEFAULT_NETWORK_PROXY_BYPASS.to_string(),
        }
    }
}

/// Persisted shape of [`NetworkProxyUiState`].
///
/// State written before proxy modes existed carried a single `enabled` toggle
/// and no `bypass` list, so both are decoded here and folded into the current
/// shape instead of silently dropping an enabled custom proxy.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NetworkProxyUiStateWire {
    #[serde(default)]
    mode: Option<NetworkProxyMode>,
    #[serde(default)]
    proxy_url: Option<String>,
    #[serde(default)]
    bypass: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
}

impl From<NetworkProxyUiStateWire> for NetworkProxyUiState {
    fn from(wire: NetworkProxyUiStateWire) -> Self {
        let mode = wire.mode.unwrap_or({
            if wire.enabled.unwrap_or(false) {
                NetworkProxyMode::Custom
            } else {
                NetworkProxyMode::System
            }
        });
        Self {
            mode,
            proxy_url: wire.proxy_url,
            bypass: wire
                .bypass
                .unwrap_or_else(|| DEFAULT_NETWORK_PROXY_BYPASS.to_string()),
        }
    }
}

impl fmt::Debug for NetworkProxyUiState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NetworkProxyUiState")
            .field("mode", &self.mode)
            .field("proxy_url", &self.proxy_url.as_ref().map(|_| "<redacted>"))
            .field("bypass", &self.bypass)
            .finish()
    }
}

impl Default for AppearanceUiState {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            locale: LocaleMode::System,
            window_scale_percent: default_window_scale_percent(),
            interface_font: FontSetting::interface_default(),
            code_font: FontSetting::code_default(),
            reduced_motion: false,
            show_home_arena: default_show_home_arena(),
            pause_inactive_animation: false,
            high_contrast: false,
            theme_selection: ThemeSelection::default(),
            background_image: BackgroundImageUiState::default(),
            sidebar_frosted_glass: default_sidebar_frosted_glass(),
            sidebar_frosted_glass_opacity_percent: default_sidebar_frosted_glass_opacity_percent(),
            terminal_ligatures: false,
            terminal_opacity_percent: default_terminal_opacity_percent(),
            surface_style: WorkspaceSurfaceStyle::default(),
        }
    }
}

fn default_show_home_arena() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchUiState {
    pub active_tab: String,
    pub selected_workspace_id: Option<String>,
    pub selected_session_id: Option<String>,
    #[serde(default)]
    pub selected_file_path: Option<String>,
    #[serde(default)]
    pub selected_git_path: Option<String>,
    pub sidebar_visible: bool,
    pub preview_visible: bool,
    pub right_rail_visible: bool,
    pub sidebar_width: f32,
    pub preview_width: f32,
    pub right_rail_width: f32,
    #[serde(default = "default_remember_layout")]
    pub remember_layout: bool,
    #[serde(default = "default_show_git_change_count")]
    pub show_git_change_count: bool,
    /// How the multi-tab preview panel opens: inline in the workbench column,
    /// or in a window of its own.
    #[serde(default)]
    pub preview_window_mode: PreviewWindowMode,
    /// Default arrangement for editor tabs: a single scrollable row or wrapped
    /// multi-row stacked tabs.
    #[serde(default, skip_serializing_if = "EditorTabDisplayMode::is_default")]
    pub editor_tab_display_mode: EditorTabDisplayMode,
    #[serde(default)]
    pub workspace_state_scope: WorkspaceStateScope,
    #[serde(default)]
    pub default_new_session_location: NewSessionLocation,
    /// Directories starred in the project-directory picker, most recently
    /// starred first. The picker offers them as quick locations beside the
    /// home and volume rows, so the list is bounded and de-duplicated rather
    /// than a full browse history.
    #[serde(default)]
    pub favorite_project_directories: Vec<String>,
    /// Whether the chat composer displays quick-reference suggestions and pills
    /// for `@pr`, `@issue`, `@ci`, and `#` while Repo Hub is enabled.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub repo_hub_composer_references: bool,
    /// Whether the Git side panel fetches and displays the active branch's
    /// pull-request status card while Repo Hub is enabled.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub repo_hub_git_branch_card: bool,
    /// Default landing tab when opening Repo Hub from the sidebar.
    #[serde(default, skip_serializing_if = "RepoHubDefaultTab::is_default")]
    pub repo_hub_default_tab: RepoHubDefaultTab,
    /// Last workspace explicitly viewed or selected inside Repo Hub so Repo Hub
    /// remains usable independently of active project sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_hub_workspace_id: Option<String>,
    /// Last Repo Hub scope, tab, filters, and clicked selections so restarts
    /// resume the exact view the user left off on.
    #[serde(default, skip_serializing_if = "RepoHubUiState::is_default")]
    pub repo_hub: RepoHubUiState,
    /// Display order of the `Projects | Bots` switcher at the top of the left
    /// sidebar when Bot mode is enabled.
    #[serde(default, skip_serializing_if = "SidebarModeTabOrder::is_default")]
    pub sidebar_mode_tab_order: SidebarModeTabOrder,
    /// Horizontal span of the docked bottom terminal panel.
    #[serde(default, skip_serializing_if = "BottomTerminalSpan::is_default")]
    pub bottom_terminal_span: BottomTerminalSpan,
    /// Whether Back / Forward history navigation buttons are shown in the top bar.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub topbar_show_history_buttons: bool,
    /// Whether active session capability pills (browser, computer, phone) are
    /// shown beside the title in the top bar.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub topbar_show_capability_pills: bool,
}

/// Horizontal span of the docked bottom terminal panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BottomTerminalSpan {
    /// Spans across the entire workspace to the right of the left sidebar.
    #[default]
    FullWorkspace,
    /// Docks beneath the main conversation column only, leaving right panels full-height.
    ConversationOnly,
}

impl BottomTerminalSpan {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::FullWorkspace)
    }

    pub const fn is_conversation_only(self) -> bool {
        matches!(self, Self::ConversationOnly)
    }
}

/// Display order of the `Projects | Bots` tab switcher at the top of the left
/// sidebar when Bot mode is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarModeTabOrder {
    /// Show Projects on the left and Bots on the right (default).
    #[default]
    ProjectsFirst,
    /// Show Bots on the left and Projects on the right.
    BotsFirst,
}

impl SidebarModeTabOrder {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::ProjectsFirst)
    }

    /// Returns the active tab index in the 2-item segmented switcher for the
    /// current `bot_mode` flag.
    pub const fn selected_index(self, bot_mode: bool) -> usize {
        match (self, bot_mode) {
            (Self::ProjectsFirst, false) | (Self::BotsFirst, true) => 0,
            (Self::ProjectsFirst, true) | (Self::BotsFirst, false) => 1,
        }
    }

    /// Maps a clicked tab index (`0` = left, `1` = right) to whether the click
    /// targets Bots mode (`Some(true)`) or Projects mode (`Some(false)`).
    pub const fn bot_mode_for_index(self, index: usize) -> Option<bool> {
        match (self, index) {
            (Self::ProjectsFirst, 0) | (Self::BotsFirst, 1) => Some(false),
            (Self::ProjectsFirst, 1) | (Self::BotsFirst, 0) => Some(true),
            _ => None,
        }
    }

    /// Whether the left sidebar opens on the Bots tab by default when Bot is
    /// enabled — whichever tab is placed first is displayed by default.
    pub const fn default_bot_mode(self, bot_enabled: bool) -> bool {
        bot_enabled && matches!(self, Self::BotsFirst)
    }
}

/// Default landing tab when opening Repo Hub without a specific target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoHubDefaultTab {
    #[default]
    ChangeRequests,
    Issues,
    CiRuns,
    Releases,
    Projects,
    Automation,
}

impl RepoHubDefaultTab {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::ChangeRequests)
    }
}

/// Last clicked top-level tab inside Repo Hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoHubActiveTab {
    ChangeRequests,
    Issues,
    CiRuns,
    Releases,
    Projects,
    Branches,
    Automation,
}

/// Last clicked PR quick-filter pill inside Repo Hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoHubPrQuickFilter {
    Mine,
    ReviewRequested,
    Draft,
}

/// Last clicked PR detail sub-tab inside Repo Hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoHubPrSubTab {
    #[default]
    Overview,
    Checks,
    Files,
}

impl RepoHubPrSubTab {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Overview)
    }
}

/// Last clicked CI list status filter pill inside Repo Hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoHubCiStatusFilter {
    #[default]
    All,
    Failing,
    Passing,
    Running,
}

impl RepoHubCiStatusFilter {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::All)
    }
}

/// Last clicked Automation activity filter pill inside Repo Hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoHubStewardActivityFilter {
    #[default]
    All,
    WaitingApproval,
    Failed,
    Done,
}

impl RepoHubStewardActivityFilter {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::All)
    }
}

const fn default_repo_hub_state_filter_str() -> &'static str {
    "open"
}

fn default_repo_hub_state_filter() -> String {
    default_repo_hub_state_filter_str().to_string()
}

fn is_default_repo_hub_state_filter(value: &str) -> bool {
    value == default_repo_hub_state_filter_str()
}

/// Persisted Repo Hub navigation, filter, and item-selection state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoHubUiState {
    #[serde(default, skip_serializing_if = "is_false")]
    pub all_projects_scope: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab: Option<RepoHubActiveTab>,
    #[serde(
        default = "default_repo_hub_state_filter",
        skip_serializing_if = "is_default_repo_hub_state_filter"
    )]
    pub state_filter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_filter: Option<RepoHubPrQuickFilter>,
    #[serde(default, skip_serializing_if = "RepoHubPrSubTab::is_default")]
    pub pr_sub_tab: RepoHubPrSubTab,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_pr_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_issue_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_ci_run_id: Option<u64>,
    #[serde(default, skip_serializing_if = "RepoHubCiStatusFilter::is_default")]
    pub ci_status_filter: RepoHubCiStatusFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_workflow_filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_release_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_board_id: Option<String>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub git_history_all_branches: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_history_branch_filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_commit_hash: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "RepoHubStewardActivityFilter::is_default"
    )]
    pub steward_activity_filter: RepoHubStewardActivityFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_pane_width: Option<f32>,
}

impl Default for RepoHubUiState {
    fn default() -> Self {
        Self {
            all_projects_scope: false,
            active_tab: None,
            state_filter: default_repo_hub_state_filter(),
            quick_filter: None,
            pr_sub_tab: RepoHubPrSubTab::default(),
            selected_pr_number: None,
            selected_issue_number: None,
            selected_ci_run_id: None,
            ci_status_filter: RepoHubCiStatusFilter::default(),
            ci_workflow_filter: None,
            selected_release_tag: None,
            selected_board_id: None,
            git_history_all_branches: true,
            git_history_branch_filter: None,
            selected_commit_hash: None,
            steward_activity_filter: RepoHubStewardActivityFilter::default(),
            list_pane_width: None,
        }
    }
}

impl RepoHubUiState {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn clear_workspace_selections(&mut self) {
        self.selected_pr_number = None;
        self.selected_issue_number = None;
        self.selected_ci_run_id = None;
        self.ci_workflow_filter = None;
        self.selected_release_tag = None;
        self.selected_board_id = None;
        self.git_history_all_branches = true;
        self.git_history_branch_filter = None;
        self.selected_commit_hash = None;
    }

    pub fn normalize(&mut self) {
        if !matches!(
            self.state_filter.as_str(),
            "open" | "merged" | "closed" | "all"
        ) {
            self.state_filter = default_repo_hub_state_filter();
        }
        if self.all_projects_scope && self.active_tab == Some(RepoHubActiveTab::Branches) {
            self.active_tab = Some(RepoHubActiveTab::ChangeRequests);
        }
        if self.active_tab == Some(RepoHubActiveTab::Issues) && self.state_filter == "merged" {
            self.state_filter = default_repo_hub_state_filter();
        }
        self.ci_workflow_filter = bounded_optional(self.ci_workflow_filter.take(), 256);
        self.selected_release_tag = bounded_optional(self.selected_release_tag.take(), 256);
        self.selected_board_id = bounded_optional(self.selected_board_id.take(), 256);
        self.git_history_branch_filter =
            bounded_optional(self.git_history_branch_filter.take(), 256);
        if self.git_history_all_branches {
            self.git_history_branch_filter = None;
        } else if self.git_history_branch_filter.is_none() {
            self.git_history_all_branches = true;
        }
        self.selected_commit_hash = bounded_optional(self.selected_commit_hash.take(), 128);
        self.list_pane_width = self
            .list_pane_width
            .filter(|w| w.is_finite())
            .map(|w| w.clamp(260.0, 440.0));
    }
}

impl Default for WorkbenchUiState {
    fn default() -> Self {
        Self {
            active_tab: "agent".to_string(),
            selected_workspace_id: None,
            selected_session_id: None,
            selected_file_path: None,
            selected_git_path: None,
            sidebar_visible: true,
            preview_visible: false,
            right_rail_visible: false,
            sidebar_width: 320.0,
            preview_width: 520.0,
            right_rail_width: 336.0,
            remember_layout: default_remember_layout(),
            show_git_change_count: default_show_git_change_count(),
            preview_window_mode: PreviewWindowMode::default(),
            editor_tab_display_mode: EditorTabDisplayMode::default(),
            workspace_state_scope: WorkspaceStateScope::default(),
            default_new_session_location: NewSessionLocation::CurrentCheckout,
            favorite_project_directories: Vec::new(),
            repo_hub_composer_references: true,
            repo_hub_git_branch_card: true,
            repo_hub_default_tab: RepoHubDefaultTab::default(),
            repo_hub_workspace_id: None,
            repo_hub: RepoHubUiState::default(),
            sidebar_mode_tab_order: SidebarModeTabOrder::default(),
            bottom_terminal_span: BottomTerminalSpan::default(),
            topbar_show_history_buttons: true,
            topbar_show_capability_pills: true,
        }
    }
}

const fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

const fn default_remember_layout() -> bool {
    true
}

const fn default_show_git_change_count() -> bool {
    true
}

/// Which runtime instances the left sidebar displays.
///
/// Decoupled from the focal workbench authority (`active_authority`): switching
/// between `All` and `Online` never disturbs the active conversation or editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SidebarRuntimeScope {
    /// Display one specific runtime (`"local"` or a registered remote id).
    /// Suppresses per-instance section headers for zero visual overhead.
    Single {
        #[serde(rename = "runtimeId", alias = "runtime_id")]
        runtime_id: String,
    },
    /// Display every registered runtime (online live mirrors + offline caches).
    All,
    /// Display local plus all currently online remote runtimes.
    Online,
}

impl Default for SidebarRuntimeScope {
    fn default() -> Self {
        Self::Single {
            runtime_id: SidebarUiState::LOCAL_AUTHORITY.to_string(),
        }
    }
}

impl SidebarRuntimeScope {
    pub fn single(runtime_id: impl Into<String>) -> Self {
        let id = runtime_id.into();
        let trimmed = id.trim();
        Self::Single {
            runtime_id: if trimmed.is_empty() {
                SidebarUiState::LOCAL_AUTHORITY.to_string()
            } else {
                trimmed.to_string()
            },
        }
    }

    pub fn is_default_local(&self) -> bool {
        matches!(self, Self::Single { runtime_id } if runtime_id == SidebarUiState::LOCAL_AUTHORITY)
    }

    pub fn is_single(&self) -> bool {
        matches!(self, Self::Single { .. })
    }

    pub fn is_aggregated(&self) -> bool {
        matches!(self, Self::All | Self::Online)
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }

    pub fn is_online(&self) -> bool {
        matches!(self, Self::Online)
    }

    pub fn single_runtime_id(&self) -> Option<&str> {
        match self {
            Self::Single { runtime_id } => Some(runtime_id.as_str()),
            Self::All | Self::Online => None,
        }
    }
}

/// How multi-instance (`All` / `Online`) projects and sessions are arranged in
/// the left sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SidebarMultiInstanceLayout {
    /// Stack every visible instance vertically as collapsible sections.
    Grouped,
    /// Show a horizontal scrollable instance switcher strip above one
    /// instance's full project/session tree at a time.
    #[default]
    Tabs,
}

impl SidebarMultiInstanceLayout {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Tabs)
    }

    pub const fn is_grouped(&self) -> bool {
        matches!(self, Self::Grouped)
    }

    pub const fn is_tabs(&self) -> bool {
        matches!(self, Self::Tabs)
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::Grouped => Self::Tabs,
            Self::Tabs => Self::Grouped,
        }
    }
}

/// Reorderable top-level navigation entries below the sidebar instance
/// switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarTopNavItem {
    NewSession,
    ConfigCenter,
    UsageStatistics,
    RepoHub,
    Workflows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTopNavMoveAction {
    MoveUp,
    MoveDown,
    MoveToTop,
    MoveToBottom,
    ResetDefault,
}

impl SidebarTopNavItem {
    pub const DEFAULT_ORDER: [Self; 5] = [
        Self::NewSession,
        Self::ConfigCenter,
        Self::UsageStatistics,
        Self::RepoHub,
        Self::Workflows,
    ];

    pub fn normalize_order(order: &[Self]) -> Vec<Self> {
        let mut normalized = Vec::with_capacity(Self::DEFAULT_ORDER.len());
        for &item in order {
            if !normalized.contains(&item) {
                normalized.push(item);
            }
        }
        for item in Self::DEFAULT_ORDER {
            if !normalized.contains(&item) {
                normalized.push(item);
            }
        }
        normalized
    }

    pub fn is_default_order(order: &[Self]) -> bool {
        order.is_empty() || Self::normalize_order(order).as_slice() == Self::DEFAULT_ORDER
    }

    pub fn reorder_item(order: &[Self], dragged: Self, target: Self, after: bool) -> Vec<Self> {
        let mut next = Self::normalize_order(order);
        if dragged == target {
            return next;
        }
        let Some(from_idx) = next.iter().position(|&item| item == dragged) else {
            return next;
        };
        let moved = next.remove(from_idx);
        let Some(target_idx) = next.iter().position(|&item| item == target) else {
            next.push(moved);
            return next;
        };
        next.insert(target_idx + usize::from(after), moved);
        next
    }

    pub fn move_visible_item(
        order: &[Self],
        visible: &[Self],
        item: Self,
        action: SidebarTopNavMoveAction,
    ) -> Vec<Self> {
        let current = Self::normalize_order(order);
        if action == SidebarTopNavMoveAction::ResetDefault {
            return Self::DEFAULT_ORDER.to_vec();
        }
        let Some(vis_idx) = visible.iter().position(|&candidate| candidate == item) else {
            return current;
        };
        match action {
            SidebarTopNavMoveAction::MoveUp => {
                if vis_idx == 0 {
                    current
                } else {
                    Self::reorder_item(&current, item, visible[vis_idx - 1], false)
                }
            }
            SidebarTopNavMoveAction::MoveDown => {
                if vis_idx + 1 >= visible.len() {
                    current
                } else {
                    Self::reorder_item(&current, item, visible[vis_idx + 1], true)
                }
            }
            SidebarTopNavMoveAction::MoveToTop => {
                if vis_idx == 0 {
                    current
                } else {
                    Self::reorder_item(&current, item, visible[0], false)
                }
            }
            SidebarTopNavMoveAction::MoveToBottom => {
                if vis_idx + 1 >= visible.len() {
                    current
                } else {
                    Self::reorder_item(&current, item, visible[visible.len() - 1], true)
                }
            }
            SidebarTopNavMoveAction::ResetDefault => Self::DEFAULT_ORDER.to_vec(),
        }
    }
}

/// Organization of global navigation entries and directory trees in the left
/// sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarLayoutStyle {
    /// Labeled navigation rows stacked above the Projects / Bots tree.
    #[default]
    Classic,
    /// Narrow vertical icon rail on the far left beside an independently
    /// collapsible directory tree panel.
    ActivityRail,
    /// Single-column sidebar with a compact horizontal icon dock at the top.
    CompactDock,
}

impl SidebarLayoutStyle {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Classic)
    }

    pub const fn is_activity_rail(self) -> bool {
        matches!(self, Self::ActivityRail)
    }

    pub const fn is_compact_dock(self) -> bool {
        matches!(self, Self::CompactDock)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarUiState {
    pub project_order: Vec<String>,
    pub session_order: Vec<String>,
    /// Wall-clock (ms) of the last manual session arrangement. A session in
    /// `session_order` whose last activity predates this anchor renders at its
    /// manual position; anything active after it sorts by recency again. The
    /// serde default (`0`) promotes every persisted entry, so legacy state
    /// degrades to pure recency until the next deliberate arrangement.
    #[serde(default)]
    pub session_order_anchored_at_ms: i64,
    /// How the session rows inside each project are ordered.
    ///
    /// Pinned sessions stay in their own band above the sorted rows. Legacy
    /// state without this field opens in [`SidebarSessionSort::Created`],
    /// which is the desktop's default.
    #[serde(default, skip_serializing_if = "SidebarSessionSort::is_created")]
    pub session_sort: SidebarSessionSort,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workspace_order: BTreeMap<String, Vec<String>>,
    pub pinned_session_ids: BTreeSet<String>,
    /// Delegated-ownership branches the user closed.
    ///
    /// Expansion is client navigation state, parked with its runtime authority.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub collapsed_delegated_session_ids: BTreeSet<String>,
    pub collapsed_project_ids: BTreeSet<String>,
    #[serde(default)]
    pub collapsed_workspace_ids: BTreeSet<String>,
    #[serde(default)]
    pub hierarchy_mode: SidebarHierarchyMode,
    #[serde(default)]
    pub project_location_preferences: BTreeMap<String, NewSessionLocation>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub project_appearances: BTreeMap<String, SidebarProjectAppearance>,
    /// Desktop-only display overrides for managed Worktree rows. The Git
    /// branch/path remains authoritative; this map only stores the sidebar
    /// title chosen by the user.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub worktree_titles: BTreeMap<String, String>,
    #[serde(default)]
    pub organization: SidebarOrganizationState,
    /// Runtime authority that owns the arrangement in the fields above.
    /// `None` means the embedded runtime ([`SidebarUiState::LOCAL_AUTHORITY`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrangement_authority: Option<String>,
    /// Arrangements parked for the other runtime authorities, keyed by
    /// authority. Nothing here is rendered; a parked arrangement is restored
    /// when the client returns to that authority.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authority_arrangements: BTreeMap<String, SidebarAuthorityArrangement>,
    /// Active multi-instance filter for the left sidebar. Legacy state without
    /// this field opens in `Single { runtime_id: "local" }`.
    #[serde(default, skip_serializing_if = "SidebarRuntimeScope::is_default_local")]
    pub runtime_scope: SidebarRuntimeScope,
    /// Multi-instance sidebar presentation: stacked collapsible sections or a
    /// horizontal instance switcher strip above a single tree.
    #[serde(
        default,
        skip_serializing_if = "SidebarMultiInstanceLayout::is_default"
    )]
    pub multi_instance_layout: SidebarMultiInstanceLayout,
    /// User-customized display order of instances in aggregated sidebar mode.
    /// Unlisted runtimes append in registration order (with `"local"` first if
    /// not yet explicitly placed).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtime_order: Vec<String>,
    /// Runtime ids collapsed in aggregated sidebar mode.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub collapsed_runtime_ids: BTreeSet<String>,
    /// Layout organization of the left sidebar (`Classic`, `ActivityRail`, or `CompactDock`).
    #[serde(default, skip_serializing_if = "SidebarLayoutStyle::is_default")]
    pub layout_style: SidebarLayoutStyle,
    /// User-customized order of the top navigation rows below the instance
    /// switcher. Empty means [`SidebarTopNavItem::DEFAULT_ORDER`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top_nav_order: Vec<SidebarTopNavItem>,
    /// Navigation entries hidden from the left sidebar / activity rail.
    /// Synchronized bidirectionally with `repo_hub_sidebar_disabled` for
    /// [`SidebarTopNavItem::RepoHub`].
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub top_nav_hidden: BTreeSet<SidebarTopNavItem>,
    /// Whether the user hid the Repo Hub navigation item from the left sidebar
    /// (re-enableable in Settings -> Layout or Workspace -> Repo Hub).
    #[serde(default, skip_serializing_if = "is_false")]
    pub repo_hub_sidebar_disabled: bool,
    /// Whether hovering the sidebar toggle (or activity rail domain icons)
    /// while the sidebar is collapsed reveals a floating peek panel.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub hover_peek_enabled: bool,
    /// Automatically reveal and scroll to the active session in the sidebar
    /// when switching sessions or focused split panes.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub auto_follow_active_session: bool,
    /// Display relative / recent activity timestamps on idle session rows.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_session_activity_time: bool,
    /// Automatically collapse the inner directory panel in `ActivityRail` mode
    /// while viewing full-stage pages (Config Center, Usage, Repo Hub, Workflows).
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_collapse_on_stage_page: bool,
}

impl Default for SidebarUiState {
    fn default() -> Self {
        Self {
            project_order: Vec::new(),
            session_order: Vec::new(),
            session_order_anchored_at_ms: 0,
            session_sort: SidebarSessionSort::default(),
            workspace_order: BTreeMap::new(),
            pinned_session_ids: BTreeSet::new(),
            collapsed_delegated_session_ids: BTreeSet::new(),
            collapsed_project_ids: BTreeSet::new(),
            collapsed_workspace_ids: BTreeSet::new(),
            hierarchy_mode: SidebarHierarchyMode::default(),
            project_location_preferences: BTreeMap::new(),
            project_appearances: BTreeMap::new(),
            worktree_titles: BTreeMap::new(),
            organization: SidebarOrganizationState::default(),
            arrangement_authority: None,
            authority_arrangements: BTreeMap::new(),
            runtime_scope: SidebarRuntimeScope::default(),
            multi_instance_layout: SidebarMultiInstanceLayout::default(),
            runtime_order: Vec::new(),
            collapsed_runtime_ids: BTreeSet::new(),
            layout_style: SidebarLayoutStyle::default(),
            top_nav_order: Vec::new(),
            top_nav_hidden: BTreeSet::new(),
            repo_hub_sidebar_disabled: false,
            hover_peek_enabled: true,
            auto_follow_active_session: true,
            show_session_activity_time: true,
            auto_collapse_on_stage_page: false,
        }
    }
}

/// The sidebar arrangement owned by one runtime authority.
///
/// Ordering and folder ids only mean something inside the runtime that produced
/// them: a project id from a paired server does not exist in the embedded
/// runtime, and vice versa.  Keeping one arrangement per authority is what
/// allows a client to alternate between its embedded runtime and a paired
/// server without the reconcile pass of one authority deleting the other
/// authority's order and folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SidebarAuthorityArrangement {
    #[serde(default)]
    pub project_order: Vec<String>,
    #[serde(default)]
    pub session_order: Vec<String>,
    #[serde(default)]
    pub session_order_anchored_at_ms: i64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workspace_order: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub pinned_session_ids: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub collapsed_delegated_session_ids: BTreeSet<String>,
    #[serde(default)]
    pub collapsed_project_ids: BTreeSet<String>,
    #[serde(default)]
    pub collapsed_workspace_ids: BTreeSet<String>,
    #[serde(default)]
    pub project_location_preferences: BTreeMap<String, NewSessionLocation>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub project_appearances: BTreeMap<String, SidebarProjectAppearance>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub worktree_titles: BTreeMap<String, String>,
    #[serde(default)]
    pub organization: SidebarOrganizationState,
}

impl SidebarAuthorityArrangement {
    pub fn is_empty(&self) -> bool {
        self.project_order.is_empty()
            && self.session_order.is_empty()
            && self.workspace_order.is_empty()
            && self.pinned_session_ids.is_empty()
            && self.collapsed_delegated_session_ids.is_empty()
            && self.collapsed_project_ids.is_empty()
            && self.collapsed_workspace_ids.is_empty()
            && self.project_location_preferences.is_empty()
            && self.project_appearances.is_empty()
            && self.worktree_titles.is_empty()
            && self.organization.folders.is_empty()
            && self.organization.placements.is_empty()
            && self.organization.collapsed_folder_ids.is_empty()
            && self.organization.groups.is_empty()
    }
}

impl SidebarUiState {
    /// Authority key for the runtime embedded in this client.
    pub const LOCAL_AUTHORITY: &'static str = "local";
    /// How many other authorities a client remembers arrangements for.
    pub const AUTHORITY_ARRANGEMENT_LIMIT: usize = 64;

    /// Returns `available_ids` sorted according to `runtime_order`.
    ///
    /// When `runtime_order` does not mention `"local"`, `"local"` defaults to
    /// the first slot so the user's machine leads until explicitly dragged.
    pub fn ordered_runtime_ids(&self, available_ids: &[String]) -> Vec<String> {
        let mut available_set = BTreeSet::new();
        for id in available_ids {
            available_set.insert(id.as_str());
        }
        let mut ordered = Vec::with_capacity(available_ids.len());
        let mut placed = BTreeSet::new();

        let local_explicitly_ordered = self
            .runtime_order
            .iter()
            .any(|id| id == Self::LOCAL_AUTHORITY);
        if !local_explicitly_ordered && available_set.contains(Self::LOCAL_AUTHORITY) {
            ordered.push(Self::LOCAL_AUTHORITY.to_string());
            placed.insert(Self::LOCAL_AUTHORITY);
        }

        for id in &self.runtime_order {
            if available_set.contains(id.as_str()) && placed.insert(id.as_str()) {
                ordered.push(id.clone());
            }
        }
        for id in available_ids {
            if placed.insert(id.as_str()) {
                ordered.push(id.clone());
            }
        }
        ordered
    }

    /// Reorders `dragged_id` relative to `target_id` in `runtime_order`.
    pub fn reorder_runtime(
        &mut self,
        dragged_id: &str,
        target_id: &str,
        available_ids: &[String],
    ) -> bool {
        if dragged_id == target_id {
            return false;
        }
        let mut ordered = self.ordered_runtime_ids(available_ids);
        let Some(from_idx) = ordered.iter().position(|id| id == dragged_id) else {
            return false;
        };
        let Some(to_idx) = ordered.iter().position(|id| id == target_id) else {
            return false;
        };
        let moved = ordered.remove(from_idx);
        ordered.insert(to_idx, moved);
        if self.runtime_order == ordered {
            return false;
        }
        self.runtime_order = ordered;
        true
    }

    /// Reorders `dragged_id` immediately before (`after == false`) or after
    /// (`after == true`) `target_id` in `runtime_order`.
    pub fn reorder_runtime_relative(
        &mut self,
        dragged_id: &str,
        target_id: &str,
        after: bool,
        available_ids: &[String],
    ) -> bool {
        if dragged_id == target_id {
            return false;
        }
        let before = self.ordered_runtime_ids(available_ids);
        let mut ordered = before.clone();
        let Some(from_idx) = ordered.iter().position(|id| id == dragged_id) else {
            return false;
        };
        let moved = ordered.remove(from_idx);
        let Some(target_idx) = ordered.iter().position(|id| id == target_id) else {
            return false;
        };
        let insert_idx = target_idx + usize::from(after);
        ordered.insert(insert_idx, moved);
        if ordered == before {
            return false;
        }
        self.runtime_order = ordered;
        true
    }

    /// Moves `runtime_id` to the first slot in `runtime_order`.
    pub fn move_runtime_to_front(&mut self, runtime_id: &str, available_ids: &[String]) -> bool {
        let mut ordered = self.ordered_runtime_ids(available_ids);
        let Some(from_idx) = ordered.iter().position(|id| id == runtime_id) else {
            return false;
        };
        if from_idx == 0 {
            return false;
        }
        let moved = ordered.remove(from_idx);
        ordered.insert(0, moved);
        self.runtime_order = ordered;
        true
    }

    pub fn is_runtime_collapsed(&self, runtime_id: &str) -> bool {
        self.collapsed_runtime_ids.contains(runtime_id)
    }

    pub fn toggle_runtime_collapsed(&mut self, runtime_id: &str) -> bool {
        let trimmed = runtime_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        if self.collapsed_runtime_ids.contains(trimmed) {
            self.collapsed_runtime_ids.remove(trimmed);
            false
        } else {
            self.collapsed_runtime_ids.insert(trimmed.to_string());
            true
        }
    }

    pub fn normalize_multi_instance_fields(&mut self) {
        if let SidebarRuntimeScope::Single { runtime_id } = &mut self.runtime_scope {
            let trimmed = runtime_id.trim();
            if trimmed.is_empty() {
                *runtime_id = Self::LOCAL_AUTHORITY.to_string();
            } else if trimmed.len() > 128 {
                *runtime_id = trimmed.chars().take(128).collect();
            } else if trimmed.len() != runtime_id.len() {
                *runtime_id = trimmed.to_string();
            }
        }
        normalize_bounded_ids(
            &mut self.runtime_order,
            128,
            Self::AUTHORITY_ARRANGEMENT_LIMIT,
        );
        normalize_set(
            &mut self.collapsed_runtime_ids,
            Self::AUTHORITY_ARRANGEMENT_LIMIT,
        );
    }

    pub fn normalize_top_nav_fields(&mut self) {
        if SidebarTopNavItem::is_default_order(&self.top_nav_order) {
            self.top_nav_order.clear();
        } else {
            self.top_nav_order = SidebarTopNavItem::normalize_order(&self.top_nav_order);
        }
        if self.repo_hub_sidebar_disabled {
            self.top_nav_hidden.insert(SidebarTopNavItem::RepoHub);
        } else if self.top_nav_hidden.contains(&SidebarTopNavItem::RepoHub) {
            self.repo_hub_sidebar_disabled = true;
        }
    }

    pub fn is_top_nav_item_hidden(&self, item: SidebarTopNavItem) -> bool {
        self.top_nav_hidden.contains(&item)
            || (item == SidebarTopNavItem::RepoHub && self.repo_hub_sidebar_disabled)
    }

    pub fn set_top_nav_item_hidden(&mut self, item: SidebarTopNavItem, hidden: bool) -> bool {
        let was_hidden = self.is_top_nav_item_hidden(item);
        if hidden {
            self.top_nav_hidden.insert(item);
        } else {
            self.top_nav_hidden.remove(&item);
        }
        if item == SidebarTopNavItem::RepoHub {
            self.repo_hub_sidebar_disabled = hidden;
        }
        was_hidden != hidden
    }

    pub fn is_top_nav_default(&self) -> bool {
        SidebarTopNavItem::is_default_order(&self.top_nav_order)
            && self.top_nav_hidden.is_empty()
            && !self.repo_hub_sidebar_disabled
    }

    pub fn reset_top_nav_customization(&mut self) -> bool {
        let changed = !self.is_top_nav_default();
        self.top_nav_order.clear();
        self.top_nav_hidden.clear();
        self.repo_hub_sidebar_disabled = false;
        changed
    }

    /// Authority whose arrangement is currently loaded into the live fields.
    pub fn active_authority(&self) -> &str {
        self.arrangement_authority
            .as_deref()
            .unwrap_or(Self::LOCAL_AUTHORITY)
    }

    /// Parks the live arrangement under the active authority and restores the
    /// arrangement remembered for `authority`.
    pub fn switch_authority(&mut self, authority: &str) {
        let authority = authority.trim();
        if authority.is_empty() || self.active_authority() == authority {
            return;
        }
        let previous = self.active_authority().to_string();
        let live = self.arrangement();
        self.authority_arrangements.insert(previous, live);
        let next = self
            .authority_arrangements
            .remove(authority)
            .unwrap_or_default();
        self.set_arrangement(next);
        self.arrangement_authority = Some(authority.to_string());
        self.normalize_authority_arrangements();
    }

    /// The arrangement remembered for `authority`.
    ///
    /// The embedded runtime's sidebar bridge answers clients that are paired to
    /// this machine, so it needs the embedded arrangement even while the shell
    /// is displaying another authority and the live fields hold that
    /// authority's arrangement instead.
    pub fn arrangement_for(&self, authority: &str) -> SidebarAuthorityArrangement {
        if self.active_authority() == authority {
            return self.arrangement();
        }
        self.authority_arrangements
            .get(authority)
            .cloned()
            .unwrap_or_default()
    }

    /// Mutates the arrangement owned by `authority`, whether `authority` is the
    /// active authority on screen or currently parked in `authority_arrangements`.
    pub fn mutate_arrangement_for(
        &mut self,
        authority: &str,
        mutate: impl FnOnce(&mut SidebarAuthorityArrangement),
    ) {
        let authority = authority.trim();
        if authority.is_empty() {
            return;
        }
        if self.active_authority() == authority {
            let mut arrangement = self.arrangement();
            mutate(&mut arrangement);
            Self::normalize_arrangement(&mut arrangement);
            self.set_arrangement(arrangement);
            return;
        }
        let mut arrangement = self
            .authority_arrangements
            .remove(authority)
            .unwrap_or_default();
        mutate(&mut arrangement);
        Self::normalize_arrangement(&mut arrangement);
        if !arrangement.is_empty() {
            self.authority_arrangements
                .insert(authority.to_string(), arrangement);
        }
        self.normalize_authority_arrangements();
    }

    /// Snapshot of the authority-scoped fields.
    pub fn arrangement(&self) -> SidebarAuthorityArrangement {
        SidebarAuthorityArrangement {
            project_order: self.project_order.clone(),
            session_order: self.session_order.clone(),
            session_order_anchored_at_ms: self.session_order_anchored_at_ms,
            workspace_order: self.workspace_order.clone(),
            pinned_session_ids: self.pinned_session_ids.clone(),
            collapsed_delegated_session_ids: self.collapsed_delegated_session_ids.clone(),
            collapsed_project_ids: self.collapsed_project_ids.clone(),
            collapsed_workspace_ids: self.collapsed_workspace_ids.clone(),
            project_location_preferences: self.project_location_preferences.clone(),
            project_appearances: self.project_appearances.clone(),
            worktree_titles: self.worktree_titles.clone(),
            organization: self.organization.clone(),
        }
    }

    /// Replaces the authority-scoped fields with `arrangement`.
    pub fn set_arrangement(&mut self, arrangement: SidebarAuthorityArrangement) {
        self.project_order = arrangement.project_order;
        self.session_order = arrangement.session_order;
        self.session_order_anchored_at_ms = arrangement.session_order_anchored_at_ms;
        self.workspace_order = arrangement.workspace_order;
        self.pinned_session_ids = arrangement.pinned_session_ids;
        self.collapsed_delegated_session_ids = arrangement.collapsed_delegated_session_ids;
        self.collapsed_project_ids = arrangement.collapsed_project_ids;
        self.collapsed_workspace_ids = arrangement.collapsed_workspace_ids;
        self.project_location_preferences = arrangement.project_location_preferences;
        self.project_appearances = arrangement.project_appearances;
        self.worktree_titles = arrangement.worktree_titles;
        self.organization = arrangement.organization;
    }

    fn normalize_authority_arrangements(&mut self) {
        let active_authority = self.active_authority().to_string();
        self.authority_arrangements = std::mem::take(&mut self.authority_arrangements)
            .into_iter()
            .filter_map(|(authority, mut arrangement)| {
                let authority = bounded_required(&authority, 128)?;
                if authority == active_authority {
                    return None;
                }
                Self::normalize_arrangement(&mut arrangement);
                (!arrangement.is_empty()).then_some((authority, arrangement))
            })
            .take(Self::AUTHORITY_ARRANGEMENT_LIMIT)
            .collect();
    }

    fn normalize_arrangement(arrangement: &mut SidebarAuthorityArrangement) {
        normalize_ids(&mut arrangement.project_order, 1_000);
        normalize_ids(&mut arrangement.session_order, 2_000);
        arrangement.session_order_anchored_at_ms =
            arrangement.session_order_anchored_at_ms.clamp(0, i64::MAX);
        arrangement.workspace_order = std::mem::take(&mut arrangement.workspace_order)
            .into_iter()
            .filter_map(|(project_id, mut workspace_ids)| {
                let project_id = bounded_required(&project_id, 256)?;
                normalize_ids(&mut workspace_ids, 2_000);
                (!workspace_ids.is_empty()).then_some((project_id, workspace_ids))
            })
            .take(1_000)
            .collect();
        normalize_set(&mut arrangement.pinned_session_ids, 2_000);
        normalize_set(&mut arrangement.collapsed_delegated_session_ids, 2_000);
        normalize_set(&mut arrangement.collapsed_project_ids, 1_000);
        normalize_set(&mut arrangement.collapsed_workspace_ids, 2_000);
        arrangement.project_location_preferences =
            std::mem::take(&mut arrangement.project_location_preferences)
                .into_iter()
                .filter_map(|(project_id, preference)| {
                    bounded_required(&project_id, 256).map(|project_id| (project_id, preference))
                })
                .take(1_000)
                .collect();
        arrangement.project_appearances = std::mem::take(&mut arrangement.project_appearances)
            .into_iter()
            .filter_map(|(project_id, mut appearance)| {
                let project_id = bounded_required(&project_id, 256)?;
                appearance.custom_logo_file =
                    bounded_optional(appearance.custom_logo_file.take(), 128)
                        .filter(|file_name| sidebar_project_custom_logo_file_is_valid(file_name));
                Some((project_id, appearance))
            })
            .take(1_000)
            .collect();
        arrangement.worktree_titles = std::mem::take(&mut arrangement.worktree_titles)
            .into_iter()
            .filter_map(|(workspace_id, title)| {
                let workspace_id = bounded_required(&workspace_id, 256)?;
                let title = bounded_required(&title, 160)?;
                Some((workspace_id, title))
            })
            .take(2_000)
            .collect();
        arrangement.organization.normalize();
    }
}

/// When the file editor writes an edited buffer back to disk.
///
/// The default keeps the desktop honest about durability: edits reach the file
/// once typing pauses, and an explicit save stays available in every mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EditorAutosaveMode {
    /// Only the explicit save action writes the file.
    Manual,
    /// Write the file once editing pauses for the configured delay.
    #[default]
    AfterDelay,
    /// Write the file when the editor or the window loses focus.
    OnFocusChange,
}

impl EditorAutosaveMode {
    /// Delay before an idle editor is written back, or `None` when this mode
    /// does not save on a timer.
    pub fn idle_delay_ms(self, configured_ms: u64) -> Option<u64> {
        match self {
            Self::AfterDelay => Some(clamp_editor_autosave_delay_ms(configured_ms)),
            Self::Manual | Self::OnFocusChange => None,
        }
    }

    /// Whether leaving the editor writes pending edits back.
    pub fn saves_on_focus_change(self) -> bool {
        matches!(self, Self::OnFocusChange)
    }

    /// Whether pending edits are written instead of being reported as unsaved
    /// work when a tab or the workbench goes away.
    pub fn writes_pending_edits(self) -> bool {
        !matches!(self, Self::Manual)
    }
}

pub const DEFAULT_EDITOR_AUTOSAVE_DELAY_MS: u64 = 1_000;
pub const MIN_EDITOR_AUTOSAVE_DELAY_MS: u64 = 250;
pub const MAX_EDITOR_AUTOSAVE_DELAY_MS: u64 = 5_000;

/// Keep a persisted or user-provided autosave delay inside the range the
/// editor is willing to wait, so a stale or hand-edited value cannot stall
/// durability or spin the timer.
pub fn clamp_editor_autosave_delay_ms(milliseconds: u64) -> u64 {
    milliseconds.clamp(MIN_EDITOR_AUTOSAVE_DELAY_MS, MAX_EDITOR_AUTOSAVE_DELAY_MS)
}

fn default_editor_autosave_delay_ms() -> u64 {
    DEFAULT_EDITOR_AUTOSAVE_DELAY_MS
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewUiState {
    pub focused_pane_id: Option<String>,
    pub pinned_tab_ids: Vec<String>,
    pub split_sizes: Vec<f32>,
    #[serde(default)]
    pub layout: crate::PreviewState,
    /// Multi-tab preview layouts parked for the workspace state scopes that are
    /// not on screen. `layout` stays the live layout of the selected scope, so
    /// switching scopes moves tabs between the two instead of closing them.
    #[serde(default)]
    pub layout_scopes: BTreeMap<String, crate::PreviewState>,
    #[serde(default)]
    pub editor_recovery: crate::EditorRecoverySnapshot,
    #[serde(default)]
    pub editor_soft_wrap: bool,
    #[serde(default)]
    pub editor_show_whitespaces: bool,
    #[serde(default)]
    pub editor_autosave: EditorAutosaveMode,
    #[serde(default = "default_editor_autosave_delay_ms")]
    pub editor_autosave_delay_ms: u64,
}

impl Default for PreviewUiState {
    fn default() -> Self {
        Self {
            focused_pane_id: None,
            pinned_tab_ids: Vec::new(),
            split_sizes: vec![1.0],
            layout: crate::PreviewState::default(),
            layout_scopes: BTreeMap::new(),
            editor_recovery: crate::EditorRecoverySnapshot::default(),
            editor_soft_wrap: false,
            editor_show_whitespaces: false,
            editor_autosave: EditorAutosaveMode::default(),
            editor_autosave_delay_ms: DEFAULT_EDITOR_AUTOSAVE_DELAY_MS,
        }
    }
}

/// Workbench panel presentation parked for one workspace state scope.
///
/// The right rail and the multi-tab preview panel are two halves of the same
/// right-hand column, so they are parked together under the scope key the
/// setting selects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceLayoutState {
    #[serde(default)]
    pub right_rail_visible: bool,
    #[serde(default = "default_right_rail_width")]
    pub right_rail_width: f32,
    #[serde(default)]
    pub right_rail_activity_id: Option<String>,
    #[serde(default)]
    pub preview_visible: bool,
    #[serde(default = "default_preview_width")]
    pub preview_width: f32,
}

impl WorkspaceLayoutState {
    /// Whether the column carries anything a scope would notice on return.
    ///
    /// A scope with both panels hidden looks the same as one that was never
    /// opened, so it is not worth parking.
    pub fn is_empty(&self) -> bool {
        !self.right_rail_visible && !self.preview_visible
    }
}

impl Default for WorkspaceLayoutState {
    fn default() -> Self {
        Self {
            right_rail_visible: false,
            right_rail_width: default_right_rail_width(),
            right_rail_activity_id: None,
            preview_visible: false,
            preview_width: default_preview_width(),
        }
    }
}

const fn default_right_rail_width() -> f32 {
    336.0
}

const fn default_preview_width() -> f32 {
    520.0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TerminalUiState {
    pub tab_order: Vec<String>,
    pub selected_terminal_id: Option<String>,
}

/// Presentation mode of the right-hand workbench and inspector tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RightWorkbenchStyle {
    /// Persistent vertical icon rail on the far right edge.
    #[default]
    ActivityRail,
    /// Rail-less unified right workbench panel toggled from the top bar with a
    /// visual tool launcher.
    UnifiedPanel,
}

impl RightWorkbenchStyle {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::ActivityRail)
    }

    pub const fn is_unified_panel(self) -> bool {
        matches!(self, Self::UnifiedPanel)
    }
}

/// Column docking behavior when both editor tabs and inspector panels are
/// active in `ActivityRail` right workbench mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RightPanelSplitPolicy {
    /// Dock the editor and inspector panels side by side.
    #[default]
    SideBySide,
    /// Share a single right-hand column slot between editor and inspector views.
    SingleColumn,
}

impl RightPanelSplitPolicy {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::SideBySide)
    }

    pub const fn is_single_column(self) -> bool {
        matches!(self, Self::SingleColumn)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RightRailUiState {
    pub activity_order: Vec<String>,
    pub selected_activity_id: Option<String>,
    /// Visual and docking architecture of the right workbench.
    #[serde(default, skip_serializing_if = "RightWorkbenchStyle::is_default")]
    pub style: RightWorkbenchStyle,
    /// Whether editor and inspector columns open side by side or reuse one slot
    /// in `ActivityRail` mode.
    #[serde(default, skip_serializing_if = "RightPanelSplitPolicy::is_default")]
    pub split_policy: RightPanelSplitPolicy,
    /// Whether the workspace file tree stays pinned as a split column alongside
    /// open editor/preview tabs inside `UnifiedPanel` mode.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unified_pin_file_tree: bool,
    /// Built-in or plugin right-rail tool IDs hidden from the icon rail / launcher.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub activity_hidden: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionContentWidthMode {
    Narrow,
    #[default]
    Standard,
    Full,
}

/// One starred Agent + auth source + model triple in the provider/model
/// picker.
///
/// A star belongs to the exact source that serves the model: the same model
/// under another Provider, account, or route is a different choice, because
/// those choices can differ in Key, price, and failover. `auth_source` is
/// optional only so a state file written before the star was scoped still
/// deserializes; those legacy entries never match a row and are dropped by
/// [`DesktopUiStateV1::normalize`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeModelFavorite {
    pub agent_id: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_source: Option<RuntimeAuthSource>,
    pub model_key: String,
}

impl RuntimeModelFavorite {
    pub fn new(
        agent_id: impl Into<AgentId>,
        auth_source: RuntimeAuthSource,
        model_key: impl Into<String>,
    ) -> Self {
        Self {
            agent_id: agent_id.into(),
            auth_source: Some(auth_source),
            model_key: model_key.into(),
        }
    }

    pub fn matches(
        &self,
        agent_id: &AgentId,
        auth_source: &RuntimeAuthSource,
        model_key: &str,
    ) -> bool {
        &self.agent_id == agent_id
            && self.auth_source.as_ref() == Some(auth_source)
            && self.model_key == model_key
    }
}

/// Whether `selection`'s Agent + source + model triple is starred.
pub fn is_runtime_model_favorite(
    favorites: &[RuntimeModelFavorite],
    agent_id: &AgentId,
    auth_source: &RuntimeAuthSource,
    model_key: &str,
) -> bool {
    favorites
        .iter()
        .any(|favorite| favorite.matches(agent_id, auth_source, model_key))
}

/// Star/unstar one Agent + source + model triple. Returns `true` when the
/// triple is starred afterwards. A new star past
/// [`RUNTIME_MODEL_FAVORITE_LIMIT`] evicts the oldest entry so the persisted
/// list stays bounded.
pub fn toggle_runtime_model_favorite(
    favorites: &mut Vec<RuntimeModelFavorite>,
    agent_id: &AgentId,
    auth_source: &RuntimeAuthSource,
    model_key: &str,
) -> bool {
    if let Some(index) = favorites
        .iter()
        .position(|favorite| favorite.matches(agent_id, auth_source, model_key))
    {
        favorites.remove(index);
        return false;
    }
    while favorites.len() >= RUNTIME_MODEL_FAVORITE_LIMIT {
        favorites.remove(0);
    }
    favorites.push(RuntimeModelFavorite::new(
        agent_id.clone(),
        auth_source.clone(),
        model_key,
    ));
    true
}

/// Stable key of one Agent + auth source + model triple.
///
/// The unit separator cannot appear in an Agent, source, or model id, so the
/// key round-trips without the ambiguity a colon join has when a model id
/// already contains one.
pub fn runtime_selection_usage_key(selection: &SessionRuntimeSelection) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}",
        selection.agent_id.as_str(),
        runtime_auth_source_usage_key(&selection.auth_source),
        runtime_model_usage_key(&selection.model)
    )
}

fn runtime_auth_source_usage_key(source: &RuntimeAuthSource) -> String {
    match source {
        RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => format!("provider:{}", provider_profile_id.as_str()),
        RuntimeAuthSource::AgentAccount { auth_context_id } => {
            format!("account:{}", auth_context_id.as_str())
        }
        RuntimeAuthSource::ModelRoute { model_route_id } => {
            format!("route:{}", model_route_id.as_str())
        }
    }
}

fn runtime_model_usage_key(model: &RuntimeModelSelection) -> String {
    match model {
        RuntimeModelSelection::Explicit { model_id } => format!("model:{model_id}"),
        RuntimeModelSelection::AgentDefault => "agent-default".to_string(),
    }
}

/// Record one user choice of a triple.
pub fn record_runtime_selection_use(
    usage: &mut BTreeMap<String, u64>,
    selection: &SessionRuntimeSelection,
) {
    let key = runtime_selection_usage_key(selection);
    let count = usage.entry(key).or_insert(0);
    *count = count.saturating_add(1);
    if usage.len() > RUNTIME_SELECTION_USAGE_LIMIT {
        // Evict the least-used entries rather than the oldest: the map has no
        // insertion order, and a rarely used model is the one worth forgetting.
        let mut counts = usage
            .iter()
            .map(|(key, count)| (key.clone(), *count))
            .collect::<Vec<_>>();
        counts.sort_by_key(|(_, count)| *count);
        for (key, _) in counts
            .into_iter()
            .take(usage.len().saturating_sub(RUNTIME_SELECTION_USAGE_LIMIT))
        {
            usage.remove(&key);
        }
    }
}

/// How often one Agent + source + model triple was chosen.
pub fn runtime_selection_use_count(
    usage: &BTreeMap<String, u64>,
    selection: &SessionRuntimeSelection,
) -> u64 {
    usage
        .get(&runtime_selection_usage_key(selection))
        .copied()
        .unwrap_or(0)
}

/// How often any model of one Agent + auth source was chosen.
pub fn runtime_auth_source_use_count(
    usage: &BTreeMap<String, u64>,
    agent_id: &AgentId,
    auth_source: &RuntimeAuthSource,
) -> u64 {
    let prefix = format!(
        "{}\u{1f}{}\u{1f}",
        agent_id.as_str(),
        runtime_auth_source_usage_key(auth_source)
    );
    usage
        .iter()
        .filter(|(key, _)| key.starts_with(&prefix))
        .map(|(_, count)| *count)
        .sum()
}

/// One message the Composer has queued but not sent yet.
///
/// The queue is the user's own instruction about what to send next — including
/// the deadline of a scheduled message — so the shell persists it with the rest
/// of its state. A restart restores the queue instead of dropping messages the
/// user already committed to sending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerQueueEntry {
    pub id: u64,
    pub session_id: String,
    pub desired_runtime: SessionRuntimeSelection,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    /// Typed references selected by the user. Plain prompt text never creates
    /// an access grant when a queue is restored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<vibex_core::VibexUseMention>,
    #[serde(default)]
    pub command: Option<ComposerQueueCommand>,
    /// The local deadline of a scheduled message. `None` is an ordinary queued
    /// message that only waits for the session to be ready.
    #[serde(default)]
    pub scheduled_at_ms: Option<i64>,
    /// The idempotency key this entry submits with, minted while it is queued
    /// instead of at the send boundary.
    ///
    /// A message leaves the queue in memory before its submission is durable,
    /// and that removal reaches this file through a throttled write. A restart
    /// inside that window restores an entry that was already handed over, so
    /// the queue replays it. A key built from the clock at dispatch time makes
    /// the replay look like a new send and the reader gets a second turn;
    /// carrying the key with the entry makes the replay the same submission,
    /// which the durable `(session, key)` uniqueness collapses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_key: Option<String>,
}

/// The command a queued message runs instead of sending its text verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerQueueCommand {
    #[serde(default)]
    pub command_id: Option<String>,
    pub trigger: AgentCommandTrigger,
    pub source_kind: AgentCommandSourceKind,
    pub command_text: String,
    #[serde(default)]
    pub command_name: Option<String>,
    #[serde(default)]
    pub arguments: Option<String>,
    #[serde(default)]
    pub prompt_id: Option<PromptId>,
}

/// Which Composer surface owns a saved prompt draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ComposerDraftScope {
    NewSession {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<String>,
    },
    Session {
        session_id: String,
    },
}

impl ComposerDraftScope {
    /// Returns whether two scopes belong to the same Composer surface.
    ///
    /// New-session drafts remain visible across project selector changes on
    /// the home page; session drafts match their owning session strictly.
    pub fn matches_target(&self, target: &Self) -> bool {
        match (self, target) {
            (Self::NewSession { .. }, Self::NewSession { .. }) => true,
            (Self::Session { session_id: left }, Self::Session { session_id: right }) => {
                left == right
            }
            _ => false,
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        match self {
            Self::Session { session_id } => Some(session_id.as_str()),
            Self::NewSession { .. } => None,
        }
    }

    pub fn project_id(&self) -> Option<&str> {
        match self {
            Self::NewSession { project_id } => project_id.as_deref(),
            Self::Session { .. } => None,
        }
    }
}

/// Persisted atomic inline token span inside a saved Composer draft's `text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedInlineToken {
    pub id: String,
    /// UTF-8 byte start offset in the draft's marker-free `text`.
    pub start: usize,
    /// UTF-8 byte end offset in the draft's marker-free `text`.
    pub end: usize,
    pub text: String,
}

fn default_draft_authority_id() -> String {
    SidebarUiState::LOCAL_AUTHORITY.to_string()
}

/// One unsent prompt saved in the Composer Drafts scratchpad.
///
/// Drafts are never submitted automatically and never carry a send schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerPromptDraftEntry {
    pub id: String,
    #[serde(default = "default_draft_authority_id")]
    pub authority_id: String,
    pub scope: ComposerDraftScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    pub created_at_ms: i64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tokens: Vec<PersistedInlineToken>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<ComposerQueueCommand>,
}

/// Validates a content-addressed managed draft attachment filename:
/// `<64 lowercase hex>.<supported extension>`, rejecting path traversal.
pub fn draft_blob_file_name_is_valid(file_name: &str) -> bool {
    let Some((stem, ext)) = file_name.split_once('.') else {
        return false;
    };
    if stem.len() != 64 || !stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return false;
    }
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "avif" | "tiff" | "svg" | "bin"
    )
}

/// Extracts a validated managed blob filename from a `vibex-draft-blob:` URI.
pub fn prompt_draft_blob_name(uri: Option<&str>) -> Option<&str> {
    let uri = uri?.trim();
    let rest = uri.strip_prefix(COMPOSER_DRAFT_BLOB_URI_PREFIX)?;
    draft_blob_file_name_is_valid(rest).then_some(rest)
}

/// Inserts a new saved prompt draft at the front, enforces the bounded entry
/// cap, and returns any oldest entries evicted by the cap.
pub fn push_prompt_draft(
    drafts: &mut Vec<ComposerPromptDraftEntry>,
    entry: ComposerPromptDraftEntry,
) -> Vec<ComposerPromptDraftEntry> {
    let mut next = Vec::with_capacity(drafts.len() + 1);
    next.push(entry);
    next.extend(std::mem::take(drafts));
    let evicted = normalize_composer_prompt_drafts_returning_evicted(&mut next);
    *drafts = next;
    evicted
}

/// Atomically pops `target_id` from `drafts` and optionally pushes
/// `replacement` onto the top of the list. Returns `(restored, evicted)` when
/// `target_id` exists, or `None` without mutating `drafts`.
pub fn swap_prompt_draft(
    drafts: &mut Vec<ComposerPromptDraftEntry>,
    target_id: &str,
    replacement: Option<ComposerPromptDraftEntry>,
) -> Option<(ComposerPromptDraftEntry, Vec<ComposerPromptDraftEntry>)> {
    let index = drafts.iter().position(|entry| entry.id == target_id)?;
    let restored = drafts.remove(index);
    let evicted = if let Some(replacement) = replacement {
        push_prompt_draft(drafts, replacement)
    } else {
        Vec::new()
    };
    Some((restored, evicted))
}

/// Re-inserts previously removed prompt drafts (for undo), skipping duplicate
/// IDs, preserving newest-first `created_at_ms` ordering, and returning any
/// overflow entries evicted past [`COMPOSER_PROMPT_DRAFT_LIMIT`].
pub fn restore_removed_prompt_drafts(
    drafts: &mut Vec<ComposerPromptDraftEntry>,
    removed: Vec<ComposerPromptDraftEntry>,
) -> Vec<ComposerPromptDraftEntry> {
    if removed.is_empty() {
        return Vec::new();
    }
    let existing_ids: BTreeSet<String> = drafts.iter().map(|entry| entry.id.clone()).collect();
    let mut merged = Vec::with_capacity(drafts.len() + removed.len());
    for entry in removed {
        if !existing_ids.contains(&entry.id) {
            merged.push(entry);
        }
    }
    merged.extend(std::mem::take(drafts));
    let evicted = normalize_composer_prompt_drafts_returning_evicted(&mut merged);
    *drafts = merged;
    evicted
}

/// Permanently removes every saved prompt draft strictly owned by
/// `(authority_id, Session { session_id })` and returns the removed entries.
pub fn remove_prompt_drafts_for_session(
    drafts: &mut Vec<ComposerPromptDraftEntry>,
    authority_id: &str,
    session_id: &str,
) -> Vec<ComposerPromptDraftEntry> {
    let mut kept = Vec::with_capacity(drafts.len());
    let mut removed = Vec::new();
    for entry in std::mem::take(drafts) {
        if entry.authority_id == authority_id && entry.scope.session_id() == Some(session_id) {
            removed.push(entry);
        } else {
            kept.push(entry);
        }
    }
    *drafts = kept;
    removed
}

/// Authority-scoped composer runtime preferences parked per runtime instance.
///
/// Auth context ids, provider profile ids, and model route ids are generated
/// independently in each instance's SQLite database, so keeping these
/// preferences isolated per authority prevents switching between local and
/// remote instances from overwriting each other with foreign identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ComposerAuthorityRuntimePreferences {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runtime_selections_by_agent: BTreeMap<AgentId, SessionRuntimeSelection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtime_selections_by_model: Vec<SessionRuntimeSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_runtime_selection: Option<SessionRuntimeSelection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub favorite_runtime_models: Vec<RuntimeModelFavorite>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runtime_selection_usage: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub route_group_order: BTreeMap<String, i64>,
}

impl ComposerAuthorityRuntimePreferences {
    pub fn is_empty(&self) -> bool {
        self.runtime_selections_by_agent.is_empty()
            && self.runtime_selections_by_model.is_empty()
            && self.default_runtime_selection.is_none()
            && self.favorite_runtime_models.is_empty()
            && self.runtime_selection_usage.is_empty()
            && self.route_group_order.is_empty()
    }

    pub fn normalize(&mut self) {
        self.runtime_selections_by_agent = std::mem::take(&mut self.runtime_selections_by_agent)
            .into_iter()
            .filter_map(|(agent_id, mut selection)| {
                if selection.agent_id != agent_id || !normalize_runtime_selection(&mut selection) {
                    return None;
                }
                Some((agent_id, selection))
            })
            .take(64)
            .collect();
        let legacy_runtime_selections = self
            .runtime_selections_by_agent
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let mut runtime_selections_by_model = normalize_runtime_selection_preferences(
            std::mem::take(&mut self.runtime_selections_by_model),
        );
        for selection in legacy_runtime_selections {
            if runtime_selections_by_model
                .iter()
                .any(|existing| runtime_selection_identity_matches(existing, &selection))
            {
                continue;
            }
            if runtime_selections_by_model.len() >= RUNTIME_SELECTION_PREFERENCE_LIMIT {
                break;
            }
            runtime_selections_by_model.push(selection);
        }
        self.runtime_selections_by_model = runtime_selections_by_model;
        // A star is an Agent + source + model triple now. A legacy entry has no
        // source and can never match a row, so it is discarded instead of
        // silently starring the same model under every Provider.
        let mut seen_favorites = BTreeSet::new();
        self.favorite_runtime_models = std::mem::take(&mut self.favorite_runtime_models)
            .into_iter()
            .filter(|favorite| {
                favorite.auth_source.is_some()
                    && !favorite.model_key.is_empty()
                    && favorite.model_key.len() <= 256
            })
            .filter(|favorite| {
                seen_favorites.insert((
                    favorite.agent_id.clone(),
                    favorite.auth_source.clone(),
                    favorite.model_key.clone(),
                ))
            })
            .take(RUNTIME_MODEL_FAVORITE_LIMIT)
            .collect();
        self.runtime_selection_usage = std::mem::take(&mut self.runtime_selection_usage)
            .into_iter()
            .filter(|(key, count)| !key.is_empty() && key.len() <= 512 && *count > 0)
            .take(RUNTIME_SELECTION_USAGE_LIMIT)
            .collect();
        self.default_runtime_selection =
            self.default_runtime_selection
                .take()
                .and_then(|mut selection| {
                    normalize_runtime_selection(&mut selection).then_some(selection)
                });
        self.route_group_order = std::mem::take(&mut self.route_group_order)
            .into_iter()
            .filter_map(|(key, order)| bounded_required(&key, 256).map(|key| (key, order)))
            .take(256)
            .collect();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ComposerUiState {
    pub terminal_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_preferences_authority: Option<String>,
    #[serde(default)]
    pub runtime_selections_by_agent: BTreeMap<AgentId, SessionRuntimeSelection>,
    #[serde(default)]
    pub runtime_selections_by_model: Vec<SessionRuntimeSelection>,
    #[serde(default)]
    pub default_runtime_selection: Option<SessionRuntimeSelection>,
    /// Most recently chosen selection across all authorities, used only as a
    /// semantic fallback when an unvisited authority has no preference of its
    /// own yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_runtime_selection: Option<SessionRuntimeSelection>,
    /// Starred Agent + auth source + model triples, oldest first. Order is the
    /// tie-break inside the favorites view, so it is preserved rather than
    /// sorted.
    #[serde(default)]
    pub favorite_runtime_models: Vec<RuntimeModelFavorite>,
    /// How many times each Agent + auth source + model triple has been chosen.
    /// The picker orders Providers, routes, and models by these counts, highest
    /// first.
    #[serde(default)]
    pub runtime_selection_usage: BTreeMap<String, u64>,
    #[serde(default)]
    pub queue_send_mode: ComposerQueueSendMode,
    #[serde(default)]
    pub message_send_key: MessageSendKey,
    /// The pre-send queue, oldest first: messages the reader already sent to a
    /// session that was not ready, including those waiting for a schedule.
    #[serde(default)]
    pub queue: Vec<ComposerQueueEntry>,
    /// Unsent prompts saved in the Composer Drafts scratchpad, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt_drafts: Vec<ComposerPromptDraftEntry>,
    /// The order the Agent page's route-group cards were dragged into,
    /// keyed by `agent_id:model_route_id`.
    ///
    /// The model menu draws the same sources in this order, so the two
    /// surfaces cannot disagree about which route group comes first.
    #[serde(default)]
    pub route_group_order: BTreeMap<String, i64>,
    /// Parked per-authority runtime preferences for authorities other than
    /// [`Self::active_runtime_preferences_authority`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authority_runtime_preferences: BTreeMap<String, ComposerAuthorityRuntimePreferences>,
}

impl ComposerUiState {
    /// Authority whose runtime preferences are currently loaded into the live fields.
    pub fn active_runtime_preferences_authority(&self) -> &str {
        self.runtime_preferences_authority
            .as_deref()
            .unwrap_or(SidebarUiState::LOCAL_AUTHORITY)
    }

    /// Snapshot of the currently active authority's runtime preferences.
    pub fn live_runtime_preferences(&self) -> ComposerAuthorityRuntimePreferences {
        ComposerAuthorityRuntimePreferences {
            runtime_selections_by_agent: self.runtime_selections_by_agent.clone(),
            runtime_selections_by_model: self.runtime_selections_by_model.clone(),
            default_runtime_selection: self.default_runtime_selection.clone(),
            favorite_runtime_models: self.favorite_runtime_models.clone(),
            runtime_selection_usage: self.runtime_selection_usage.clone(),
            route_group_order: self.route_group_order.clone(),
        }
    }

    /// Replaces the currently active authority's live runtime preference fields.
    pub fn set_live_runtime_preferences(&mut self, prefs: ComposerAuthorityRuntimePreferences) {
        self.runtime_selections_by_agent = prefs.runtime_selections_by_agent;
        self.runtime_selections_by_model = prefs.runtime_selections_by_model;
        self.default_runtime_selection = prefs.default_runtime_selection;
        self.favorite_runtime_models = prefs.favorite_runtime_models;
        self.runtime_selection_usage = prefs.runtime_selection_usage;
        self.route_group_order = prefs.route_group_order;
    }

    /// Parks the live runtime preferences under the outgoing authority and loads
    /// the isolated preferences remembered for `authority`.
    pub fn switch_authority(&mut self, authority: &str) {
        let authority = authority.trim();
        if authority.is_empty() || self.active_runtime_preferences_authority() == authority {
            return;
        }
        let previous = self.active_runtime_preferences_authority().to_string();
        let mut live = self.live_runtime_preferences();
        live.normalize();
        if self.last_used_runtime_selection.is_none()
            && let Some(selection) = live.default_runtime_selection.as_ref()
        {
            self.last_used_runtime_selection = Some(selection.clone());
        }
        if live.is_empty() {
            self.authority_runtime_preferences.remove(&previous);
        } else {
            self.authority_runtime_preferences.insert(previous, live);
        }
        let next = self
            .authority_runtime_preferences
            .remove(authority)
            .unwrap_or_default();
        self.set_live_runtime_preferences(next);
        self.runtime_preferences_authority = Some(authority.to_string());
        self.normalize_runtime_preferences();
    }

    /// Returns the runtime preferences remembered for `authority` (live when
    /// `authority` is active, parked otherwise).
    pub fn runtime_preferences_for(&self, authority: &str) -> ComposerAuthorityRuntimePreferences {
        let authority = authority.trim();
        if authority.is_empty() || self.active_runtime_preferences_authority() == authority {
            return self.live_runtime_preferences();
        }
        self.authority_runtime_preferences
            .get(authority)
            .cloned()
            .unwrap_or_default()
    }

    /// Best default selection to seed a new session: the active authority's own
    /// default first, falling back to the cross-authority `last_used_runtime_selection`.
    pub fn fallback_default_runtime_selection(&self) -> Option<&SessionRuntimeSelection> {
        self.default_runtime_selection
            .as_ref()
            .or(self.last_used_runtime_selection.as_ref())
    }

    /// Cross-authority fallback selection for `agent_id` when the active
    /// authority has no remembered preference of its own for that Agent yet.
    pub fn fallback_runtime_selection_for_agent(
        &self,
        agent_id: &AgentId,
    ) -> Option<&SessionRuntimeSelection> {
        self.last_used_runtime_selection
            .as_ref()
            .filter(|selection| &selection.agent_id == agent_id)
            .or_else(|| {
                self.authority_runtime_preferences
                    .get(SidebarUiState::LOCAL_AUTHORITY)
                    .and_then(|prefs| {
                        prefs
                            .default_runtime_selection
                            .as_ref()
                            .filter(|selection| &selection.agent_id == agent_id)
                            .or_else(|| prefs.runtime_selections_by_agent.get(agent_id))
                    })
            })
            .or_else(|| {
                self.authority_runtime_preferences
                    .values()
                    .find_map(|prefs| {
                        prefs
                            .default_runtime_selection
                            .as_ref()
                            .filter(|selection| &selection.agent_id == agent_id)
                            .or_else(|| prefs.runtime_selections_by_agent.get(agent_id))
                    })
            })
    }

    pub fn normalize_runtime_preferences(&mut self) {
        self.runtime_preferences_authority =
            bounded_optional(self.runtime_preferences_authority.take(), 128);
        let mut live = self.live_runtime_preferences();
        live.normalize();
        self.set_live_runtime_preferences(live);
        self.last_used_runtime_selection =
            self.last_used_runtime_selection
                .take()
                .and_then(|mut selection| {
                    normalize_runtime_selection(&mut selection).then_some(selection)
                });
        let active_authority = self.active_runtime_preferences_authority().to_string();
        self.authority_runtime_preferences =
            std::mem::take(&mut self.authority_runtime_preferences)
                .into_iter()
                .filter_map(|(authority, mut prefs)| {
                    let authority = bounded_required(&authority, 128)?;
                    if authority == active_authority {
                        return None;
                    }
                    prefs.normalize();
                    (!prefs.is_empty()).then_some((authority, prefs))
                })
                .take(SidebarUiState::AUTHORITY_ARRANGEMENT_LIMIT)
                .collect();
    }

    pub fn is_runtime_model_favorite(
        &self,
        agent_id: &AgentId,
        auth_source: &RuntimeAuthSource,
        model_key: &str,
    ) -> bool {
        is_runtime_model_favorite(
            &self.favorite_runtime_models,
            agent_id,
            auth_source,
            model_key,
        )
    }

    /// Star/unstar one Agent + auth source + model triple. Returns `true` when
    /// the triple is starred afterwards.
    pub fn toggle_runtime_model_favorite(
        &mut self,
        agent_id: &AgentId,
        auth_source: &RuntimeAuthSource,
        model_key: &str,
    ) -> bool {
        toggle_runtime_model_favorite(
            &mut self.favorite_runtime_models,
            agent_id,
            auth_source,
            model_key,
        )
    }

    /// Record one user choice of a triple, feeding the picker's frequency
    /// ordering.
    pub fn record_runtime_selection_use(&mut self, selection: &SessionRuntimeSelection) {
        record_runtime_selection_use(&mut self.runtime_selection_usage, selection);
    }

    pub fn runtime_selection_use_count(&self, selection: &SessionRuntimeSelection) -> u64 {
        runtime_selection_use_count(&self.runtime_selection_usage, selection)
    }

    pub fn runtime_auth_source_use_count(
        &self,
        agent_id: &AgentId,
        auth_source: &RuntimeAuthSource,
    ) -> u64 {
        runtime_auth_source_use_count(&self.runtime_selection_usage, agent_id, auth_source)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUiState {
    pub content_width: SessionContentWidthMode,
    pub turn_preview_rail: bool,
    /// How the new-session page last ran its Agent.
    ///
    /// Remembered so a reader who works in terminal mode does not re-pick it
    /// for every session. It only seeds the draft: the created session records
    /// its own transport and never follows this value.
    #[serde(default)]
    pub new_session_transport: NewSessionTransport,
    /// The last transport the new-session page picked for each Agent.
    ///
    /// Kept per Agent so switching between an Agent used in its native terminal
    /// and one used in Vibex's interface — or visiting an Agent without a
    /// verified terminal — restores each Agent's own choice when the reader
    /// returns to it.
    #[serde(default)]
    pub new_session_transports_by_agent: BTreeMap<AgentId, NewSessionTransport>,
    #[serde(default)]
    pub reasoning_display_mode: ReasoningDisplayMode,
    #[serde(default)]
    pub reasoning_expanded_by_default: bool,
    /// How an expanded reasoning body is drawn while the Agent is still
    /// producing it. See [`ReasoningExpansionMode`].
    #[serde(default)]
    pub reasoning_expansion_mode: ReasoningExpansionMode,
    #[serde(default = "default_show_agent_generation_status")]
    pub show_agent_generation_status: bool,
    #[serde(default = "default_enhanced_command_execution_display")]
    pub enhanced_command_execution_display: bool,
    #[serde(default = "default_enhanced_file_operation_display")]
    pub enhanced_file_operation_display: bool,
    /// Controls whether Agents can generate declarative interactive UI cards.
    #[serde(default)]
    pub intelligent_ui_mode: vibex_core::IntelligentUiMode,
    /// Whether runs of tool calls stay folded into their one-line summary
    /// while the Agent is working.
    ///
    /// A folded run still counts what the turn did — changed files, commands,
    /// reads and failures — so the summary stays the live account of the work
    /// while the individual calls wait behind one click.
    #[serde(default)]
    pub auto_collapse_tool_calls: bool,
    /// Whether automatic continuation is the default for every project.
    ///
    /// It ships on: a session keeps itself going until the reader turns the
    /// shell-wide default off. The settings switch writes this one flag, so
    /// turning it off covers the projects that exist now and every project
    /// created later, while per-project defaults and per-session overrides
    /// still layer on top of it.
    #[serde(default = "default_auto_continue_enabled_by_default")]
    pub auto_continue_enabled_by_default: bool,
    /// Projects explicitly opted out while the global default is on. A project
    /// override is the stronger statement, so it wins over this set.
    #[serde(default)]
    pub auto_continue_disabled_project_ids: BTreeSet<String>,
    #[serde(default)]
    pub auto_continue_project_ids: BTreeSet<String>,
    #[serde(default)]
    pub auto_continue_session_overrides: BTreeMap<String, bool>,
    /// Sessions whose auto-continue is suspended by an explicit user action
    /// (pause button or session stop). The persisted auto-continue preference
    /// is untouched; the suspension survives restarts and clears when the user
    /// resumes it or sends a new message.
    #[serde(default)]
    pub auto_continue_paused_session_ids: BTreeSet<String>,
    /// Sessions whose last turn the reader stopped.
    ///
    /// A stop holds back the continuation of the turn in front of the reader
    /// without suspending the session's preference: no pause badge, no "Resume
    /// auto continue" entry, and the next turn continues on its own again. The
    /// hold is still the reader's own decision, so it has to outlive the
    /// process — before this set existed a relaunch re-judged the stopped turn
    /// as unfinished and continued it seconds later. It is dropped when a new
    /// turn starts, when the reader resumes, or when the preference is switched
    /// off.
    #[serde(default)]
    pub auto_continue_stopped_session_ids: BTreeSet<String>,
    /// The pending-request set the "Permission waiting for review" alert was
    /// dismissed for, by session. Persisted so acknowledging a request survives
    /// a restart; a new request changes the set and brings the alert back.
    #[serde(default)]
    pub dismissed_permission_alerts: BTreeMap<String, String>,
    /// Rest a top-level session once it has been inactive for this many days.
    ///
    /// `None` keeps automatic archiving off, which is the default: archiving is
    /// a visibility change the reader should opt into. Pinned sessions, sessions
    /// with a live turn and delegated children are never touched, and a session
    /// that is already archived stays archived.
    #[serde(default)]
    pub auto_archive_after_days: Option<u8>,
    /// Whether the Agent may update the current session title at the start of
    /// each turn based on the user's latest message.
    #[serde(default = "default_auto_update_session_title")]
    pub auto_update_session_title: bool,
    /// Whether the Agent may predict a likely next user message as it finishes
    /// a turn so the composer can offer it as a Tab-acceptable placeholder.
    #[serde(default = "default_predict_session_input")]
    pub predict_session_input: bool,
    /// Whether inline code spans in session Markdown render with a tinted
    /// highlight coating and matching foreground ink.
    #[serde(default = "default_inline_code_highlight_enabled")]
    pub inline_code_highlight_enabled: bool,
    /// Whether hovering a file reference chip in session messages opens an
    /// interactive syntax-highlighted preview popover.
    #[serde(default = "default_file_hover_preview_enabled")]
    pub file_hover_preview_enabled: bool,
    /// One-to-one mapping from a main session id to its attached side-chat
    /// session id. Each main session holds at most one side chat at a time.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub side_chat_sessions: BTreeMap<String, String>,
}

impl SessionUiState {
    /// The transport last chosen on the new-session page for `agent_id`.
    ///
    /// Falls back to the legacy single `new_session_transport` field only while
    /// no per-Agent choices have been recorded yet, so an existing saved state
    /// carries its choice forward without leaking one Agent's terminal mode onto
    /// other Agents that were never switched to terminal mode.
    pub fn remembered_new_session_transport(
        &self,
        agent_id: Option<&AgentId>,
    ) -> NewSessionTransport {
        if let Some(agent_id) = agent_id
            && let Some(&transport) = self.new_session_transports_by_agent.get(agent_id)
        {
            return transport;
        }
        if self.new_session_transports_by_agent.is_empty() {
            self.new_session_transport
        } else {
            NewSessionTransport::Acp
        }
    }

    pub fn remember_new_session_transport(
        &mut self,
        agent_id: Option<&AgentId>,
        transport: NewSessionTransport,
    ) {
        if let Some(agent_id) = agent_id {
            self.new_session_transports_by_agent
                .insert(agent_id.clone(), transport);
        }
        self.new_session_transport = transport;
    }
}

impl Default for SessionUiState {
    fn default() -> Self {
        Self {
            content_width: SessionContentWidthMode::Standard,
            turn_preview_rail: true,
            new_session_transport: NewSessionTransport::Acp,
            new_session_transports_by_agent: BTreeMap::new(),
            reasoning_display_mode: ReasoningDisplayMode::LatestAtBottom,
            reasoning_expanded_by_default: false,
            reasoning_expansion_mode: ReasoningExpansionMode::Window,
            show_agent_generation_status: true,
            enhanced_command_execution_display: false,
            enhanced_file_operation_display: true,
            intelligent_ui_mode: vibex_core::IntelligentUiMode::default(),
            auto_collapse_tool_calls: false,
            auto_continue_enabled_by_default: true,
            auto_continue_disabled_project_ids: BTreeSet::new(),
            auto_continue_project_ids: BTreeSet::new(),
            auto_continue_session_overrides: BTreeMap::new(),
            auto_continue_paused_session_ids: BTreeSet::new(),
            auto_continue_stopped_session_ids: BTreeSet::new(),
            dismissed_permission_alerts: BTreeMap::new(),
            auto_archive_after_days: None,
            auto_update_session_title: default_auto_update_session_title(),
            predict_session_input: default_predict_session_input(),
            inline_code_highlight_enabled: default_inline_code_highlight_enabled(),
            file_hover_preview_enabled: default_file_hover_preview_enabled(),
            side_chat_sessions: BTreeMap::new(),
        }
    }
}

const fn default_enhanced_command_execution_display() -> bool {
    false
}

const fn default_show_agent_generation_status() -> bool {
    true
}

const fn default_auto_continue_enabled_by_default() -> bool {
    true
}

const fn default_enhanced_file_operation_display() -> bool {
    true
}

const fn default_auto_update_session_title() -> bool {
    true
}

const fn default_predict_session_input() -> bool {
    true
}

const fn default_inline_code_highlight_enabled() -> bool {
    true
}

const fn default_file_hover_preview_enabled() -> bool {
    true
}

/// Opt-in desktop update channel selected on stable builds.
///
/// Preview and RC builds remain locked to their isolated channels and ignore
/// this preference. On a stable build, `None` follows the installed binary
/// (`Nightly` when running a `-nightly.` build, otherwise `Stable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannelPreference {
    #[default]
    Stable,
    Nightly,
}

/// Built-in Bento widget kinds rendered inside the customizable system tray
/// control panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayWidgetKind {
    ActiveSessions,
    PendingApprovals,
    TodayUsage,
    SubscriptionQuota,
    WorkflowsStatus,
    QuickActions,
    BotsOverview,
    RuntimeHealth,
    RepoHubStatus,
}

impl TrayWidgetKind {
    pub const ALL: [Self; 9] = [
        Self::ActiveSessions,
        Self::PendingApprovals,
        Self::TodayUsage,
        Self::SubscriptionQuota,
        Self::WorkflowsStatus,
        Self::QuickActions,
        Self::BotsOverview,
        Self::RuntimeHealth,
        Self::RepoHubStatus,
    ];

    pub const fn default_size(self) -> TrayWidgetSize {
        match self {
            Self::ActiveSessions => TrayWidgetSize::Large4x2,
            Self::PendingApprovals => TrayWidgetSize::Small2x1,
            Self::TodayUsage => TrayWidgetSize::Small2x1,
            Self::SubscriptionQuota => TrayWidgetSize::Wide4x1,
            Self::WorkflowsStatus => TrayWidgetSize::Wide4x1,
            Self::QuickActions => TrayWidgetSize::Wide4x1,
            Self::BotsOverview => TrayWidgetSize::Wide4x1,
            Self::RuntimeHealth => TrayWidgetSize::Small2x1,
            Self::RepoHubStatus => TrayWidgetSize::Small2x1,
        }
    }
}

/// Grid span in the 4-column Bento system tray panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayWidgetSize {
    Small2x1,
    Medium2x2,
    Wide4x1,
    Large4x2,
}

impl TrayWidgetSize {
    pub const fn col_span(self) -> usize {
        match self {
            Self::Small2x1 | Self::Medium2x2 => 2,
            Self::Wide4x1 | Self::Large4x2 => 4,
        }
    }

    pub const fn is_tall(self) -> bool {
        matches!(self, Self::Medium2x2 | Self::Large4x2)
    }

    pub const fn next_size(self) -> Self {
        match self {
            Self::Small2x1 => Self::Wide4x1,
            Self::Wide4x1 => Self::Medium2x2,
            Self::Medium2x2 => Self::Large4x2,
            Self::Large4x2 => Self::Small2x1,
        }
    }
}

/// One persisted Bento widget tile inside the system tray panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayWidgetItem {
    pub kind: TrayWidgetKind,
    pub size: TrayWidgetSize,
}

/// Named one-click Bento layout presets for the system tray panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayPresetId {
    Balanced,
    Compact,
    Monitor,
}

impl TrayPresetId {
    pub const ALL: [Self; 3] = [Self::Balanced, Self::Compact, Self::Monitor];

    pub fn widgets(self) -> Vec<TrayWidgetItem> {
        match self {
            Self::Balanced => vec![
                TrayWidgetItem {
                    kind: TrayWidgetKind::PendingApprovals,
                    size: TrayWidgetSize::Small2x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::TodayUsage,
                    size: TrayWidgetSize::Small2x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::ActiveSessions,
                    size: TrayWidgetSize::Large4x2,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::SubscriptionQuota,
                    size: TrayWidgetSize::Wide4x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::QuickActions,
                    size: TrayWidgetSize::Wide4x1,
                },
            ],
            Self::Compact => vec![
                TrayWidgetItem {
                    kind: TrayWidgetKind::PendingApprovals,
                    size: TrayWidgetSize::Small2x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::TodayUsage,
                    size: TrayWidgetSize::Small2x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::QuickActions,
                    size: TrayWidgetSize::Wide4x1,
                },
            ],
            Self::Monitor => vec![
                TrayWidgetItem {
                    kind: TrayWidgetKind::ActiveSessions,
                    size: TrayWidgetSize::Large4x2,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::PendingApprovals,
                    size: TrayWidgetSize::Small2x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::TodayUsage,
                    size: TrayWidgetSize::Small2x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::BotsOverview,
                    size: TrayWidgetSize::Wide4x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::RuntimeHealth,
                    size: TrayWidgetSize::Small2x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::RepoHubStatus,
                    size: TrayWidgetSize::Small2x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::WorkflowsStatus,
                    size: TrayWidgetSize::Wide4x1,
                },
                TrayWidgetItem {
                    kind: TrayWidgetKind::SubscriptionQuota,
                    size: TrayWidgetSize::Wide4x1,
                },
            ],
        }
    }
}

/// Default Bento tray layout when the user has not customized widgets yet.
pub fn default_tray_widgets() -> Vec<TrayWidgetItem> {
    TrayPresetId::Balanced.widgets()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopBehaviorUiState {
    /// What the window's close control does. Decoded from the legacy
    /// `closeToTray` boolean as well, so an existing explicit choice is kept.
    #[serde(default, alias = "closeToTray")]
    pub close_behavior: CloseBehavior,
    #[serde(default)]
    pub startup_destination: StartupDestination,
    #[serde(default)]
    pub launch_at_login: bool,
    #[serde(default = "default_notifications_enabled")]
    pub notifications_enabled: bool,
    #[serde(default = "default_notifications_enabled")]
    pub notify_agent_completed: bool,
    #[serde(default = "default_notifications_enabled")]
    pub notify_agent_needs_input: bool,
    #[serde(default = "default_notifications_enabled")]
    pub notify_agent_failed: bool,
    #[serde(default = "default_update_prompts_enabled")]
    pub show_update_prompts: bool,
    #[serde(default = "default_auto_update_enabled")]
    pub auto_update: bool,
    #[serde(default)]
    pub update_channel: Option<UpdateChannelPreference>,
    #[serde(default)]
    pub agent_updates: vibex_core::AgentUpdateSettings,
    /// Custom Bento widget layout for the desktop system tray panel. Empty
    /// means [`default_tray_widgets`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tray_widgets: Vec<TrayWidgetItem>,
}

impl Default for DesktopBehaviorUiState {
    fn default() -> Self {
        Self {
            close_behavior: CloseBehavior::default(),
            startup_destination: StartupDestination::RestoreWorkbench,
            launch_at_login: false,
            notifications_enabled: default_notifications_enabled(),
            notify_agent_completed: default_notifications_enabled(),
            notify_agent_needs_input: default_notifications_enabled(),
            notify_agent_failed: default_notifications_enabled(),
            show_update_prompts: default_update_prompts_enabled(),
            auto_update: default_auto_update_enabled(),
            update_channel: None,
            agent_updates: vibex_core::AgentUpdateSettings::default(),
            tray_widgets: Vec::new(),
        }
    }
}

const fn default_notifications_enabled() -> bool {
    true
}

const fn default_update_prompts_enabled() -> bool {
    true
}

/// Automatic updates ship on: a signed release downloads as soon as it is
/// found, and a staged one installs on quit when the user did not install it.
/// A state file written before the preference existed has no `autoUpdate`
/// field, so it decodes to this rather than to the old off default — that is
/// what turns the feature on for an existing installation after an upgrade.
const fn default_auto_update_enabled() -> bool {
    true
}

/// User-message reaction preferences.
///
/// The receipt is decoration, not a durable part of the transcript, so the
/// switch can turn every reaction off without touching a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageReactionsUiState {
    #[serde(default = "default_message_reactions_enabled")]
    pub enabled: bool,
}

impl Default for MessageReactionsUiState {
    fn default() -> Self {
        Self {
            enabled: default_message_reactions_enabled(),
        }
    }
}

const fn default_message_reactions_enabled() -> bool {
    true
}

/// Developer-only preferences: the diagnostics HUD, and the switches that keep
/// unfinished surfaces out of the product until they are ready.
///
/// Kept apart from [`DesktopBehaviorUiState`], which holds user-facing product
/// behavior, so the Developer settings section can grow without widening that
/// contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DeveloperUiState {
    /// Overlays the gpui-fps performance HUD on the workbench window.
    ///
    /// The HUD's position is deliberately not stored: the workbench opens it in
    /// the middle of the window every time, so there is no placement to
    /// restore.
    #[serde(default)]
    pub show_fps_monitor: bool,
    /// Whether the IM channel surface is exposed at all.
    ///
    /// The chat bridges are still a beta, so the settings entry stays hidden
    /// until this is on. Temporary: it goes away when the feature ships and the
    /// entry becomes unconditional again.
    #[serde(default)]
    pub im_channels_beta: bool,
    /// Whether the multi-agent Workflows beta surface is exposed across desktop
    /// and paired clients.
    ///
    /// Workflows are still evolving, so desktop navigation, tray actions, and
    /// compact client entry points stay hidden until this is turned on.
    #[serde(default)]
    pub workflows_beta: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TerminalPreferencesUiState {
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub working_directory: TerminalWorkingDirectory,
    /// Where the Composer terminal opens. Older state files predate the
    /// setting, and the panel is the default for them too.
    #[serde(default)]
    pub open_mode: TerminalOpenMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct KeyboardUiState {
    #[serde(default)]
    pub shortcuts: BTreeMap<String, String>,
}

pub const CURRENT_ONBOARDING_FLOW_VERSION: u16 = 1;
pub const ONBOARDING_STEP_COUNT: u8 = 4;

/// Lifecycle outcome of the first-launch desktop onboarding flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OnboardingOutcome {
    /// Fresh installation that has not yet completed or skipped onboarding.
    #[default]
    Pending,
    /// User completed the onboarding flow.
    Completed,
    /// User explicitly skipped the onboarding flow.
    Dismissed,
    /// Existing installation detected on upgrade or via existing workspace data.
    AutoSkippedExistingUser,
}

/// Persisted local desktop state for the first-launch onboarding flow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnboardingUiState {
    #[serde(default)]
    pub flow_version: u16,
    #[serde(default)]
    pub outcome: OnboardingOutcome,
    #[serde(default)]
    pub last_step: u8,
    #[serde(default)]
    pub completed_at_ms: Option<i64>,
}

impl Default for OnboardingUiState {
    fn default() -> Self {
        Self {
            flow_version: CURRENT_ONBOARDING_FLOW_VERSION,
            outcome: OnboardingOutcome::Pending,
            last_step: 0,
            completed_at_ms: None,
        }
    }
}

impl OnboardingUiState {
    /// Sentinel decoded when an existing pre-onboarding state file omits the
    /// `onboarding` field so `UiStateStore` can exempt upgrading users.
    fn legacy_missing() -> Self {
        Self {
            flow_version: 0,
            outcome: OnboardingOutcome::Pending,
            last_step: 0,
            completed_at_ms: None,
        }
    }

    pub fn normalize(&mut self) {
        self.last_step = self.last_step.min(ONBOARDING_STEP_COUNT.saturating_sub(1));
    }

    pub const fn should_show_on_launch(&self) -> bool {
        matches!(self.outcome, OnboardingOutcome::Pending)
    }

    pub fn set_last_step(&mut self, step: u8) {
        self.flow_version = CURRENT_ONBOARDING_FLOW_VERSION;
        self.last_step = step.min(ONBOARDING_STEP_COUNT.saturating_sub(1));
    }

    pub fn mark_completed(&mut self, now_ms: i64) {
        self.flow_version = CURRENT_ONBOARDING_FLOW_VERSION;
        self.outcome = OnboardingOutcome::Completed;
        self.last_step = ONBOARDING_STEP_COUNT.saturating_sub(1);
        self.completed_at_ms = Some(now_ms);
    }

    pub fn mark_dismissed(&mut self, now_ms: i64) {
        self.flow_version = CURRENT_ONBOARDING_FLOW_VERSION;
        self.outcome = OnboardingOutcome::Dismissed;
        self.completed_at_ms = Some(now_ms);
    }

    pub fn mark_auto_skipped(&mut self, now_ms: Option<i64>) {
        self.flow_version = CURRENT_ONBOARDING_FLOW_VERSION;
        self.outcome = OnboardingOutcome::AutoSkippedExistingUser;
        if self.completed_at_ms.is_none() {
            self.completed_at_ms = now_ms;
        }
    }
}

const fn default_whats_new_show_after_update() -> bool {
    true
}

/// Client-local post-update What's New watermark and preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewUiState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_version: Option<String>,
    #[serde(default = "default_whats_new_show_after_update")]
    pub show_after_update: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub dismissed_tip_ids: BTreeSet<String>,
}

impl Default for WhatsNewUiState {
    fn default() -> Self {
        Self {
            last_seen_version: None,
            show_after_update: default_whats_new_show_after_update(),
            dismissed_tip_ids: BTreeSet::new(),
        }
    }
}

impl WhatsNewUiState {
    pub fn normalize(&mut self) {
        self.last_seen_version = bounded_optional(self.last_seen_version.take(), 80);
        self.dismissed_tip_ids = std::mem::take(&mut self.dismissed_tip_ids)
            .into_iter()
            .filter_map(|id| bounded_required(&id, 80))
            .take(WHATS_NEW_DISMISSED_TIP_LIMIT)
            .collect();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UiStateMigration {
    pub source_schema: Option<String>,
    #[serde(default)]
    pub migrated_at_ms: Option<i64>,
}

/// User-defined collapsible group in the Bots sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BotCustomGroupState {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
}

/// Persisted list sort mode for Bots & Group Rooms in the Bots sidebar.
///
/// Defaults to [`Self::Created`] (ascending by creation time) so Bots stay
/// anchored at stable positions instead of jumping when background messages or
/// routines arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BotSidebarSortMode {
    Manual,
    Name,
    Updated,
    #[default]
    #[serde(other)]
    Created,
}

impl BotSidebarSortMode {
    /// All selectable list sort modes in menu display order.
    pub const ALL: [Self; 4] = [Self::Created, Self::Manual, Self::Name, Self::Updated];

    /// Whether this is the default mode, allowing compact serialization.
    pub const fn is_created(&self) -> bool {
        matches!(self, Self::Created)
    }
}

/// Persisted independent sort mode for a Bot's direct topics (sessions).
///
/// Defaults to [`Self::Created`] (newest opened topic first) while keeping the
/// main home topic pinned first and archived topics folded at the bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BotTopicSortMode {
    Updated,
    Name,
    #[default]
    #[serde(other)]
    Created,
}

impl BotTopicSortMode {
    /// All selectable topic sort modes in menu display order.
    pub const ALL: [Self; 3] = [Self::Created, Self::Updated, Self::Name];

    /// Whether this is the default mode, allowing compact serialization.
    pub const fn is_created(&self) -> bool {
        matches!(self, Self::Created)
    }
}

/// Per-authority Bot sidebar organization state (pinned favorites, custom
/// collapsible Bot groups, Bot-to-group assignments, short Bot display tags,
/// and manual Bot order).
///
/// Strictly isolated per runtime authority (`local`, `server:<id>`, etc.) so
/// switching between instances never leaks or overwrites another instance's
/// Bot groups, pins, tags, or manual ordering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BotSidebarAuthorityState {
    #[serde(default)]
    pub pinned_keys: Vec<String>,
    #[serde(default)]
    pub groups: Vec<BotCustomGroupState>,
    #[serde(default)]
    pub bot_group_assignments: BTreeMap<String, String>,
    #[serde(default)]
    pub bot_tags: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bot_order: Vec<String>,
}

impl BotSidebarAuthorityState {
    pub fn is_empty(&self) -> bool {
        self.pinned_keys.is_empty()
            && self.groups.is_empty()
            && self.bot_group_assignments.is_empty()
            && self.bot_tags.is_empty()
            && self.bot_order.is_empty()
    }

    pub fn normalize(&mut self) {
        let mut seen_pins = BTreeSet::new();
        self.pinned_keys.retain_mut(|key| {
            let trimmed = key.trim().chars().take(128).collect::<String>();
            if trimmed.is_empty() || !seen_pins.insert(trimmed.clone()) {
                return false;
            }
            *key = trimmed;
            true
        });
        if self.pinned_keys.len() > 64 {
            self.pinned_keys.truncate(64);
        }

        let mut seen_group_ids = BTreeSet::new();
        self.groups.retain_mut(|group| {
            let id = group.id.trim().chars().take(64).collect::<String>();
            let name = group.name.trim().chars().take(48).collect::<String>();
            if id.is_empty() || name.is_empty() || !seen_group_ids.insert(id.clone()) {
                return false;
            }
            group.id = id;
            group.name = name;
            true
        });
        if self.groups.len() > 64 {
            self.groups.truncate(64);
            seen_group_ids = self.groups.iter().map(|g| g.id.clone()).collect();
        }

        self.bot_group_assignments = self
            .bot_group_assignments
            .iter()
            .filter_map(|(bot_id, group_id)| {
                let bid = bot_id.trim();
                let gid = group_id.trim();
                if bid.is_empty() || !seen_group_ids.contains(gid) {
                    None
                } else {
                    Some((bid.to_string(), gid.to_string()))
                }
            })
            .collect();

        self.bot_tags = self
            .bot_tags
            .iter()
            .filter_map(|(bot_id, tag)| {
                let bid = bot_id.trim();
                let clean_tag: String = tag.trim().chars().take(24).collect();
                if bid.is_empty() || clean_tag.is_empty() {
                    None
                } else {
                    Some((bid.to_string(), clean_tag))
                }
            })
            .take(512)
            .collect();

        let mut seen_order = BTreeSet::new();
        self.bot_order.retain_mut(|bot_id| {
            let trimmed = bot_id.trim().chars().take(128).collect::<String>();
            if trimmed.is_empty() || !seen_order.insert(trimmed.clone()) {
                return false;
            }
            *bot_id = trimmed;
            true
        });
        if self.bot_order.len() > 512 {
            self.bot_order.truncate(512);
        }
    }
}

/// Persisted organization preferences for the Bots sidebar (workspace enable
/// switch, list & topic sort modes, per-authority pinned favorites / custom
/// Bot groups / assignments / short Bot tags / manual Bot order, unread badge
/// visibility, and right inspector drawer width).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSidebarUiState {
    /// Whether Bot workspace mode and sidebar switcher are enabled (while the
    /// Developer Bot beta flag is active).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// Persisted sort mode for the Bot & Group Room lists.
    #[serde(default, skip_serializing_if = "BotSidebarSortMode::is_created")]
    pub sort_mode: BotSidebarSortMode,
    /// Persisted independent sort mode for a Bot's direct topics.
    #[serde(default, skip_serializing_if = "BotTopicSortMode::is_created")]
    pub topic_sort_mode: BotTopicSortMode,
    /// Runtime authority currently loaded into the live `pinned_keys`, `groups`,
    /// `bot_group_assignments`, `bot_tags`, and `bot_order` fields. `None` means
    /// [`SidebarUiState::LOCAL_AUTHORITY`] for backward compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrangement_authority: Option<String>,
    #[serde(default)]
    pub pinned_keys: Vec<String>,
    #[serde(default)]
    pub groups: Vec<BotCustomGroupState>,
    #[serde(default)]
    pub bot_group_assignments: BTreeMap<String, String>,
    #[serde(default)]
    pub bot_tags: BTreeMap<String, String>,
    /// Persisted manual display order of Bot IDs for the active authority.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bot_order: Vec<String>,
    /// Parked per-authority Bot sidebar states for authorities other than
    /// [`Self::active_authority`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authority_states: BTreeMap<String, BotSidebarAuthorityState>,
    #[serde(default)]
    pub inspector_width: Option<u32>,
    /// Whether the `Projects | Bots` sidebar switcher shows unread count badges
    /// on the Bots tab.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_unread_badge: bool,
}

impl Default for BotSidebarUiState {
    fn default() -> Self {
        Self {
            enabled: true,
            sort_mode: BotSidebarSortMode::Created,
            topic_sort_mode: BotTopicSortMode::Created,
            arrangement_authority: None,
            pinned_keys: Vec::new(),
            groups: Vec::new(),
            bot_group_assignments: BTreeMap::new(),
            bot_tags: BTreeMap::new(),
            bot_order: Vec::new(),
            authority_states: BTreeMap::new(),
            inspector_width: None,
            show_unread_badge: true,
        }
    }
}

impl BotSidebarUiState {
    /// Authority whose Bot organization is currently loaded into the live fields.
    pub fn active_authority(&self) -> &str {
        self.arrangement_authority
            .as_deref()
            .unwrap_or(SidebarUiState::LOCAL_AUTHORITY)
    }

    /// Snapshot of the currently active authority's Bot sidebar organization.
    pub fn live_state(&self) -> BotSidebarAuthorityState {
        BotSidebarAuthorityState {
            pinned_keys: self.pinned_keys.clone(),
            groups: self.groups.clone(),
            bot_group_assignments: self.bot_group_assignments.clone(),
            bot_tags: self.bot_tags.clone(),
            bot_order: self.bot_order.clone(),
        }
    }

    /// Replaces the currently active authority's live Bot sidebar fields.
    pub fn set_live_state(&mut self, state: BotSidebarAuthorityState) {
        self.pinned_keys = state.pinned_keys;
        self.groups = state.groups;
        self.bot_group_assignments = state.bot_group_assignments;
        self.bot_tags = state.bot_tags;
        self.bot_order = state.bot_order;
    }

    /// Parks the live Bot sidebar state under the outgoing authority and loads
    /// the isolated state remembered for `authority`.
    pub fn switch_authority(&mut self, authority: &str) {
        let authority = authority.trim();
        if authority.is_empty() || self.active_authority() == authority {
            return;
        }
        let previous = self.active_authority().to_string();
        let mut live = self.live_state();
        live.normalize();
        if live.is_empty() {
            self.authority_states.remove(&previous);
        } else {
            self.authority_states.insert(previous, live);
        }
        let next = self.authority_states.remove(authority).unwrap_or_default();
        self.set_live_state(next);
        self.arrangement_authority = Some(authority.to_string());
        self.normalize();
    }

    /// Returns the Bot sidebar organization remembered for `authority` (live
    /// when `authority` is active, parked otherwise).
    pub fn state_for(&self, authority: &str) -> BotSidebarAuthorityState {
        let authority = authority.trim();
        if authority.is_empty() || self.active_authority() == authority {
            return self.live_state();
        }
        self.authority_states
            .get(authority)
            .cloned()
            .unwrap_or_default()
    }

    /// Mutates the Bot sidebar organization owned by `authority` without
    /// touching any other authority's state.
    pub fn mutate_state_for(
        &mut self,
        authority: &str,
        mutate: impl FnOnce(&mut BotSidebarAuthorityState),
    ) {
        let authority = authority.trim();
        if authority.is_empty() {
            return;
        }
        if self.active_authority() == authority {
            let mut state = self.live_state();
            mutate(&mut state);
            state.normalize();
            self.set_live_state(state);
            return;
        }
        let mut state = self.authority_states.remove(authority).unwrap_or_default();
        mutate(&mut state);
        state.normalize();
        if !state.is_empty() {
            self.authority_states.insert(authority.to_string(), state);
        }
        self.normalize_authority_states();
    }

    fn normalize_authority_states(&mut self) {
        let active_authority = self.active_authority().to_string();
        self.authority_states = std::mem::take(&mut self.authority_states)
            .into_iter()
            .filter_map(|(authority, mut state)| {
                let authority = bounded_required(&authority, 128)?;
                if authority == active_authority {
                    return None;
                }
                state.normalize();
                (!state.is_empty()).then_some((authority, state))
            })
            .take(SidebarUiState::AUTHORITY_ARRANGEMENT_LIMIT)
            .collect();
    }

    pub fn normalize(&mut self) {
        self.arrangement_authority = bounded_optional(self.arrangement_authority.take(), 128);
        let mut live = self.live_state();
        live.normalize();
        self.set_live_state(live);
        self.normalize_authority_states();
        self.inspector_width = self.inspector_width.map(|w| w.clamp(280, 560));
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopUiStateV1 {
    pub schema_version: u32,
    pub source_app_version: String,
    pub appearance: AppearanceUiState,
    #[serde(default = "OnboardingUiState::legacy_missing")]
    pub onboarding: OnboardingUiState,
    #[serde(default)]
    pub whats_new: WhatsNewUiState,
    #[serde(default)]
    pub network_proxy: NetworkProxyUiState,
    /// AI Souls progress: the guardians whose encounter this user has won.
    #[serde(default)]
    pub arena: ArenaUiState,
    pub workbench: WorkbenchUiState,
    pub sidebar: SidebarUiState,
    #[serde(default)]
    pub bot_sidebar: BotSidebarUiState,
    /// Per-Bot Live Co-Pilot preferences keyed by `BotId` string.
    #[serde(default)]
    pub bot_live_configs: BTreeMap<String, vibex_core::BotLiveCoPilotConfig>,
    pub preview: PreviewUiState,
    /// Right-hand column presentation parked for the workspace state scopes
    /// that are not on screen, keyed by the scope owner (a project checkout or
    /// a session, depending on `workbench.workspace_state_scope`).
    #[serde(default)]
    pub workspace_layouts: BTreeMap<String, WorkspaceLayoutState>,
    /// The ad-hoc split of the session view, one per runtime authority, keyed
    /// the way `sidebar.arrangement_authority` is. It is local to this desktop:
    /// it never enters `SidebarOrganizationState`, so it is never synced to a
    /// remote client and never moves the sidebar revision. Omitted while no
    /// authority has one, so a document without a split keeps its bytes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub session_split: BTreeMap<String, crate::PaneLayout>,
    pub terminal: TerminalUiState,
    #[serde(default)]
    pub terminal_preferences: TerminalPreferencesUiState,
    /// Embedded browser panel preferences: the page a new tab opens and the
    /// engine the address bar searches with.
    #[serde(default)]
    pub browser: crate::BrowserUiState,
    /// Computer-use preferences: whether the Agent may drive this machine's
    /// desktop, how much approval it needs, and how long one call may take.
    #[serde(default)]
    pub computer: crate::ComputerUiState,
    /// Agent sessions that have opened the computer control preview, so the
    /// right rail can offer a quick entry button to reopen it embedded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computer_panel_session_ids: Vec<String>,
    /// Agent sessions that have opened the phone live preview, mapped to their
    /// last previewed device id so the right rail can reopen it embedded.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub phone_panel_session_devices: BTreeMap<String, String>,
    /// Phone-control preferences: whether a live preview may stream, and over
    /// which route.
    #[serde(default)]
    pub phone: crate::PhoneUiState,
    /// Global speech-to-text preferences shared by Bot Live Co-Pilot and voice input surfaces.
    #[serde(default)]
    pub speech: crate::SpeechUiState,
    /// Utility / Helper AI preferences: where one-shot helper calls go and how
    /// they run. Off until the user picks a source.
    #[serde(default)]
    pub helper_ai: crate::HelperAiUiState,
    /// Per-remote-authority Helper AI preferences keyed by remote runtime id,
    /// so each remote instance keeps its own provider/route selection without
    /// clobbering the local runtime's Helper AI configuration.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub helper_ai_by_authority: BTreeMap<String, crate::HelperAiUiState>,
    pub right_rail: RightRailUiState,
    #[serde(default)]
    pub session: SessionUiState,
    #[serde(default)]
    pub desktop_behavior: DesktopBehaviorUiState,
    #[serde(default)]
    pub message_reactions: MessageReactionsUiState,
    #[serde(default)]
    pub developer: DeveloperUiState,
    #[serde(default)]
    pub keyboard: KeyboardUiState,
    #[serde(default)]
    pub composer: ComposerUiState,
    #[serde(default)]
    pub terminal_tab_titles: BTreeMap<String, String>,
    #[serde(default)]
    pub agent_tab_order: Vec<String>,
    #[serde(default)]
    pub agent_sort_strategy: AgentSortStrategy,
    /// Which built-in tool panels each Agent receives. The Config Center's
    /// per-Agent icons are the only UI, and the runtime is told the same list
    /// at boot so a persisted "off" survives a restart.
    #[serde(default)]
    pub agent_tools: AgentToolPreferences,
    #[serde(default)]
    pub plugin_order_migrated: bool,
    /// Whether the user has dismissed the Provider sidebar's suggested route
    /// groups drawer. Once dismissed, it stays hidden by default until
    /// explicitly opened again.
    #[serde(default)]
    pub route_group_recommendations_dismissed: bool,
    pub migration: UiStateMigration,
}

impl Default for DesktopUiStateV1 {
    fn default() -> Self {
        Self {
            schema_version: DESKTOP_UI_STATE_SCHEMA_VERSION,
            source_app_version: env!("CARGO_PKG_VERSION").to_string(),
            appearance: AppearanceUiState::default(),
            onboarding: OnboardingUiState::default(),
            whats_new: WhatsNewUiState::default(),
            network_proxy: NetworkProxyUiState::default(),
            arena: ArenaUiState::default(),
            workbench: WorkbenchUiState::default(),
            sidebar: SidebarUiState::default(),
            bot_sidebar: BotSidebarUiState::default(),
            bot_live_configs: BTreeMap::new(),
            preview: PreviewUiState::default(),
            workspace_layouts: BTreeMap::new(),
            session_split: BTreeMap::new(),
            terminal: TerminalUiState::default(),
            terminal_preferences: TerminalPreferencesUiState::default(),
            browser: crate::BrowserUiState::default(),
            phone: crate::PhoneUiState::default(),
            speech: crate::SpeechUiState::default(),
            computer: crate::ComputerUiState::default(),
            computer_panel_session_ids: Vec::new(),
            phone_panel_session_devices: BTreeMap::new(),
            helper_ai: crate::HelperAiUiState::default(),
            helper_ai_by_authority: BTreeMap::new(),
            right_rail: RightRailUiState::default(),
            session: SessionUiState::default(),
            desktop_behavior: DesktopBehaviorUiState::default(),
            message_reactions: MessageReactionsUiState::default(),
            developer: DeveloperUiState::default(),
            keyboard: KeyboardUiState::default(),
            composer: ComposerUiState::default(),
            terminal_tab_titles: BTreeMap::new(),
            agent_tab_order: Vec::new(),
            agent_sort_strategy: AgentSortStrategy::default(),
            agent_tools: AgentToolPreferences::default(),
            plugin_order_migrated: false,
            route_group_recommendations_dismissed: false,
            migration: UiStateMigration::default(),
        }
    }
}

const fn default_window_scale_percent() -> u16 {
    100
}

impl DesktopUiStateV1 {
    pub fn normalize(&mut self) -> Result<(), UiStateError> {
        if self.schema_version != DESKTOP_UI_STATE_SCHEMA_VERSION {
            return Err(UiStateError::UnsupportedVersion(self.schema_version.into()));
        }
        self.source_app_version = bounded_required(&self.source_app_version, 80)
            .ok_or(UiStateError::Validation("source app version is empty"))?;
        self.onboarding.normalize();
        self.whats_new.normalize();
        self.computer.normalize();
        self.speech.normalize();
        self.helper_ai.normalize();
        self.helper_ai_by_authority = std::mem::take(&mut self.helper_ai_by_authority)
            .into_iter()
            .filter_map(|(authority_id, mut state)| {
                let key = bounded_required(&authority_id, 128)?;
                state.normalize();
                Some((key, state))
            })
            .take(128)
            .collect();
        self.arena.normalize();
        self.bot_sidebar.normalize();
        self.bot_live_configs = std::mem::take(&mut self.bot_live_configs)
            .into_iter()
            .filter_map(|(bot_id, mut cfg)| {
                let key = bounded_required(&bot_id, 128)?;
                cfg.idle_timeout_secs = cfg.clamped_idle_timeout_secs();
                Some((key, cfg))
            })
            .take(256)
            .collect();
        self.appearance.window_scale_percent = self.appearance.window_scale_percent.clamp(75, 200);
        self.appearance.interface_font.normalize(12);
        self.appearance.code_font.normalize(10);
        self.appearance.background_image.normalize();
        self.appearance.sidebar_frosted_glass_opacity_percent =
            self.appearance.sidebar_frosted_glass_opacity_percent.clamp(
                SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT,
                SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT,
            );
        self.appearance.terminal_opacity_percent =
            self.appearance.terminal_opacity_percent.clamp(60, 100);
        self.network_proxy.proxy_url = bounded_optional(self.network_proxy.proxy_url.take(), 2_048);
        self.network_proxy.bypass = self
            .network_proxy
            .bypass
            .trim()
            .chars()
            .take(2_048)
            .collect();
        self.workbench.active_tab =
            bounded_required(&self.workbench.active_tab, 80).unwrap_or_else(|| "agent".to_string());
        self.workbench.selected_workspace_id =
            bounded_optional(self.workbench.selected_workspace_id.take(), 256);
        self.workbench.repo_hub_workspace_id =
            bounded_optional(self.workbench.repo_hub_workspace_id.take(), 256);
        self.workbench.repo_hub.normalize();
        self.workbench.selected_session_id =
            bounded_optional(self.workbench.selected_session_id.take(), 256);
        self.workbench.selected_file_path =
            bounded_optional(self.workbench.selected_file_path.take(), 4_096);
        self.workbench.selected_git_path =
            bounded_optional(self.workbench.selected_git_path.take(), 4_096);
        self.workbench.sidebar_width =
            bounded_f32(self.workbench.sidebar_width, 256.0, 480.0, 320.0);
        self.workbench.preview_width =
            bounded_f32(self.workbench.preview_width, 360.0, 900.0, 520.0);
        self.workbench.right_rail_width =
            bounded_f32(self.workbench.right_rail_width, 224.0, 720.0, 336.0);
        normalize_bounded_ids(
            &mut self.workbench.favorite_project_directories,
            4_096,
            PROJECT_DIRECTORY_FAVORITE_LIMIT,
        );

        let mut sidebar_arrangement = self.sidebar.arrangement();
        SidebarUiState::normalize_arrangement(&mut sidebar_arrangement);
        self.sidebar.set_arrangement(sidebar_arrangement);
        self.sidebar.arrangement_authority =
            bounded_optional(self.sidebar.arrangement_authority.take(), 128)
                .filter(|authority| !authority.trim().is_empty());
        self.sidebar.normalize_authority_arrangements();
        self.sidebar.normalize_multi_instance_fields();
        self.sidebar.normalize_top_nav_fields();
        normalize_ids(&mut self.preview.pinned_tab_ids, 500);
        self.preview.focused_pane_id = bounded_optional(self.preview.focused_pane_id.take(), 256);
        self.preview.split_sizes =
            normalize_split_sizes(std::mem::take(&mut self.preview.split_sizes));
        self.preview.layout.normalize();
        normalize_preview_layouts(&mut self.preview.layout_scopes, None, None);
        self.session.side_chat_sessions = std::mem::take(&mut self.session.side_chat_sessions)
            .into_iter()
            .filter_map(|(parent_id, side_chat_id)| {
                let parent_id = bounded_required(&parent_id, 256)?;
                let side_chat_id = bounded_required(&side_chat_id, 256)?;
                (parent_id != side_chat_id).then_some((parent_id, side_chat_id))
            })
            .collect();
        normalize_workspace_layouts(&mut self.workspace_layouts);
        normalize_session_splits(&mut self.session_split);
        let mut recovery = crate::EditorBufferRegistry::default();
        recovery.restore_recovery(std::mem::take(&mut self.preview.editor_recovery));
        self.preview.editor_recovery = recovery.recovery_snapshot();
        self.preview.editor_autosave_delay_ms =
            clamp_editor_autosave_delay_ms(self.preview.editor_autosave_delay_ms);
        normalize_ids(&mut self.terminal.tab_order, 500);
        self.terminal.selected_terminal_id =
            bounded_optional(self.terminal.selected_terminal_id.take(), 256);
        normalize_ids(&mut self.right_rail.activity_order, 200);
        normalize_set(&mut self.right_rail.activity_hidden, 200);
        normalize_ids(&mut self.computer_panel_session_ids, 200);
        self.phone_panel_session_devices = std::mem::take(&mut self.phone_panel_session_devices)
            .into_iter()
            .filter_map(|(session_id, device_id)| {
                let session_id = bounded_optional(Some(session_id), 256)?;
                let device_id = bounded_optional(Some(device_id), 256)?;
                Some((session_id, device_id))
            })
            .take(200)
            .collect();
        self.right_rail.selected_activity_id =
            bounded_optional(self.right_rail.selected_activity_id.take(), 256);
        normalize_ids(&mut self.composer.terminal_ids, 64);
        normalize_composer_queue(&mut self.composer.queue);
        normalize_composer_prompt_drafts(&mut self.composer.prompt_drafts);
        self.terminal_preferences.shell =
            bounded_optional(self.terminal_preferences.shell.take(), 4_096);
        self.browser.normalize();
        self.session.new_session_transports_by_agent =
            std::mem::take(&mut self.session.new_session_transports_by_agent)
                .into_iter()
                .take(64)
                .collect();
        self.composer.normalize_runtime_preferences();
        self.keyboard.shortcuts = std::mem::take(&mut self.keyboard.shortcuts)
            .into_iter()
            .filter_map(|(action, keystroke)| {
                let action = bounded_required(&action, 80)?;
                let keystroke = bounded_required(&keystroke, 80)?;
                Some((action, keystroke))
            })
            .take(KEYBOARD_SHORTCUT_OVERRIDE_LIMIT)
            .collect();
        normalize_set(&mut self.session.auto_continue_project_ids, 1_000);
        normalize_set(&mut self.session.auto_continue_disabled_project_ids, 1_000);
        normalize_set(&mut self.session.auto_continue_paused_session_ids, 1_000);
        normalize_set(&mut self.session.auto_continue_stopped_session_ids, 1_000);
        self.session.auto_continue_session_overrides =
            std::mem::take(&mut self.session.auto_continue_session_overrides)
                .into_iter()
                .filter_map(|(session_id, enabled)| {
                    bounded_required(&session_id, 256).map(|session_id| (session_id, enabled))
                })
                .take(2_000)
                .collect();
        self.session.dismissed_permission_alerts =
            std::mem::take(&mut self.session.dismissed_permission_alerts)
                .into_iter()
                .filter_map(|(session_id, signature)| {
                    bounded_required(&session_id, 256).zip(bounded_required(&signature, 4_096))
                })
                .take(2_000)
                .collect();
        normalize_ids(&mut self.agent_tab_order, 256);
        self.agent_tools.normalize();
        self.terminal_tab_titles = std::mem::take(&mut self.terminal_tab_titles)
            .into_iter()
            .filter_map(|(key, value)| {
                let key = bounded_required(&key, 256)?;
                let value = bounded_required(&value, 160)?;
                Some((key, value))
            })
            .take(500)
            .collect();
        self.migration.source_schema = bounded_optional(self.migration.source_schema.take(), 160);
        Ok(())
    }

    pub fn cleanup_stale_ids(&mut self, references: &UiStateReferences) {
        // An empty set is a valid authoritative result when the database has
        // no records.  Treating it as "unknown" would retain stale ids after a
        // user removed the last workspace/session/terminal.
        self.sidebar
            .project_order
            .retain(|id| references.project_ids.contains(id));
        self.sidebar
            .collapsed_project_ids
            .retain(|id| references.project_ids.contains(id));
        self.sidebar
            .project_location_preferences
            .retain(|id, _| references.project_ids.contains(id));
        self.sidebar
            .workspace_order
            .retain(|project_id, workspace_ids| {
                if !references.project_ids.contains(project_id) {
                    return false;
                }
                workspace_ids.retain(|id| references.workspace_ids.contains(id));
                !workspace_ids.is_empty()
            });
        self.sidebar
            .project_appearances
            .retain(|id, _| references.project_ids.contains(id));
        self.sidebar
            .collapsed_workspace_ids
            .retain(|id| references.workspace_ids.contains(id));
        self.sidebar
            .worktree_titles
            .retain(|id, _| references.workspace_ids.contains(id));
        self.sidebar
            .session_order
            .retain(|id| references.session_ids.contains(id));
        self.sidebar
            .pinned_session_ids
            .retain(|id| references.session_ids.contains(id));
        self.sidebar
            .organization
            .cleanup_references(&references.project_ids, &references.session_ids);
        self.session
            .auto_continue_project_ids
            .retain(|id| references.project_ids.contains(id));
        self.session
            .auto_continue_disabled_project_ids
            .retain(|id| references.project_ids.contains(id));
        self.session
            .auto_continue_session_overrides
            .retain(|id, _| references.session_ids.contains(id));
        self.session
            .auto_continue_paused_session_ids
            .retain(|id| references.session_ids.contains(id));
        self.session
            .auto_continue_stopped_session_ids
            .retain(|id| references.session_ids.contains(id));
        self.session
            .dismissed_permission_alerts
            .retain(|id, _| references.session_ids.contains(id));
        self.session
            .side_chat_sessions
            .retain(|parent_id, side_chat_id| {
                parent_id != side_chat_id
                    && references.session_ids.contains(parent_id)
                    && references.session_ids.contains(side_chat_id)
            });
        self.terminal
            .tab_order
            .retain(|id| references.terminal_ids.contains(id));
        self.composer
            .terminal_ids
            .retain(|id| references.terminal_ids.contains(id));
        self.terminal_tab_titles
            .retain(|id, _| references.terminal_ids.contains(id));
        self.preview.layout.tabs.retain(|_, tab| {
            !matches!(&tab.target, crate::PreviewTarget::Terminal { terminal_id } if !references.terminal_ids.contains(terminal_id))
                && !matches!(&tab.target, crate::PreviewTarget::SideChat { session_id } if !references.session_ids.contains(session_id))
                && !matches!(&tab.target, crate::PreviewTarget::RightRailTool { tool_id, .. } if matches!(tool_id.as_str(), "child-agents" | "computer" | "phone"))
        });
        self.preview.layout.normalize();
        self.preview.layout_scopes.retain(|owner, _| {
            references.workspace_ids.contains(owner) || references.session_ids.contains(owner)
        });
        normalize_preview_layouts(
            &mut self.preview.layout_scopes,
            Some(&references.terminal_ids),
            Some(&references.session_ids),
        );
        self.preview
            .pinned_tab_ids
            .retain(|id| self.preview.layout.tabs.contains_key(id));
        // A parked right-hand column belongs to a project checkout in project
        // scope and to a session in session scope, so it survives while either
        // reference still exists.
        self.workspace_layouts.retain(|owner, _| {
            references.workspace_ids.contains(owner) || references.session_ids.contains(owner)
        });
        normalize_workspace_layouts(&mut self.workspace_layouts);
        if self
            .terminal
            .selected_terminal_id
            .as_ref()
            .is_some_and(|id| !references.terminal_ids.contains(id))
        {
            self.terminal.selected_terminal_id = None;
        }
        let selected_workspace_is_stale = self
            .workbench
            .selected_workspace_id
            .as_ref()
            .is_some_and(|id| !references.workspace_ids.contains(id));
        if selected_workspace_is_stale {
            self.workbench.selected_workspace_id = None;
            self.workbench.selected_session_id = None;
            self.workbench.selected_file_path = None;
            self.workbench.selected_git_path = None;
            self.terminal.selected_terminal_id = None;
            self.preview = PreviewUiState::default();
        }
        if self
            .workbench
            .repo_hub_workspace_id
            .as_ref()
            .is_some_and(|id| !references.workspace_ids.contains(id))
        {
            self.workbench.repo_hub_workspace_id = None;
            self.workbench.repo_hub.clear_workspace_selections();
        }
        if self
            .workbench
            .selected_session_id
            .as_ref()
            .is_some_and(|id| !references.session_ids.contains(id))
        {
            self.workbench.selected_session_id = None;
        }
        self.right_rail
            .activity_order
            .retain(|id| references.plugin_ids.contains(id));
        if self
            .right_rail
            .selected_activity_id
            .as_ref()
            .is_some_and(|id| !references.plugin_ids.contains(id))
        {
            self.right_rail.selected_activity_id = None;
        }
    }

    /// Returns the persisted Live Co-Pilot configuration for `bot_id`, falling
    /// back to autonomy-aware defaults when none has been saved yet.
    pub fn bot_live_config_for(
        &self,
        bot_id: &vibex_core::BotId,
        autonomy: vibex_core::BotAutonomyPreset,
    ) -> vibex_core::BotLiveCoPilotConfig {
        self.bot_live_configs
            .get(bot_id.as_str())
            .cloned()
            .map(|mut cfg| {
                cfg.idle_timeout_secs = cfg.clamped_idle_timeout_secs();
                cfg
            })
            .unwrap_or_else(|| vibex_core::BotLiveCoPilotConfig::default_for_autonomy(autonomy))
    }

    /// Persists normalized Live Co-Pilot preferences for `bot_id`.
    pub fn set_bot_live_config(
        &mut self,
        bot_id: &vibex_core::BotId,
        mut config: vibex_core::BotLiveCoPilotConfig,
    ) {
        let Some(key) = bounded_required(bot_id.as_str(), 128) else {
            return;
        };
        config.idle_timeout_secs = config.clamped_idle_timeout_secs();
        self.bot_live_configs.insert(key, config);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UiStateReferences {
    pub project_ids: BTreeSet<String>,
    pub workspace_ids: BTreeSet<String>,
    pub session_ids: BTreeSet<String>,
    pub terminal_ids: BTreeSet<String>,
    pub plugin_ids: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct UiStateStore {
    path: PathBuf,
    corrupt_backup_limit: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiStateLoad {
    pub state: DesktopUiStateV1,
    pub existed_on_disk: bool,
    pub recovered_corrupt_state: bool,
    pub corrupt_backup_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiStateBackupMetadata {
    pub schema: String,
    pub source_file: String,
    pub backup_file: String,
    pub size_bytes: u64,
    pub checksum: String,
    pub source_schema: Option<String>,
}

impl UiStateStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            corrupt_backup_limit: DEFAULT_CORRUPT_BACKUP_LIMIT,
        }
    }

    pub fn with_corrupt_backup_limit(mut self, limit: usize) -> Self {
        self.corrupt_backup_limit = limit.max(1);
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Read the current state without renaming or writing any files.  Desktop
    /// shells use this for their first frame before the runtime home lock is
    /// available; corruption quarantine is deferred to `load_or_default` after
    /// the lock has been acquired.
    pub fn load_read_only(&self) -> Result<UiStateLoad, UiStateError> {
        self.load_internal(None)
    }

    pub fn load_or_default(&self, now_ms: i64) -> Result<UiStateLoad, UiStateError> {
        self.load_internal(Some(now_ms))
    }

    fn load_internal(&self, quarantine_at_ms: Option<i64>) -> Result<UiStateLoad, UiStateError> {
        let bytes = match read_bounded_ui_state_bytes(&self.path)? {
            BoundedUiStateRead::Missing => {
                return Ok(UiStateLoad {
                    state: DesktopUiStateV1::default(),
                    existed_on_disk: false,
                    recovered_corrupt_state: false,
                    corrupt_backup_path: None,
                });
            }
            BoundedUiStateRead::Oversized => {
                let backup = quarantine_at_ms
                    .map(|now_ms| self.back_up_corrupt_state(now_ms))
                    .transpose()?;
                return Ok(UiStateLoad {
                    state: DesktopUiStateV1::default(),
                    existed_on_disk: true,
                    recovered_corrupt_state: true,
                    corrupt_backup_path: backup,
                });
            }
            BoundedUiStateRead::Bytes(bytes) => bytes,
        };
        match decode_and_migrate(&bytes) {
            Ok(mut state) => {
                state.normalize()?;
                if state.onboarding.flow_version == 0
                    && state.onboarding.outcome == OnboardingOutcome::Pending
                {
                    state.onboarding.mark_auto_skipped(quarantine_at_ms);
                }
                Ok(UiStateLoad {
                    state,
                    existed_on_disk: true,
                    recovered_corrupt_state: false,
                    corrupt_backup_path: None,
                })
            }
            Err(UiStateError::UnsupportedVersion(version)) => {
                Err(UiStateError::UnsupportedVersion(version))
            }
            Err(_) => {
                let backup = quarantine_at_ms
                    .map(|now_ms| self.back_up_corrupt_state(now_ms))
                    .transpose()?;
                Ok(UiStateLoad {
                    state: DesktopUiStateV1::default(),
                    existed_on_disk: true,
                    recovered_corrupt_state: true,
                    corrupt_backup_path: backup,
                })
            }
        }
    }

    pub fn save(&self, state: &DesktopUiStateV1) -> Result<(), UiStateError> {
        let mut normalized = state.clone();
        normalized.normalize()?;
        let mut bytes = serde_json::to_vec_pretty(&normalized)?;
        bytes.push(b'\n');
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        write_atomic_private(&self.path, &bytes)?;
        Ok(())
    }

    /// Copy the versioned UI-state file into an explicit backup directory and
    /// return only bounded metadata.  The caller is responsible for pairing
    /// this artifact with the SQLite backup manifest.
    pub fn backup_snapshot(
        &self,
        backup_dir: impl AsRef<Path>,
        now_ms: i64,
    ) -> Result<UiStateBackupMetadata, UiStateError> {
        let backup_dir = backup_dir.as_ref();
        fs::create_dir_all(backup_dir)?;
        let source = self.path.clone();
        if !source.exists() {
            self.save(&DesktopUiStateV1::default())?;
        }
        let state = self.load_or_default(now_ms)?.state;
        if !source.exists() {
            self.save(&state)?;
        }
        let bytes = match read_bounded_ui_state_bytes(&source)? {
            BoundedUiStateRead::Bytes(bytes) => bytes,
            BoundedUiStateRead::Missing => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "desktop UI state source file missing during backup",
                )
                .into());
            }
            BoundedUiStateRead::Oversized => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "desktop UI state source file exceeds maximum size",
                )
                .into());
            }
        };
        let source_name = source
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("desktop-ui-state.json");
        let backup = backup_dir.join(format!("{source_name}.backup-{now_ms}.json"));
        write_atomic_private(&backup, &bytes)?;
        let checksum = sha256_bytes(&bytes);
        Ok(UiStateBackupMetadata {
            schema: "desktop-ui-state-backup.v2".to_string(),
            source_file: source_name.to_string(),
            backup_file: backup
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("desktop-ui-state.json")
                .to_string(),
            size_bytes: bytes.len() as u64,
            checksum,
            source_schema: state.migration.source_schema,
        })
    }

    fn back_up_corrupt_state(&self, now_ms: i64) -> Result<PathBuf, UiStateError> {
        let name = self
            .path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("desktop-ui-state.json");
        let backup = self
            .path
            .with_file_name(format!("{name}.corrupt-{now_ms}.json"));
        fs::rename(&self.path, &backup)?;
        self.prune_corrupt_backups()?;
        Ok(backup)
    }

    fn prune_corrupt_backups(&self) -> Result<(), UiStateError> {
        self.prune_corrupt_backups_with_scan_limit(MAX_UI_STATE_BACKUP_SCAN_ENTRIES)
    }

    fn prune_corrupt_backups_with_scan_limit(
        &self,
        max_scan_entries: usize,
    ) -> Result<(), UiStateError> {
        let Some(parent) = self.path.parent() else {
            return Ok(());
        };
        let prefix = format!(
            "{}.corrupt-",
            self.path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("desktop-ui-state.json")
        );
        let mut backups = fs::read_dir(parent)?
            .take(max_scan_entries)
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_type()
                    .is_ok_and(|ft| !ft.is_symlink() && ft.is_file())
            })
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|value| value.to_str())
                    .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".json"))
            })
            .collect::<Vec<_>>();
        backups.sort();
        let remove_count = backups.len().saturating_sub(self.corrupt_backup_limit);
        for path in backups.into_iter().take(remove_count) {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

const MAX_UI_STATE_BACKUP_SCAN_ENTRIES: usize = 4_096;

fn sha256_bytes(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Debug, Clone)]
pub struct ThrottledUiStateWriter {
    store: UiStateStore,
    delay_ms: u64,
    pending: Option<DesktopUiStateV1>,
    flush_at_ms: Option<i64>,
}

impl ThrottledUiStateWriter {
    pub fn new(store: UiStateStore, delay_ms: u64) -> Self {
        Self {
            store,
            delay_ms: delay_ms.clamp(MIN_UI_STATE_WRITE_DELAY_MS, MAX_UI_STATE_WRITE_DELAY_MS),
            pending: None,
            flush_at_ms: None,
        }
    }

    pub fn queue(&mut self, state: DesktopUiStateV1, now_ms: i64) {
        self.pending = Some(state);
        self.flush_at_ms
            .get_or_insert_with(|| now_ms.saturating_add(self.delay_ms as i64));
    }

    pub fn flush_if_due(&mut self, now_ms: i64) -> Result<bool, UiStateError> {
        if self.flush_at_ms.is_none_or(|deadline| now_ms < deadline) {
            return Ok(false);
        }
        self.flush()?;
        Ok(true)
    }

    pub fn flush(&mut self) -> Result<(), UiStateError> {
        let Some(state) = self.pending.as_ref() else {
            self.flush_at_ms = None;
            return Ok(());
        };
        self.store.save(state)?;
        self.pending = None;
        self.flush_at_ms = None;
        Ok(())
    }

    pub fn has_pending_write(&self) -> bool {
        self.pending.is_some()
    }
}

fn decode_and_migrate(bytes: &[u8]) -> Result<DesktopUiStateV1, UiStateError> {
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    let version = value
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    match version {
        0 => migrate_v0(value),
        1 => Ok(serde_json::from_value(value)?),
        other => Err(UiStateError::UnsupportedVersion(other)),
    }
}

fn migrate_v0(value: serde_json::Value) -> Result<DesktopUiStateV1, UiStateError> {
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase")]
    struct V0 {
        theme: Option<ThemeMode>,
        locale: Option<LocaleMode>,
        active_tab: Option<String>,
        sidebar_width: Option<f32>,
        right_rail_width: Option<f32>,
    }
    let old: V0 = serde_json::from_value(value)?;
    let mut state = DesktopUiStateV1::default();
    state.appearance.theme = old.theme.unwrap_or_default();
    state.appearance.locale = old.locale.unwrap_or_default();
    if let Some(active_tab) = old.active_tab {
        state.workbench.active_tab = active_tab;
    }
    if let Some(width) = old.sidebar_width {
        state.workbench.sidebar_width = width;
    }
    if let Some(width) = old.right_rail_width {
        state.workbench.right_rail_width = width;
    }
    state.migration.source_schema = Some("desktop-ui-state.v0".to_string());
    Ok(state)
}

fn bounded_required(value: &str, max_chars: usize) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.chars().take(max_chars).collect())
}

fn bounded_optional(value: Option<String>, max_chars: usize) -> Option<String> {
    value.and_then(|value| bounded_required(&value, max_chars))
}

fn bounded_f32(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

fn normalize_ids(ids: &mut Vec<String>, limit: usize) {
    normalize_bounded_ids(ids, 256, limit);
}

fn normalize_bounded_ids(ids: &mut Vec<String>, max_chars: usize, limit: usize) {
    let mut seen = BTreeSet::new();
    *ids = std::mem::take(ids)
        .into_iter()
        .filter_map(|id| bounded_required(&id, max_chars))
        .filter(|id| seen.insert(id.clone()))
        .take(limit)
        .collect();
}

fn normalize_set(ids: &mut BTreeSet<String>, limit: usize) {
    let mut values = ids.iter().cloned().collect::<Vec<_>>();
    normalize_ids(&mut values, limit);
    *ids = values.into_iter().collect();
}

fn bounded_composer_queue_attachment_uri(value: Option<String>) -> Option<String> {
    let value = value?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("data:") {
        return (trimmed.len() <= COMPOSER_QUEUE_DATA_URI_MAX_CHARS
            || trimmed.chars().count() <= COMPOSER_QUEUE_DATA_URI_MAX_CHARS)
            .then(|| trimmed.to_string());
    }
    Some(
        trimmed
            .chars()
            .take(COMPOSER_QUEUE_ATTACHMENT_URI_MAX_CHARS)
            .collect(),
    )
}

/// Normalize the persisted pre-send queue.
///
/// An entry without a session to send to, or with nothing left to send, is not
/// a message the reader lined up. Ids are only local element ids, so duplicates
/// from a hand-edited file are renumbered instead of dropped — the message
/// matters, its serial does not.
fn normalize_composer_queue(queue: &mut Vec<ComposerQueueEntry>) {
    let mut normalized = std::mem::take(queue)
        .into_iter()
        .filter_map(|mut entry| {
            entry.session_id = bounded_required(&entry.session_id, 256)?;
            entry.text = entry
                .text
                .chars()
                .take(COMPOSER_QUEUE_TEXT_MAX_CHARS)
                .collect();
            entry.attachments.truncate(COMPOSER_QUEUE_ATTACHMENT_LIMIT);
            entry.mentions.truncate(vibex_core::VIBEX_USE_MAX_MENTIONS);
            for mention in &mut entry.mentions {
                mention.label = bounded_optional(mention.label.take(), 256);
            }
            let mut seen_mentions = BTreeSet::new();
            entry.mentions.retain(|mention| {
                let encoded = mention.encode();
                vibex_core::VibexUseMention::parse(&encoded).is_some()
                    && seen_mentions.insert(encoded)
            });
            for attachment in &mut entry.attachments {
                attachment.label = attachment.label.chars().take(4_096).collect();
                attachment.mime_type = bounded_optional(attachment.mime_type.take(), 256);
                attachment.uri = bounded_composer_queue_attachment_uri(attachment.uri.take());
            }
            if entry.text.trim().is_empty() && entry.attachments.is_empty() {
                return None;
            }
            if entry.scheduled_at_ms.is_some_and(|at_ms| at_ms <= 0) {
                return None;
            }
            if let Some(command) = entry.command.as_mut() {
                command.command_id = bounded_optional(command.command_id.take(), 256);
                command.command_text = bounded_required(&command.command_text, 4_096)?;
                command.command_name = bounded_optional(command.command_name.take(), 256);
                command.arguments = bounded_optional(command.arguments.take(), 4_096);
            }
            // A key the submission path would refuse cannot dedupe anything, so
            // it is treated as absent: the message is still the reader's, and a
            // fresh key is minted for it rather than turning the entry into an
            // unsendable one.
            entry.dispatch_key = bounded_optional(
                entry.dispatch_key.take(),
                vibex_core::MAX_MESSAGE_IDEMPOTENCY_KEY_LEN,
            );
            Some(entry)
        })
        .collect::<Vec<_>>();
    let keep_from = normalized.len().saturating_sub(COMPOSER_QUEUE_LIMIT);
    normalized.drain(..keep_from);
    let mut next_id = normalized
        .iter()
        .map(|entry| entry.id)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
        .max(1);
    let mut seen = BTreeSet::new();
    for entry in &mut normalized {
        if entry.id == 0 || !seen.insert(entry.id) {
            entry.id = next_id;
            seen.insert(entry.id);
            next_id = next_id.saturating_add(1).max(1);
        }
    }
    *queue = normalized;
}

fn bounded_draft_attachment_uri(value: Option<String>) -> Option<String> {
    let value = value?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix(COMPOSER_DRAFT_BLOB_URI_PREFIX) {
        return draft_blob_file_name_is_valid(rest).then(|| trimmed.to_string());
    }
    bounded_composer_queue_attachment_uri(Some(trimmed.to_string()))
}

fn normalize_draft_line_breaks(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

fn normalize_composer_prompt_drafts(drafts: &mut Vec<ComposerPromptDraftEntry>) {
    let _ = normalize_composer_prompt_drafts_returning_evicted(drafts);
}

fn normalize_composer_prompt_drafts_returning_evicted(
    drafts: &mut Vec<ComposerPromptDraftEntry>,
) -> Vec<ComposerPromptDraftEntry> {
    let mut normalized = std::mem::take(drafts)
        .into_iter()
        .filter_map(|mut entry| {
            entry.authority_id = bounded_optional(Some(entry.authority_id), 128)
                .unwrap_or_else(default_draft_authority_id);
            entry.scope = match entry.scope {
                ComposerDraftScope::NewSession { project_id } => ComposerDraftScope::NewSession {
                    project_id: bounded_optional(project_id, 256),
                },
                ComposerDraftScope::Session { session_id } => ComposerDraftScope::Session {
                    session_id: bounded_required(&session_id, 256)?,
                },
            };
            entry.source_label = bounded_optional(entry.source_label.take(), 256);
            entry.text = normalize_draft_line_breaks(&entry.text)
                .chars()
                .take(COMPOSER_PROMPT_DRAFT_TEXT_MAX_CHARS)
                .collect();

            // Validate persisted atomic token ranges against the normalized text.
            let mut tokens = std::mem::take(&mut entry.tokens)
                .into_iter()
                .filter_map(|mut token| {
                    token.id = bounded_required(&token.id, 512)?;
                    if token.start >= token.end
                        || token.end > entry.text.len()
                        || !entry.text.is_char_boundary(token.start)
                        || !entry.text.is_char_boundary(token.end)
                        || entry.text.get(token.start..token.end) != Some(token.text.as_str())
                    {
                        return None;
                    }
                    Some(token)
                })
                .collect::<Vec<_>>();
            tokens.sort_by_key(|token| (token.start, token.end));
            let mut non_overlapping =
                Vec::with_capacity(tokens.len().min(COMPOSER_PROMPT_DRAFT_TOKEN_LIMIT));
            let mut last_end = 0usize;
            for token in tokens {
                if token.start < last_end {
                    continue;
                }
                last_end = token.end;
                non_overlapping.push(token);
                if non_overlapping.len() >= COMPOSER_PROMPT_DRAFT_TOKEN_LIMIT {
                    break;
                }
            }
            entry.tokens = non_overlapping;

            let utf16_len = u32::try_from(entry.text.encode_utf16().count()).unwrap_or(u32::MAX);
            entry
                .attachments
                .truncate(COMPOSER_PROMPT_DRAFT_ATTACHMENT_LIMIT);
            for attachment in &mut entry.attachments {
                attachment.label = attachment.label.chars().take(4_096).collect();
                attachment.mime_type = bounded_optional(attachment.mime_type.take(), 256);
                attachment.uri = bounded_draft_attachment_uri(attachment.uri.take());
                if let Some(offset) = attachment.inline_text_offset {
                    attachment.inline_text_offset = Some(offset.min(utf16_len));
                }
            }

            if let Some(mut command) = entry.command.take()
                && let Some(command_text) = bounded_required(&command.command_text, 4_096)
            {
                command.command_id = bounded_optional(command.command_id.take(), 256);
                command.command_text = command_text;
                command.command_name = bounded_optional(command.command_name.take(), 256);
                command.arguments = bounded_optional(command.arguments.take(), 4_096);
                entry.command = Some(command);
            }

            if entry.text.trim().is_empty() && entry.attachments.is_empty() {
                return None;
            }
            Some(entry)
        })
        .collect::<Vec<_>>();

    // Newest first, preserving insertion order on equal timestamps.
    normalized.sort_by_key(|entry| std::cmp::Reverse(entry.created_at_ms));

    let mut seen_ids = BTreeSet::new();
    let mut seq = 1u64;
    for entry in &mut normalized {
        let valid_id = bounded_required(&entry.id, 128);
        if let Some(id) = valid_id
            && seen_ids.insert(id.clone())
        {
            entry.id = id;
            continue;
        }
        loop {
            let candidate = format!("draft_{seq}");
            seq = seq.saturating_add(1);
            if seen_ids.insert(candidate.clone()) {
                entry.id = candidate;
                break;
            }
        }
    }

    let evicted = if normalized.len() > COMPOSER_PROMPT_DRAFT_LIMIT {
        normalized.split_off(COMPOSER_PROMPT_DRAFT_LIMIT)
    } else {
        Vec::new()
    };
    *drafts = normalized;
    evicted
}

/// Normalize the multi-tab preview layouts parked for the scopes that are not
/// on screen.
///
/// `terminal_ids` is `None` while loading persisted state, where the
/// authoritative terminal list is not known yet, and `Some` during stale-id
/// cleanup so a parked layout cannot keep a tab for a terminal that is gone.
fn normalize_preview_layouts(
    layouts: &mut BTreeMap<String, crate::PreviewState>,
    terminal_ids: Option<&BTreeSet<String>>,
    session_ids: Option<&BTreeSet<String>>,
) {
    let mut normalized = std::mem::take(layouts)
        .into_iter()
        .filter_map(|(owner, mut layout)| {
            let owner = bounded_required(&owner, 256)?;
            if let Some(terminal_ids) = terminal_ids {
                layout.tabs.retain(|_, tab| {
                    !matches!(&tab.target, crate::PreviewTarget::Terminal { terminal_id } if !terminal_ids.contains(terminal_id))
                });
            }
            if let Some(session_ids) = session_ids {
                layout.tabs.retain(|_, tab| {
                    !matches!(&tab.target, crate::PreviewTarget::SideChat { session_id } if !session_ids.contains(session_id))
                });
            }
            layout.tabs.retain(|_, tab| {
                !matches!(&tab.target, crate::PreviewTarget::RightRailTool { tool_id, .. } if matches!(tool_id.as_str(), "child-agents" | "computer" | "phone"))
            });
            layout.normalize();
            (!layout.is_empty()).then_some((owner, layout))
        })
        .collect::<Vec<_>>();
    if normalized.len() > SCOPED_LAYOUT_LIMIT {
        // Keep the scopes that opened a preview tab most recently: those are
        // the layouts a user is most likely to come back to.
        normalized.sort_by(|left, right| {
            newest_preview_tab_ms(&right.1).cmp(&newest_preview_tab_ms(&left.1))
        });
        normalized.truncate(SCOPED_LAYOUT_LIMIT);
    }
    *layouts = normalized.into_iter().collect();
}

fn newest_preview_tab_ms(layout: &crate::PreviewState) -> i64 {
    layout
        .tabs
        .values()
        .map(|tab| tab.created_at_ms)
        .max()
        .unwrap_or(i64::MIN)
}

/// Normalize the parked right-hand column layouts.
///
/// An entry that carries no panel at all is dropped: it would be
/// indistinguishable from a scope that has never been opened, and dropping it
/// keeps a long session history from growing the file.
fn normalize_workspace_layouts(layouts: &mut BTreeMap<String, WorkspaceLayoutState>) {
    *layouts = std::mem::take(layouts)
        .into_iter()
        .filter_map(|(owner, mut layout)| {
            let owner = bounded_required(&owner, 256)?;
            layout.right_rail_width = bounded_f32(
                layout.right_rail_width,
                256.0,
                480.0,
                default_right_rail_width(),
            );
            layout.preview_width =
                bounded_f32(layout.preview_width, 360.0, 900.0, default_preview_width());
            layout.right_rail_activity_id =
                bounded_optional(layout.right_rail_activity_id.take(), 256);
            (layout.preview_visible || layout.right_rail_visible).then_some((owner, layout))
        })
        .take(SCOPED_LAYOUT_LIMIT)
        .collect();
}

/// Bounds the ad-hoc splits parked per runtime authority. A split that has
/// nothing left to split is the plain session view, so it is not kept.
fn normalize_session_splits(splits: &mut BTreeMap<String, crate::PaneLayout>) {
    *splits = std::mem::take(splits)
        .into_iter()
        .filter_map(|(authority, mut layout)| {
            let authority = bounded_required(&authority, 128)?;
            layout.normalize_persisted();
            (!layout.has_nothing_to_split()).then_some((authority, layout))
        })
        .take(SESSION_SPLIT_AUTHORITY_LIMIT)
        .collect();
}

fn normalize_runtime_selection(selection: &mut SessionRuntimeSelection) -> bool {
    if let vibex_core::RuntimeModelSelection::Explicit { model_id } = &mut selection.model {
        let Some(normalized) = bounded_runtime_value(model_id, 512) else {
            return false;
        };
        *model_id = normalized;
    }
    selection.reasoning_effort = match selection.reasoning_effort.take() {
        Some(value) => {
            let Some(value) = bounded_runtime_value(&value, 128) else {
                return false;
            };
            Some(value)
        }
        None => None,
    };
    selection.mode_id = match selection.mode_id.take() {
        Some(value) => {
            let Some(value) = bounded_runtime_value(&value, 128) else {
                return false;
            };
            Some(value)
        }
        None => None,
    };
    if selection.config_values.len() > 64 {
        return false;
    }
    let Some(config_values) = std::mem::take(&mut selection.config_values)
        .into_iter()
        .map(|(key, value)| {
            Some((
                bounded_runtime_value(&key, 160)?,
                bounded_runtime_value(&value, 256)?,
            ))
        })
        .collect::<Option<BTreeMap<_, _>>>()
    else {
        return false;
    };
    selection.config_values = config_values;
    true
}

fn normalize_runtime_selection_preferences(
    selections: Vec<SessionRuntimeSelection>,
) -> Vec<SessionRuntimeSelection> {
    let mut normalized = Vec::<SessionRuntimeSelection>::new();
    for mut selection in selections {
        if !normalize_runtime_selection(&mut selection) {
            continue;
        }
        if let Some(existing) = normalized
            .iter_mut()
            .find(|existing| runtime_selection_identity_matches(existing, &selection))
        {
            *existing = selection;
        } else if normalized.len() < RUNTIME_SELECTION_PREFERENCE_LIMIT {
            normalized.push(selection);
        }
    }
    normalized
}

fn runtime_selection_identity_matches(
    left: &SessionRuntimeSelection,
    right: &SessionRuntimeSelection,
) -> bool {
    left.agent_id == right.agent_id
        && left.auth_source == right.auth_source
        && left.model == right.model
}

fn bounded_runtime_value(value: &str, max_chars: usize) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && value.chars().count() <= max_chars).then(|| value.to_string())
}

fn normalize_split_sizes(sizes: Vec<f32>) -> Vec<f32> {
    let mut sizes = sizes
        .into_iter()
        .filter(|size| size.is_finite() && *size > 0.0)
        .take(16)
        .collect::<Vec<_>>();
    if sizes.is_empty() {
        return vec![1.0];
    }
    let total = sizes.iter().sum::<f32>();
    for size in &mut sizes {
        *size /= total;
    }
    sizes
}

enum BoundedUiStateRead {
    Missing,
    Oversized,
    Bytes(Vec<u8>),
}

fn read_bounded_bytes_from_reader<R: Read>(
    reader: R,
    max_bytes: u64,
) -> io::Result<BoundedUiStateRead> {
    let mut bytes = Vec::new();
    reader
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Ok(BoundedUiStateRead::Oversized);
    }
    Ok(BoundedUiStateRead::Bytes(bytes))
}

fn read_bounded_ui_state_bytes(path: &Path) -> io::Result<BoundedUiStateRead> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(BoundedUiStateRead::Missing);
        }
        Err(error) => return Err(error),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "desktop UI state path is not a regular file",
        ));
    }
    if meta.len() > MAX_UI_STATE_FILE_BYTES {
        return Ok(BoundedUiStateRead::Oversized);
    }
    read_bounded_bytes_from_reader(file, MAX_UI_STATE_FILE_BYTES)
}

fn create_unique_private_sibling_temp(target: &Path) -> io::Result<(PathBuf, File)> {
    let name = target
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("desktop-ui-state.json");
    let pid = std::process::id();
    for _ in 0..1024 {
        let seq = UI_STATE_TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp_path = target.with_file_name(format!(".{name}.tmp-{pid}-{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&temp_path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&temp_path);
                        return Err(error);
                    }
                }
                return Ok((temp_path, file));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique private temporary file",
    ))
}

fn write_atomic_private(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let (temp_path, mut file) = create_unique_private_sibling_temp(target)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace_file(&temp_path, target)?;
        sync_parent(target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

#[cfg(not(target_os = "windows"))]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(target_os = "windows")]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let source_wide = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let destination_wide = destination
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();

    let mut attempt = 0u64;
    loop {
        let result = unsafe {
            MoveFileExW(
                source_wide.as_ptr(),
                destination_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if result != 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if fs::symlink_metadata(destination).is_ok_and(|meta| meta.is_dir()) {
            return Err(err);
        }
        let retryable = matches!(
            err.kind(),
            io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
        ) || err.raw_os_error() == Some(32);
        if !retryable || attempt >= 32 {
            return Err(err);
        }
        attempt += 1;
        std::thread::sleep(std::time::Duration::from_millis(attempt.min(10)));
    }
}

fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn message_reactions_default_on_and_decode_from_an_older_state() {
        let state: MessageReactionsUiState =
            serde_json::from_str("{}").expect("an older state has no reaction section");
        assert!(state.enabled);

        let state: MessageReactionsUiState =
            serde_json::from_str(r#"{"enabled":false}"#).expect("an explicit off survives");
        assert!(!state.enabled);

        // The retired feature-epoch field must not make an older file fail.
        let state: MessageReactionsUiState =
            serde_json::from_str(r#"{"enabled":true,"sinceMs":123}"#)
                .expect("an older epoch is ignored");
        assert!(state.enabled);
    }

    #[test]
    fn auto_update_session_title_defaults_on_and_decodes_from_older_state() {
        let legacy: SessionUiState =
            serde_json::from_str(r#"{"contentWidth":"standard","turnPreviewRail":true}"#)
                .expect("an older session state omits autoUpdateSessionTitle");
        assert!(legacy.auto_update_session_title);

        let disabled: SessionUiState = serde_json::from_str(
            r#"{"contentWidth":"standard","turnPreviewRail":true,"autoUpdateSessionTitle":false}"#,
        )
        .expect("an explicit off survives");
        assert!(!disabled.auto_update_session_title);
    }

    #[test]
    fn predict_session_input_defaults_on_and_decodes_from_older_state() {
        let legacy: SessionUiState =
            serde_json::from_str(r#"{"contentWidth":"standard","turnPreviewRail":true}"#)
                .expect("an older session state omits predictSessionInput");
        assert!(legacy.predict_session_input);

        let disabled: SessionUiState = serde_json::from_str(
            r#"{"contentWidth":"standard","turnPreviewRail":true,"predictSessionInput":false}"#,
        )
        .expect("an explicit off survives");
        assert!(!disabled.predict_session_input);
    }

    #[test]
    fn inline_code_highlight_and_file_hover_preview_default_on() {
        let legacy: SessionUiState =
            serde_json::from_str(r#"{"contentWidth":"standard","turnPreviewRail":true}"#)
                .expect("older session state omits new session extension flags");
        assert!(legacy.inline_code_highlight_enabled);
        assert!(legacy.file_hover_preview_enabled);

        let disabled: SessionUiState = serde_json::from_str(
            r#"{"contentWidth":"standard","turnPreviewRail":true,"inlineCodeHighlightEnabled":false,"fileHoverPreviewEnabled":false}"#,
        )
        .expect("explicit false survives round trip");
        assert!(!disabled.inline_code_highlight_enabled);
        assert!(!disabled.file_hover_preview_enabled);
    }

    #[test]
    fn runtime_model_favorites_are_scoped_to_the_agent_source_and_model() {
        let mut composer = ComposerUiState::default();
        let claude = AgentId::parse("claude").expect("agent id");
        let codex = AgentId::parse("codex").expect("agent id");
        let account = RuntimeAuthSource::agent_account(vibex_core::AgentAuthContextId::new());
        let provider = RuntimeAuthSource::provider_profile(vibex_core::ProviderProfileId::new());

        assert!(!composer.is_runtime_model_favorite(&claude, &account, "model:opus"));
        assert!(composer.toggle_runtime_model_favorite(&claude, &account, "model:opus"));
        assert!(composer.is_runtime_model_favorite(&claude, &account, "model:opus"));
        // The same model id under another source is a different star.
        assert!(!composer.is_runtime_model_favorite(&claude, &provider, "model:opus"));
        assert!(composer.toggle_runtime_model_favorite(&claude, &provider, "model:opus"));
        // The same source and model under another Agent is a different star.
        assert!(!composer.is_runtime_model_favorite(&codex, &account, "model:opus"));
        assert!(composer.toggle_runtime_model_favorite(&codex, &account, "model:opus"));
        assert_eq!(composer.favorite_runtime_models.len(), 3);
        assert!(!composer.toggle_runtime_model_favorite(&claude, &account, "model:opus"));
        assert_eq!(composer.favorite_runtime_models.len(), 2);
        assert!(composer.is_runtime_model_favorite(&codex, &account, "model:opus"));
    }

    #[test]
    fn runtime_model_favorites_stay_bounded_and_keep_insertion_order() {
        let mut composer = ComposerUiState::default();
        let agent = AgentId::parse("claude").expect("agent id");
        let source = RuntimeAuthSource::agent_account(vibex_core::AgentAuthContextId::new());
        for index in 0..RUNTIME_MODEL_FAVORITE_LIMIT + 3 {
            composer.toggle_runtime_model_favorite(&agent, &source, &format!("model:{index}"));
        }
        assert_eq!(
            composer.favorite_runtime_models.len(),
            RUNTIME_MODEL_FAVORITE_LIMIT
        );
        // The oldest stars are evicted first, so the newest one survives.
        assert!(!composer.is_runtime_model_favorite(&agent, &source, "model:0"));
        assert!(composer.is_runtime_model_favorite(
            &agent,
            &source,
            &format!("model:{}", RUNTIME_MODEL_FAVORITE_LIMIT + 2)
        ));
    }

    #[test]
    fn runtime_selection_usage_counts_sources_and_models() {
        let mut composer = ComposerUiState::default();
        let agent = AgentId::parse("claude").expect("agent id");
        let provider = RuntimeAuthSource::provider_profile(vibex_core::ProviderProfileId::new());
        let other = RuntimeAuthSource::provider_profile(vibex_core::ProviderProfileId::new());
        let selection = |model: &str| SessionRuntimeSelection {
            auth_source: provider.clone(),
            ..SessionRuntimeSelection::provider(
                agent.clone(),
                vibex_core::ProviderProfileId::parse("provider_unused").unwrap(),
                model,
            )
        };
        composer.record_runtime_selection_use(&selection("model:opus"));
        composer.record_runtime_selection_use(&selection("model:opus"));
        composer.record_runtime_selection_use(&selection("model:sonnet"));
        assert_eq!(
            composer.runtime_selection_use_count(&selection("model:opus")),
            2
        );
        assert_eq!(composer.runtime_auth_source_use_count(&agent, &provider), 3);
        assert_eq!(composer.runtime_auth_source_use_count(&agent, &other), 0);
    }

    /// The pre-send queue is shell state like any other: it has to survive a
    /// restart with its deadlines intact, and a hand-edited or stale file must
    /// not be able to make it unbounded.
    #[test]
    fn the_persisted_composer_queue_round_trips_and_stays_bounded() {
        let session_id = format!("session_{}", "a".repeat(32));
        let selection = SessionRuntimeSelection::provider(
            AgentId::parse("claude").expect("agent id"),
            vibex_core::ProviderProfileId::parse("provider_local_default").expect("profile id"),
            "model:opus",
        );
        let entry = |id: u64, text: &str, scheduled_at_ms: Option<i64>| ComposerQueueEntry {
            id,
            session_id: session_id.clone(),
            desired_runtime: selection.clone(),
            text: text.to_string(),
            attachments: vec![MessageAttachment {
                label: "notes.md".to_string(),
                mime_type: Some("text/markdown".to_string()),
                uri: Some("file:///tmp/notes.md".to_string()),
                inline_text_offset: None,
            }],
            mentions: Vec::new(),
            command: None,
            scheduled_at_ms,
            dispatch_key: None,
        };
        let mut state = DesktopUiStateV1::default();
        state.composer.queue = vec![
            entry(4, "send this", Some(1_800_000_000_000)),
            entry(5, "  ", None),
            ComposerQueueEntry {
                session_id: String::new(),
                ..entry(6, "no session", None)
            },
            // A duplicate id would collide as an element id; the message stays,
            // its serial is renumbered.
            entry(4, "second message", None),
        ];
        state.normalize().expect("state normalizes");
        let queue = &state.composer.queue;
        assert_eq!(queue.len(), 3);
        assert_eq!(queue[0].text, "send this");
        assert_eq!(queue[0].scheduled_at_ms, Some(1_800_000_000_000));
        assert_eq!(queue[0].attachments.len(), 1);
        assert!(queue[1..].iter().all(|entry| entry.id != 4));
        assert_eq!(
            queue
                .iter()
                .map(|entry| entry.id)
                .collect::<BTreeSet<_>>()
                .len(),
            3
        );

        let mut overflowing = DesktopUiStateV1::default();
        overflowing.composer.queue = (0..COMPOSER_QUEUE_LIMIT as u64 + 5)
            .map(|id| entry(id + 1, &format!("message {id}"), None))
            .collect();
        overflowing.normalize().expect("state normalizes");
        assert_eq!(overflowing.composer.queue.len(), COMPOSER_QUEUE_LIMIT);
        // The oldest entries are the ones already sent; the tail is kept.
        assert_eq!(
            overflowing
                .composer
                .queue
                .first()
                .map(|entry| entry.text.as_str()),
            Some("message 5")
        );

        // What the shell writes is what the next launch reads back, and a state
        // file that predates the queue simply has none.
        let encoded = serde_json::to_string(&state).expect("state encodes");
        let decoded: DesktopUiStateV1 = serde_json::from_str(&encoded).expect("state decodes");
        assert_eq!(decoded.composer.queue, state.composer.queue);
        let legacy: ComposerUiState =
            serde_json::from_str(r#"{"terminalIds":[]}"#).expect("legacy composer state decodes");
        assert!(legacy.queue.is_empty());
    }

    #[test]
    fn normalization_preserves_inline_data_image_uris_in_composer_queue() {
        let selection = SessionRuntimeSelection::agent_default(
            AgentId::parse("codex").expect("valid agent id"),
            vibex_core::AgentAuthContextId::new(),
        );
        let large_data_uri = format!("data:image/png;base64,{}", "A".repeat(16_384));
        let overlong_file_uri = format!("file:///tmp/{}", "x".repeat(5_000));
        let mut state = DesktopUiStateV1::default();
        state.composer.queue = vec![ComposerQueueEntry {
            id: 1,
            session_id: "sess-1".into(),
            desired_runtime: selection,
            text: "check screenshot".into(),
            attachments: vec![
                vibex_core::MessageAttachment {
                    label: "pasted.png".into(),
                    mime_type: Some("image/png".into()),
                    uri: Some(large_data_uri.clone()),
                    inline_text_offset: Some(0),
                },
                vibex_core::MessageAttachment {
                    label: "long.txt".into(),
                    mime_type: Some("text/plain".into()),
                    uri: Some(overlong_file_uri),
                    inline_text_offset: None,
                },
            ],
            mentions: Vec::new(),
            command: None,
            scheduled_at_ms: None,
            dispatch_key: None,
        }];
        state.normalize().expect("state normalizes");
        let attachments = &state.composer.queue[0].attachments;
        assert_eq!(
            attachments[0].uri.as_deref(),
            Some(large_data_uri.as_str()),
            "inline data: image URIs must not be truncated at 4096 chars"
        );
        assert_eq!(
            attachments[1].uri.as_deref().map(str::len),
            Some(COMPOSER_QUEUE_ATTACHMENT_URI_MAX_CHARS),
            "non-data URIs remain bounded"
        );
    }

    #[test]
    fn workbench_defaults_keep_optional_right_panels_closed() {
        let state = WorkbenchUiState::default();
        assert!(!state.preview_visible);
        assert!(!state.right_rail_visible);
        assert_eq!(state.sidebar_width, 320.0);
        assert_eq!(state.preview_width, 520.0);
        assert_eq!(state.right_rail_width, 336.0);
        assert!(state.favorite_project_directories.is_empty());
    }

    #[test]
    fn normalization_bounds_starred_project_directories() {
        let mut state = DesktopUiStateV1::default();
        state.workbench.favorite_project_directories = vec![
            "  /home/ada/vibex  ".to_string(),
            "/home/ada/vibex".to_string(),
            String::new(),
            "/home/ada/notes".to_string(),
        ];
        state
            .workbench
            .favorite_project_directories
            .extend((0..PROJECT_DIRECTORY_FAVORITE_LIMIT).map(|index| format!("/tmp/{index}")));
        state.normalize().expect("state normalizes");
        let mut expected = vec!["/home/ada/vibex".to_string(), "/home/ada/notes".to_string()];
        expected
            .extend((0..PROJECT_DIRECTORY_FAVORITE_LIMIT - 2).map(|index| format!("/tmp/{index}")));
        assert_eq!(state.workbench.favorite_project_directories, expected);
    }

    #[test]
    fn preview_editor_preferences_default_when_reading_legacy_state() {
        let mut legacy = serde_json::to_value(PreviewUiState::default()).unwrap();
        let preview = legacy.as_object_mut().unwrap();
        preview.remove("editorSoftWrap");
        preview.remove("editorShowWhitespaces");
        preview.remove("editorAutosave");
        preview.remove("editorAutosaveDelayMs");

        let restored: PreviewUiState = serde_json::from_value(legacy).unwrap();
        assert!(!restored.editor_soft_wrap);
        assert!(!restored.editor_show_whitespaces);
        assert_eq!(restored.editor_autosave, EditorAutosaveMode::AfterDelay);
        assert_eq!(
            restored.editor_autosave_delay_ms,
            DEFAULT_EDITOR_AUTOSAVE_DELAY_MS
        );
    }

    #[test]
    fn editor_autosave_preferences_round_trip_through_json() {
        let state = PreviewUiState {
            editor_autosave: EditorAutosaveMode::OnFocusChange,
            editor_autosave_delay_ms: 2_500,
            ..Default::default()
        };

        let encoded = serde_json::to_value(&state).unwrap();
        assert_eq!(
            encoded["editorAutosave"],
            serde_json::json!("onFocusChange")
        );
        assert_eq!(encoded["editorAutosaveDelayMs"], serde_json::json!(2_500));

        let restored: PreviewUiState = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored, state);
    }

    #[test]
    fn proxy_mode_and_bypass_round_trip_through_json() {
        let state = NetworkProxyUiState {
            mode: NetworkProxyMode::Custom,
            proxy_url: Some("socks5://127.0.0.1:1080".to_string()),
            bypass: "localhost,127.0.0.1,::1,<local>".to_string(),
        };

        let encoded = serde_json::to_value(&state).unwrap();
        assert_eq!(encoded["mode"], serde_json::json!("custom"));
        assert_eq!(
            encoded["proxyUrl"],
            serde_json::json!("socks5://127.0.0.1:1080")
        );
        assert_eq!(
            encoded["bypass"],
            serde_json::json!("localhost,127.0.0.1,::1,<local>")
        );

        let restored: NetworkProxyUiState = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored, state);
    }

    #[test]
    fn legacy_proxy_toggle_decodes_into_a_mode() {
        let enabled: NetworkProxyUiState = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "proxyUrl": "http://127.0.0.1:7890",
        }))
        .unwrap();
        assert_eq!(enabled.mode, NetworkProxyMode::Custom);
        assert_eq!(enabled.proxy_url.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(enabled.bypass, DEFAULT_NETWORK_PROXY_BYPASS);

        let disabled: NetworkProxyUiState = serde_json::from_value(serde_json::json!({
            "enabled": false,
            "proxyUrl": "http://127.0.0.1:7890",
        }))
        .unwrap();
        assert_eq!(disabled.mode, NetworkProxyMode::System);
        assert_eq!(disabled.proxy_url.as_deref(), Some("http://127.0.0.1:7890"));

        let absent: NetworkProxyUiState = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(absent, NetworkProxyUiState::default());
    }

    #[test]
    fn an_explicitly_empty_proxy_bypass_list_survives_a_round_trip() {
        let state = NetworkProxyUiState {
            bypass: String::new(),
            ..NetworkProxyUiState::default()
        };
        let encoded = serde_json::to_value(&state).unwrap();
        assert_eq!(encoded["bypass"], serde_json::json!(""));

        let restored: NetworkProxyUiState = serde_json::from_value(encoded).unwrap();
        assert!(restored.bypass.is_empty());
    }

    fn session_layout(tabs: &[(&str, i64)]) -> crate::PreviewState {
        let mut layout = crate::PreviewState::default();
        for (path, created_at_ms) in tabs {
            layout
                .open(
                    crate::PreviewTarget::File {
                        path: (*path).to_string(),
                    },
                    None,
                    *created_at_ms,
                )
                .expect("fixture tab opens");
        }
        layout
    }

    #[test]
    fn session_preview_layouts_round_trip_through_json() {
        let state = PreviewUiState {
            layout_scopes: BTreeMap::from([(
                "session-a".to_string(),
                session_layout(&[("README.md", 10)]),
            )]),
            ..Default::default()
        };

        let encoded = serde_json::to_value(&state).unwrap();
        assert!(encoded["layoutScopes"]["session-a"].is_object());

        let restored: PreviewUiState = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored, state);
    }

    #[test]
    fn legacy_preview_state_without_scoped_layouts_still_decodes() {
        let mut legacy = serde_json::to_value(PreviewUiState::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("layoutScopes");

        let restored: PreviewUiState = serde_json::from_value(legacy).unwrap();
        assert!(restored.layout_scopes.is_empty());
    }

    #[test]
    fn normalization_drops_empty_and_malformed_session_preview_layouts() {
        let mut state = DesktopUiStateV1::default();
        state.preview.layout_scopes = BTreeMap::from([
            (
                "session-a".to_string(),
                session_layout(&[("README.md", 10)]),
            ),
            ("session-empty".to_string(), crate::PreviewState::default()),
            ("   ".to_string(), session_layout(&[("docs/notes.md", 20)])),
            ("session-temporary".to_string(), {
                let mut layout = crate::PreviewState::default();
                layout
                    .preview_file("scratch.rs", None, 30)
                    .expect("temporary tab opens");
                layout
            }),
        ]);

        state.normalize().expect("state normalizes");
        assert_eq!(
            state
                .preview
                .layout_scopes
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["session-a".to_string()]
        );
        assert!(
            state.preview.layout_scopes["session-a"]
                .tabs
                .contains_key("file:README.md")
        );
    }

    #[test]
    fn normalization_keeps_the_most_recent_session_preview_layouts() {
        let mut state = DesktopUiStateV1::default();
        state.preview.layout_scopes = (0..SCOPED_LAYOUT_LIMIT + 2)
            .map(|index| {
                (
                    format!("session-{index:03}"),
                    session_layout(&[("README.md", index as i64)]),
                )
            })
            .collect();

        state.normalize().expect("state normalizes");
        assert_eq!(state.preview.layout_scopes.len(), SCOPED_LAYOUT_LIMIT);
        assert!(!state.preview.layout_scopes.contains_key("session-000"));
        assert!(
            state
                .preview
                .layout_scopes
                .contains_key(&format!("session-{:03}", SCOPED_LAYOUT_LIMIT + 1))
        );
    }

    #[test]
    fn stale_cleanup_drops_unknown_session_and_terminal_preview_tabs() {
        let mut live = session_layout(&[("README.md", 10)]);
        live.open(
            crate::PreviewTarget::Terminal {
                terminal_id: "terminal-1".to_string(),
            },
            None,
            20,
        )
        .expect("terminal tab opens");
        let mut state = DesktopUiStateV1::default();
        state.preview.layout_scopes = BTreeMap::from([
            ("session-a".to_string(), live),
            (
                "session-gone".to_string(),
                session_layout(&[("docs/notes.md", 30)]),
            ),
        ]);

        state.cleanup_stale_ids(&UiStateReferences {
            session_ids: BTreeSet::from(["session-a".to_string()]),
            ..UiStateReferences::default()
        });

        assert_eq!(
            state
                .preview
                .layout_scopes
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["session-a".to_string()]
        );
        let layout = &state.preview.layout_scopes["session-a"];
        assert!(layout.tabs.contains_key("file:README.md"));
        assert!(!layout.tabs.contains_key("terminal:terminal-1"));
    }

    #[test]
    fn workspace_layout_state_round_trips_and_normalizes() {
        let mut state = DesktopUiStateV1::default();
        state.workbench.workspace_state_scope = WorkspaceStateScope::Session;
        state.workspace_layouts = BTreeMap::from([(
            "session-a".to_string(),
            WorkspaceLayoutState {
                right_rail_visible: true,
                right_rail_width: 9_000.0,
                right_rail_activity_id: Some("  rail_plugin_system_git  ".to_string()),
                preview_visible: true,
                preview_width: 1.0,
            },
        )]);

        state.normalize().expect("state normalizes");
        let layout = &state.workspace_layouts["session-a"];
        assert!(layout.right_rail_visible);
        assert_eq!(layout.right_rail_width, 480.0);
        assert_eq!(
            layout.right_rail_activity_id.as_deref(),
            Some("rail_plugin_system_git")
        );
        assert!(layout.preview_visible);
        assert_eq!(layout.preview_width, 360.0);

        let encoded = serde_json::to_value(&state).unwrap();
        assert_eq!(
            encoded["workbench"]["workspaceStateScope"],
            serde_json::json!("session")
        );
        assert!(encoded["workspaceLayouts"]["session-a"].is_object());
        let restored: DesktopUiStateV1 = serde_json::from_value(encoded).unwrap();
        assert_eq!(
            restored.workbench.workspace_state_scope,
            WorkspaceStateScope::Session
        );
        assert_eq!(restored.workspace_layouts, state.workspace_layouts);
    }

    #[test]
    fn normalization_drops_a_workspace_layout_with_both_panels_hidden() {
        let mut state = DesktopUiStateV1 {
            workspace_layouts: BTreeMap::from([
                (
                    "checkout-a".to_string(),
                    WorkspaceLayoutState {
                        right_rail_visible: false,
                        preview_visible: false,
                        ..WorkspaceLayoutState::default()
                    },
                ),
                (
                    "checkout-b".to_string(),
                    WorkspaceLayoutState {
                        preview_visible: true,
                        ..WorkspaceLayoutState::default()
                    },
                ),
            ]),
            ..DesktopUiStateV1::default()
        };

        state.normalize().expect("state normalizes");
        assert_eq!(
            state.workspace_layouts.keys().cloned().collect::<Vec<_>>(),
            vec!["checkout-b".to_string()]
        );
        // Sharing one column per project checkout is the default.
        assert_eq!(
            DesktopUiStateV1::default().workbench.workspace_state_scope,
            WorkspaceStateScope::Project
        );
    }

    #[test]
    fn stale_cleanup_drops_workspace_layouts_of_gone_scopes() {
        let mut state = DesktopUiStateV1 {
            workspace_layouts: BTreeMap::from([
                (
                    "checkout-a".to_string(),
                    WorkspaceLayoutState {
                        preview_visible: true,
                        ..Default::default()
                    },
                ),
                (
                    "session-gone".to_string(),
                    WorkspaceLayoutState {
                        right_rail_visible: true,
                        ..Default::default()
                    },
                ),
            ]),
            ..DesktopUiStateV1::default()
        };

        state.cleanup_stale_ids(&UiStateReferences {
            workspace_ids: BTreeSet::from(["checkout-a".to_string()]),
            ..UiStateReferences::default()
        });

        assert_eq!(
            state.workspace_layouts.keys().cloned().collect::<Vec<_>>(),
            vec!["checkout-a".to_string()]
        );
    }

    #[test]
    fn editor_autosave_policy_stays_bounded_and_explicit() {
        assert_eq!(
            EditorAutosaveMode::default(),
            EditorAutosaveMode::AfterDelay
        );
        assert_eq!(EditorAutosaveMode::Manual.idle_delay_ms(1_000), None);
        assert_eq!(EditorAutosaveMode::OnFocusChange.idle_delay_ms(1_000), None);
        assert_eq!(
            EditorAutosaveMode::AfterDelay.idle_delay_ms(1_000),
            Some(1_000)
        );
        assert_eq!(
            EditorAutosaveMode::AfterDelay.idle_delay_ms(0),
            Some(MIN_EDITOR_AUTOSAVE_DELAY_MS)
        );
        assert_eq!(
            EditorAutosaveMode::AfterDelay.idle_delay_ms(u64::MAX),
            Some(MAX_EDITOR_AUTOSAVE_DELAY_MS)
        );

        assert!(EditorAutosaveMode::OnFocusChange.saves_on_focus_change());
        assert!(!EditorAutosaveMode::AfterDelay.saves_on_focus_change());
        assert!(!EditorAutosaveMode::Manual.saves_on_focus_change());

        assert!(!EditorAutosaveMode::Manual.writes_pending_edits());
        assert!(EditorAutosaveMode::AfterDelay.writes_pending_edits());
        assert!(EditorAutosaveMode::OnFocusChange.writes_pending_edits());
    }

    #[test]
    fn normalize_clamps_a_hand_edited_autosave_delay() {
        let mut state = DesktopUiStateV1::default();
        state.preview.editor_autosave_delay_ms = 1;
        state.normalize().unwrap();
        assert_eq!(
            state.preview.editor_autosave_delay_ms,
            MIN_EDITOR_AUTOSAVE_DELAY_MS
        );

        state.preview.editor_autosave_delay_ms = 120_000;
        state.normalize().unwrap();
        assert_eq!(
            state.preview.editor_autosave_delay_ms,
            MAX_EDITOR_AUTOSAVE_DELAY_MS
        );
    }

    #[test]
    fn developer_preferences_default_off_and_round_trip() {
        let mut legacy = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("developer");
        let legacy: DesktopUiStateV1 = serde_json::from_value(legacy).unwrap();
        assert!(!legacy.developer.show_fps_monitor);

        // A state file written before the beta switches existed has no
        // `imChannelsBeta` or `workflowsBeta`, so the entries they gate stay
        // hidden rather than appearing for everyone on the upgrade.
        let mut before_beta = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        let dev_obj = before_beta["developer"].as_object_mut().unwrap();
        dev_obj.remove("imChannelsBeta");
        dev_obj.remove("workflowsBeta");
        let before_beta: DesktopUiStateV1 = serde_json::from_value(before_beta).unwrap();
        assert!(!before_beta.developer.im_channels_beta);
        assert!(!before_beta.developer.workflows_beta);

        // Retired developer flags (`fpsMonitorPlacement`, `sshRemoteRuntime`,
        // `vibexBotBeta`, `repoHubBeta`) are no longer stored preferences:
        // Vibex Bot and Repo Hub graduated from beta and are enabled by
        // default, so older state files carrying any of these keys must keep
        // loading cleanly without re-serializing them.
        let mut stored: serde_json::Value =
            serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        stored["developer"]["showFpsMonitor"] = serde_json::json!(true);
        stored["developer"]["fpsMonitorPlacement"] =
            serde_json::json!({ "top": 240.0, "right": 96.0 });
        stored["developer"]["sshRemoteRuntime"] = serde_json::json!(true);
        stored["developer"]["vibexBotBeta"] = serde_json::json!(false);
        stored["developer"]["repoHubBeta"] = serde_json::json!(false);
        let loaded: DesktopUiStateV1 = serde_json::from_value(stored).unwrap();
        assert!(loaded.developer.show_fps_monitor);

        let mut state = DesktopUiStateV1::default();
        assert!(!state.developer.workflows_beta);
        state.developer.show_fps_monitor = true;
        state.developer.im_channels_beta = true;
        state.developer.workflows_beta = true;
        state.normalize().unwrap();
        let serialized = serde_json::to_value(&state.developer).unwrap();
        assert_eq!(serialized["showFpsMonitor"], serde_json::json!(true));
        assert_eq!(serialized["imChannelsBeta"], serde_json::json!(true));
        assert_eq!(serialized["workflowsBeta"], serde_json::json!(true));
        assert!(
            serialized.get("fpsMonitorPlacement").is_none(),
            "the HUD opens in the middle of the window, so no placement is stored"
        );
        assert!(
            serialized.get("sshRemoteRuntime").is_none(),
            "the SSH remote runtime is no longer a stored preference"
        );
        assert!(
            serialized.get("vibexBotBeta").is_none(),
            "Vibex Bot graduated from beta and is no longer a stored developer flag"
        );
        assert!(
            serialized.get("repoHubBeta").is_none(),
            "Repo Hub graduated from beta and is no longer a stored developer flag"
        );
        let round_trip: DesktopUiStateV1 =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(round_trip.developer.show_fps_monitor);
        assert!(round_trip.developer.im_channels_beta);
        assert!(round_trip.developer.workflows_beta);
    }

    #[test]
    fn sidebar_organization_is_additive_and_round_trips() {
        let mut legacy = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        legacy["sidebar"]
            .as_object_mut()
            .unwrap()
            .remove("organization");
        let legacy: DesktopUiStateV1 = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            legacy.sidebar.organization,
            SidebarOrganizationState::default()
        );

        let mut state = DesktopUiStateV1::default();
        assert!(state.sidebar.organization.create_folder(
            "folder-a",
            "Planning",
            Some("project-a".into()),
            None,
        ));
        state.normalize().unwrap();
        let round_trip: DesktopUiStateV1 =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(round_trip.sidebar.organization, state.sidebar.organization);
    }

    #[test]
    fn switching_authority_keeps_one_arrangement_per_runtime() {
        let mut state = DesktopUiStateV1::default();
        state.sidebar.project_order = vec!["project-local".into()];
        state
            .sidebar
            .collapsed_project_ids
            .insert("project-local".into());
        assert!(state.sidebar.organization.create_folder(
            "folder-local",
            "Local work",
            Some("project-local".into()),
            None,
        ));

        state.sidebar.switch_authority("server:abc");
        assert_eq!(state.sidebar.active_authority(), "server:abc");
        assert!(state.sidebar.project_order.is_empty());
        assert!(state.sidebar.organization.folders.is_empty());
        assert!(state.sidebar.collapsed_project_ids.is_empty());

        state.sidebar.project_order = vec!["project-remote".into()];
        state
            .sidebar
            .switch_authority(SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(state.sidebar.project_order, vec!["project-local"]);
        assert!(
            state
                .sidebar
                .organization
                .folders
                .contains_key("folder-local")
        );
        assert!(
            state
                .sidebar
                .collapsed_project_ids
                .contains("project-local")
        );
        assert_eq!(
            state
                .sidebar
                .authority_arrangements
                .get("server:abc")
                .expect("the paired arrangement stays parked")
                .project_order,
            vec!["project-remote"]
        );

        // A parked arrangement survives a persist/reload cycle, and the active
        // authority stays out of the parked map.
        state.normalize().unwrap();
        assert!(
            !state
                .sidebar
                .authority_arrangements
                .contains_key(SidebarUiState::LOCAL_AUTHORITY)
        );
        let round_trip: DesktopUiStateV1 =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(
            round_trip.sidebar.authority_arrangements,
            state.sidebar.authority_arrangements
        );
        assert_eq!(
            round_trip.sidebar.active_authority(),
            SidebarUiState::LOCAL_AUTHORITY
        );
        assert_eq!(round_trip.sidebar.project_order, vec!["project-local"]);
    }

    #[test]
    fn a_parked_authority_keeps_answering_after_another_one_is_displayed() {
        let mut state = DesktopUiStateV1::default();
        state.sidebar.project_order = vec!["project-local".into()];
        state
            .sidebar
            .collapsed_project_ids
            .insert("project-local".into());

        // While the embedded authority is displayed the live fields are its
        // answer, which is what the sidebar bridge forwards.
        assert_eq!(
            state
                .sidebar
                .arrangement_for(SidebarUiState::LOCAL_AUTHORITY)
                .project_order,
            vec!["project-local"]
        );

        state.sidebar.switch_authority("server:abc");
        state.sidebar.project_order = vec!["project-remote".into()];
        state
            .sidebar
            .collapsed_project_ids
            .insert("project-remote".into());

        // The bridge belongs to the embedded runtime, so it must still answer
        // with the embedded arrangement rather than the displayed one.
        let parked = state
            .sidebar
            .arrangement_for(SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(parked.project_order, vec!["project-local"]);
        assert!(parked.collapsed_project_ids.contains("project-local"));
        assert!(!parked.collapsed_project_ids.contains("project-remote"));

        // The displayed authority keeps its own answer.
        let displayed = state.sidebar.arrangement_for("server:abc");
        assert_eq!(displayed.project_order, vec!["project-remote"]);

        // An authority nothing was ever remembered for is empty, not the live
        // arrangement misattributed to it.
        assert!(
            state
                .sidebar
                .arrangement_for("server:never-seen")
                .is_empty()
        );
    }

    #[test]
    fn legacy_sidebar_state_reads_as_the_local_authority() {
        let mut legacy = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        let sidebar = legacy["sidebar"].as_object_mut().unwrap();
        sidebar.remove("arrangementAuthority");
        sidebar.remove("authorityArrangements");
        sidebar["projectOrder"] = serde_json::json!(["project-legacy"]);

        let restored: DesktopUiStateV1 = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            restored.sidebar.active_authority(),
            SidebarUiState::LOCAL_AUTHORITY
        );
        assert_eq!(restored.sidebar.project_order, vec!["project-legacy"]);
        assert!(restored.sidebar.authority_arrangements.is_empty());
    }

    #[test]
    fn sidebar_session_sort_defaults_to_creation_and_round_trips() {
        let default = SidebarUiState::default();
        assert_eq!(default.session_sort, SidebarSessionSort::Created);
        let encoded = serde_json::to_value(&default).unwrap();
        assert!(encoded.get("sessionSort").is_none());

        let state = SidebarUiState {
            session_sort: SidebarSessionSort::Updated,
            ..Default::default()
        };
        let encoded = serde_json::to_value(&state).unwrap();
        assert_eq!(encoded["sessionSort"], serde_json::json!("updated"));
        let restored: SidebarUiState = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored.session_sort, SidebarSessionSort::Updated);

        // A state file written before the sort existed opens on the new default.
        let legacy: SidebarUiState = serde_json::from_value(serde_json::json!({
            "projectOrder": [],
            "sessionOrder": [],
            "pinnedSessionIds": [],
            "collapsedProjectIds": [],
        }))
        .unwrap();
        assert_eq!(legacy.session_sort, SidebarSessionSort::Created);
    }

    #[test]
    fn sidebar_multi_instance_scope_ordering_collapse_and_capacity_round_trip() {
        let legacy: SidebarUiState = serde_json::from_value(serde_json::json!({
            "projectOrder": [],
            "sessionOrder": [],
            "pinnedSessionIds": [],
            "collapsedProjectIds": [],
        }))
        .unwrap();
        assert_eq!(
            legacy.runtime_scope,
            SidebarRuntimeScope::Single {
                runtime_id: SidebarUiState::LOCAL_AUTHORITY.to_string(),
            }
        );
        assert!(legacy.runtime_order.is_empty());
        assert!(legacy.collapsed_runtime_ids.is_empty());
        let encoded_default = serde_json::to_value(&legacy).unwrap();
        assert!(encoded_default.get("runtimeScope").is_none());

        let available = vec![
            "local".to_string(),
            "ssh-gpu".to_string(),
            "wsl-ubuntu".to_string(),
        ];
        let mut state = SidebarUiState {
            runtime_scope: SidebarRuntimeScope::Online,
            ..Default::default()
        };
        assert_eq!(
            state.ordered_runtime_ids(&available),
            vec!["local", "ssh-gpu", "wsl-ubuntu"]
        );
        // Dragging local below ssh-gpu is allowed and persisted.
        assert!(state.reorder_runtime("local", "ssh-gpu", &available));
        assert_eq!(
            state.ordered_runtime_ids(&available),
            vec!["ssh-gpu", "local", "wsl-ubuntu"]
        );
        // Moving wsl-ubuntu to front works cleanly.
        assert!(state.move_runtime_to_front("wsl-ubuntu", &available));
        assert_eq!(
            state.ordered_runtime_ids(&available),
            vec!["wsl-ubuntu", "ssh-gpu", "local"]
        );
        // Relative before/after reordering supports exact insertion slots and ignores no-ops.
        assert!(!state.reorder_runtime_relative("wsl-ubuntu", "ssh-gpu", false, &available));
        assert!(state.reorder_runtime_relative("wsl-ubuntu", "ssh-gpu", true, &available));
        assert_eq!(
            state.ordered_runtime_ids(&available),
            vec!["ssh-gpu", "wsl-ubuntu", "local"]
        );
        assert!(state.reorder_runtime_relative("local", "ssh-gpu", false, &available));
        assert_eq!(
            state.ordered_runtime_ids(&available),
            vec!["local", "ssh-gpu", "wsl-ubuntu"]
        );
        assert!(state.reorder_runtime_relative("local", "wsl-ubuntu", true, &available));
        assert_eq!(
            state.ordered_runtime_ids(&available),
            vec!["ssh-gpu", "wsl-ubuntu", "local"]
        );
        assert!(state.move_runtime_to_front("wsl-ubuntu", &available));
        assert_eq!(
            state.ordered_runtime_ids(&available),
            vec!["wsl-ubuntu", "ssh-gpu", "local"]
        );
        // Collapsing toggles idempotently.
        assert!(state.toggle_runtime_collapsed("ssh-gpu"));
        assert!(state.is_runtime_collapsed("ssh-gpu"));
        assert!(!state.toggle_runtime_collapsed("ssh-gpu"));
        assert!(!state.is_runtime_collapsed("ssh-gpu"));
        assert!(state.toggle_runtime_collapsed("wsl-ubuntu"));

        // Serialization round-trip preserves Online / All / Single scopes.
        let encoded = serde_json::to_value(&state).unwrap();
        let restored: SidebarUiState = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored.runtime_scope, SidebarRuntimeScope::Online);
        assert_eq!(restored.runtime_order, state.runtime_order);
        assert!(restored.is_runtime_collapsed("wsl-ubuntu"));

        let all_state = SidebarUiState {
            runtime_scope: SidebarRuntimeScope::All,
            multi_instance_layout: SidebarMultiInstanceLayout::Tabs,
            ..Default::default()
        };
        let all_restored: SidebarUiState =
            serde_json::from_value(serde_json::to_value(&all_state).unwrap()).unwrap();
        assert_eq!(all_restored.runtime_scope, SidebarRuntimeScope::All);
        assert_eq!(
            all_restored.multi_instance_layout,
            SidebarMultiInstanceLayout::Tabs
        );
        assert_eq!(
            all_restored.multi_instance_layout.toggled(),
            SidebarMultiInstanceLayout::Grouped
        );

        // Authority arrangement capacity accommodates up to 64 authorities.
        assert_eq!(SidebarUiState::AUTHORITY_ARRANGEMENT_LIMIT, 64);
        let mut fleet = SidebarUiState::default();
        for i in 0..20 {
            fleet.mutate_arrangement_for(&format!("remote-{i:02}"), |arr| {
                arr.project_order.push(format!("project_{i:02}"));
            });
        }
        assert_eq!(fleet.authority_arrangements.len(), 20);
    }

    #[test]
    fn state_normalizes_fonts_layout_ids_and_split_sizes() {
        let mut state = DesktopUiStateV1::default();
        state.appearance.window_scale_percent = 250;
        state.appearance.interface_font.size = 99;
        state.appearance.code_font.weight = 1;
        state.workbench.sidebar_width = f32::NAN;
        state.sidebar.session_order = vec![" session_a ".into(), "session_a".into()];
        state.preview.split_sizes = vec![2.0, 2.0];
        state.normalize().unwrap();
        assert_eq!(state.appearance.window_scale_percent, 200);
        assert_eq!(state.appearance.interface_font.size, 24);
        assert_eq!(state.appearance.code_font.weight, 100);
        assert_eq!(state.workbench.sidebar_width, 320.0);
        assert_eq!(state.sidebar.session_order, vec!["session_a"]);
        assert_eq!(state.preview.split_sizes, vec![0.5, 0.5]);
    }

    #[test]
    fn sidebar_worktree_preferences_are_bounded_and_backward_compatible() {
        let mut state = DesktopUiStateV1::default();
        state.sidebar.hierarchy_mode = SidebarHierarchyMode::Detailed;
        state
            .sidebar
            .project_location_preferences
            .insert(" project-1 ".into(), NewSessionLocation::NewWorktree);
        state
            .sidebar
            .worktree_titles
            .insert(" workspace-1 ".into(), " Feature title ".into());
        state.sidebar.project_appearances.insert(
            " project-1 ".into(),
            SidebarProjectAppearance {
                logo: SidebarProjectLogo::Database,
                color: SidebarProjectLogoColor::Cyan,
                custom_logo_file: Some(format!("{}.png", "a".repeat(64))),
            },
        );
        state.normalize().unwrap();
        assert_eq!(state.sidebar.hierarchy_mode, SidebarHierarchyMode::Detailed);
        assert_eq!(
            state.sidebar.project_location_preferences.get("project-1"),
            Some(&NewSessionLocation::NewWorktree)
        );
        assert_eq!(
            state.sidebar.worktree_titles.get("workspace-1"),
            Some(&"Feature title".to_string())
        );
        assert_eq!(
            state.sidebar.project_appearances.get("project-1"),
            Some(&SidebarProjectAppearance {
                logo: SidebarProjectLogo::Database,
                color: SidebarProjectLogoColor::Cyan,
                custom_logo_file: Some(format!("{}.png", "a".repeat(64))),
            })
        );

        let round_trip: DesktopUiStateV1 =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(
            round_trip.sidebar.project_appearances,
            state.sidebar.project_appearances
        );
        let legacy_appearance: SidebarProjectAppearance =
            serde_json::from_value(serde_json::json!({"logo": "code", "color": "green"})).unwrap();
        assert_eq!(legacy_appearance.custom_logo_file, None);
        assert!(sidebar_project_custom_logo_file_is_valid(&format!(
            "{}.png",
            "f".repeat(64)
        )));
        assert!(!sidebar_project_custom_logo_file_is_valid("../icon.png"));

        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        let sidebar = value
            .get_mut("sidebar")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap();
        sidebar.remove("hierarchyMode");
        sidebar.remove("projectLocationPreferences");
        sidebar.remove("projectAppearances");
        sidebar.remove("collapsedWorkspaceIds");
        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(
            decoded.sidebar.hierarchy_mode,
            SidebarHierarchyMode::Compact
        );
        assert!(decoded.sidebar.project_location_preferences.is_empty());
        assert!(decoded.sidebar.project_appearances.is_empty());
        assert!(decoded.sidebar.collapsed_workspace_ids.is_empty());
    }

    #[test]
    fn session_display_preferences_are_backward_compatible() {
        assert!(SessionUiState::default().show_agent_generation_status);
        assert!(SessionUiState::default().enhanced_file_operation_display);
        assert!(
            !SessionUiState::default().auto_collapse_tool_calls,
            "tool activity keeps opening itself until the reader asks for folds"
        );
        assert_eq!(
            SessionUiState::default().reasoning_display_mode,
            ReasoningDisplayMode::LatestAtBottom
        );
        assert!(!SessionUiState::default().reasoning_expanded_by_default);
        assert_eq!(
            SessionUiState::default().reasoning_expansion_mode,
            ReasoningExpansionMode::Window
        );
        assert_eq!(SessionUiState::default().auto_archive_after_days, None);
        // Auto-continue ships on; an older file without the field reads as on
        // too, while an explicit saved value still wins.
        assert!(SessionUiState::default().auto_continue_enabled_by_default);
        assert!(
            SessionUiState::default()
                .auto_continue_disabled_project_ids
                .is_empty()
        );

        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        let session = value
            .get_mut("session")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap();
        session.remove("showAgentGenerationStatus");
        session.remove("enhancedCommandExecutionDisplay");
        session.remove("enhancedFileOperationDisplay");
        session.remove("autoCollapseToolCalls");
        session.remove("reasoningDisplayMode");
        session.remove("reasoningExpandedByDefault");
        session.remove("reasoningExpansionMode");
        session.remove("autoContinueEnabledByDefault");
        session.remove("autoContinueProjectIds");
        session.remove("autoContinueSessionOverrides");
        session.remove("autoContinuePausedSessionIds");
        session.remove("dismissedPermissionAlerts");
        session.remove("autoArchiveAfterDays");

        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();

        assert!(decoded.session.show_agent_generation_status);
        assert!(!decoded.session.enhanced_command_execution_display);
        assert!(decoded.session.enhanced_file_operation_display);
        assert!(!decoded.session.auto_collapse_tool_calls);
        assert_eq!(
            decoded.session.reasoning_display_mode,
            ReasoningDisplayMode::LatestAtBottom
        );
        assert!(!decoded.session.reasoning_expanded_by_default);
        assert_eq!(
            decoded.session.reasoning_expansion_mode,
            ReasoningExpansionMode::Window
        );
        assert!(decoded.session.auto_continue_enabled_by_default);
        assert!(
            decoded
                .session
                .auto_continue_disabled_project_ids
                .is_empty()
        );
        assert!(decoded.session.auto_continue_project_ids.is_empty());
        assert!(decoded.session.auto_continue_session_overrides.is_empty());
        assert!(decoded.session.auto_continue_paused_session_ids.is_empty());
        assert!(decoded.session.dismissed_permission_alerts.is_empty());
        // Automatic archiving is opt-in: state written before the setting
        // existed must come back with it off rather than with a default window.
        assert_eq!(decoded.session.auto_archive_after_days, None);

        let mut persisted = DesktopUiStateV1::default();
        persisted.session.auto_archive_after_days = Some(30);
        let round_tripped = decode_and_migrate(&serde_json::to_vec(&persisted).unwrap()).unwrap();
        assert_eq!(round_tripped.session.auto_archive_after_days, Some(30));

        // An explicit saved "off" is the reader's decision, not a missing
        // field, so it must survive the default changing to on.
        persisted.session.auto_continue_enabled_by_default = false;
        let round_tripped = decode_and_migrate(&serde_json::to_vec(&persisted).unwrap()).unwrap();
        assert!(!round_tripped.session.auto_continue_enabled_by_default);
    }

    /// Closing the window keeps Vibex running in the system tray unless the
    /// reader chose otherwise, so a state file with neither the current field
    /// nor its legacy boolean decodes to the background default.
    #[test]
    fn desktop_behavior_defaults_to_running_in_the_background_for_legacy_state() {
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value.as_object_mut().unwrap().remove("desktopBehavior");

        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();

        assert_eq!(
            decoded.desktop_behavior.close_behavior,
            CloseBehavior::RunInBackground
        );
        assert!(decoded.desktop_behavior.close_behavior.runs_in_background());
        assert!(!decoded.desktop_behavior.close_behavior.quits_on_close());
        assert_eq!(CloseBehavior::default(), CloseBehavior::RunInBackground);
    }

    /// State written before the close behaviour was a choice stored it as a
    /// `closeToTray` boolean. "Keep running" is the background behaviour and
    /// "quit on close" is the explicit exit, so a reader who turned the old
    /// switch off must not be quietly opted back into the tray.
    #[test]
    fn legacy_close_to_tray_boolean_decodes_into_the_close_behavior() {
        for (close_to_tray, expected) in [
            (true, CloseBehavior::RunInBackground),
            (false, CloseBehavior::Quit),
        ] {
            let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
            let behavior = value
                .get_mut("desktopBehavior")
                .and_then(serde_json::Value::as_object_mut)
                .unwrap();
            behavior.remove("closeBehavior");
            behavior.insert("closeToTray".into(), serde_json::Value::Bool(close_to_tray));

            let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();

            assert_eq!(decoded.desktop_behavior.close_behavior, expected);
        }
    }

    #[test]
    fn close_behavior_round_trips_and_is_written_by_name() {
        let mut state = DesktopUiStateV1::default();
        state.desktop_behavior.close_behavior = CloseBehavior::Quit;

        let value = serde_json::to_value(&state).unwrap();
        assert_eq!(
            value["desktopBehavior"]["closeBehavior"],
            serde_json::Value::String("quit".into())
        );
        assert!(value["desktopBehavior"].get("closeToTray").is_none());

        let decoded = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(decoded.desktop_behavior.close_behavior, CloseBehavior::Quit);
    }

    /// Both update preferences ship on, so a fresh installation and one that
    /// predates either field agree: the release downloads itself, the panel
    /// explains what is happening, and a staged release installs on quit.
    #[test]
    fn update_preferences_default_to_on_for_a_fresh_and_a_legacy_state() {
        let defaults = DesktopBehaviorUiState::default();
        assert!(defaults.show_update_prompts);
        assert!(defaults.auto_update);

        let mut legacy = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        let behavior = legacy
            .get_mut("desktopBehavior")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap();
        behavior.remove("showUpdatePrompts");
        behavior.remove("autoUpdate");

        let decoded = decode_and_migrate(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(decoded.desktop_behavior.show_update_prompts);
        assert!(decoded.desktop_behavior.auto_update);
    }

    /// Turning either preference off is the user's decision and has to survive
    /// the round trip instead of snapping back to the shipped default.
    #[test]
    fn disabled_update_preferences_survive_the_round_trip() {
        let mut state = DesktopUiStateV1::default();
        state.desktop_behavior.show_update_prompts = false;
        state.desktop_behavior.auto_update = false;

        let decoded = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();

        assert!(!decoded.desktop_behavior.show_update_prompts);
        assert!(!decoded.desktop_behavior.auto_update);
    }

    /// A stop is a persisted decision of its own, not a session pause.
    ///
    /// The two sets travel through the same file but mean different things: a
    /// stop holds back one turn and paints no badge, so it must not arrive as
    /// `autoContinuePausedSessionIds` — and it must actually survive the write
    /// and read, or the relaunch continues the turn the reader stopped.
    #[test]
    fn a_stopped_turn_round_trips_without_becoming_a_session_pause() {
        let mut state = DesktopUiStateV1::default();
        state
            .session
            .auto_continue_stopped_session_ids
            .insert("session_stopped".to_string());

        let decoded = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();

        assert!(
            decoded
                .session
                .auto_continue_stopped_session_ids
                .contains("session_stopped"),
            "the stop has to come back, or a relaunch continues the stopped turn"
        );
        assert!(
            decoded.session.auto_continue_paused_session_ids.is_empty(),
            "a stop is not the reader's session pause"
        );

        // A file written before the set existed still reads as "no stops", so
        // upgrading does not resurrect old turns.
        let mut legacy = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        legacy["session"]
            .as_object_mut()
            .unwrap()
            .remove("autoContinueStoppedSessionIds");
        let decoded = decode_and_migrate(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(decoded.session.auto_continue_stopped_session_ids.is_empty());
    }

    #[test]
    fn preview_window_mode_defaults_to_inline_and_round_trips_a_window_choice() {
        assert_eq!(
            WorkbenchUiState::default().preview_window_mode,
            PreviewWindowMode::Inline
        );
        assert!(!PreviewWindowMode::Inline.is_window());
        assert!(PreviewWindowMode::Window.is_window());

        let mut state = DesktopUiStateV1::default();
        state.workbench.preview_window_mode = PreviewWindowMode::Window;

        let decoded = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();

        assert_eq!(
            decoded.workbench.preview_window_mode,
            PreviewWindowMode::Window
        );
    }

    #[test]
    fn legacy_state_without_a_preview_window_mode_opens_the_preview_inline() {
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value
            .get_mut("workbench")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap()
            .remove("previewWindowMode");

        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();

        assert_eq!(
            decoded.workbench.preview_window_mode,
            PreviewWindowMode::Inline
        );
    }

    #[test]
    fn editor_tab_display_mode_defaults_to_single_row_and_round_trips_multi_row() {
        assert_eq!(
            WorkbenchUiState::default().editor_tab_display_mode,
            EditorTabDisplayMode::SingleRow
        );
        assert!(EditorTabDisplayMode::SingleRow.is_default());
        assert!(!EditorTabDisplayMode::SingleRow.is_multi_row());
        assert_eq!(
            EditorTabDisplayMode::SingleRow.toggled(),
            EditorTabDisplayMode::MultiRow
        );
        assert!(EditorTabDisplayMode::MultiRow.is_multi_row());
        assert_eq!(
            EditorTabDisplayMode::MultiRow.toggled(),
            EditorTabDisplayMode::SingleRow
        );

        let mut state = DesktopUiStateV1::default();
        state.workbench.editor_tab_display_mode = EditorTabDisplayMode::MultiRow;

        let decoded = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();

        assert_eq!(
            decoded.workbench.editor_tab_display_mode,
            EditorTabDisplayMode::MultiRow
        );
    }

    #[test]
    fn legacy_state_without_editor_tab_display_mode_defaults_to_single_row() {
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value
            .get_mut("workbench")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap()
            .remove("editorTabDisplayMode");

        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();

        assert_eq!(
            decoded.workbench.editor_tab_display_mode,
            EditorTabDisplayMode::SingleRow
        );
    }

    #[test]
    fn terminal_open_mode_defaults_to_the_bottom_panel_and_round_trips_a_composer_choice() {
        assert_eq!(
            TerminalPreferencesUiState::default().open_mode,
            TerminalOpenMode::BottomPanel
        );
        assert!(!TerminalOpenMode::BottomPanel.replaces_composer());
        assert!(TerminalOpenMode::Composer.replaces_composer());

        let mut state = DesktopUiStateV1::default();
        state.terminal_preferences.open_mode = TerminalOpenMode::Composer;

        let decoded = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();

        assert_eq!(
            decoded.terminal_preferences.open_mode,
            TerminalOpenMode::Composer
        );
    }

    #[test]
    fn legacy_state_without_a_terminal_open_mode_opens_the_bottom_panel() {
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value
            .get_mut("terminalPreferences")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap()
            .remove("openMode");

        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();

        assert_eq!(
            decoded.terminal_preferences.open_mode,
            TerminalOpenMode::BottomPanel
        );
    }

    #[test]
    fn legacy_state_without_helper_ai_decodes_with_helpers_off() {
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value.as_object_mut().unwrap().remove("helperAi");

        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();

        assert_eq!(decoded.helper_ai, crate::HelperAiUiState::default());
        assert_eq!(decoded.helper_ai.source, crate::HelperAiSource::Off);
    }

    #[test]
    fn helper_ai_preferences_round_trip_and_are_clamped_on_load() {
        let state = DesktopUiStateV1 {
            helper_ai: crate::HelperAiUiState {
                source: crate::HelperAiSource::Provider,
                gateway_model: Some("group/r1/deepseek-chat".to_string()),
                provider_profile_id: Some("model_provider_1".to_string()),
                provider_model: Some("deepseek-chat".to_string()),
                agent_id: Some("claude".to_string()),
                agent_model: Some("claude-sonnet-4-6".to_string()),
                temperature_tenths: 7,
                max_output_tokens: 2_048,
                timeout_secs: 45,
                include_project_context: true,
            },
            ..DesktopUiStateV1::default()
        };

        let decoded = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(decoded.helper_ai, state.helper_ai);

        let mut value = serde_json::to_value(&state).unwrap();
        value["helperAi"]["timeoutSecs"] = serde_json::json!(0);
        value["helperAi"]["maxOutputTokens"] = serde_json::json!(1_000_000);
        let mut decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();
        decoded.normalize().unwrap();
        assert_eq!(decoded.helper_ai.timeout_secs, 5);
        assert_eq!(decoded.helper_ai.max_output_tokens, 8_192);
    }

    #[test]
    fn desktop_behavior_round_trips_an_explicit_quit_on_close_preference() {
        let mut state = DesktopUiStateV1::default();
        state.desktop_behavior.close_behavior = CloseBehavior::Quit;

        let decoded = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();

        assert_eq!(decoded.desktop_behavior.close_behavior, CloseBehavior::Quit);
    }

    #[test]
    fn agent_tool_preferences_round_trip_and_stay_backward_compatible() {
        let mut state = DesktopUiStateV1::default();
        state
            .agent_tools
            .set_enabled("claude", vibex_core::AgentBuiltinTool::Browser, false);
        state
            .agent_tools
            .set_enabled("pi", vibex_core::AgentBuiltinTool::Computer, false);

        let decoded = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(decoded.agent_tools, state.agent_tools);
        assert_eq!(
            decoded
                .agent_tools
                .browser_disabled()
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["claude".to_string()]
        );

        // A state file written before the per-Agent tool answers existed
        // decodes to the documented default: every panel delivered.
        let mut legacy = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("agentTools");
        let decoded = decode_and_migrate(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(decoded.agent_tools, AgentToolPreferences::default());
    }

    #[test]
    fn new_settings_preferences_are_backward_compatible_and_round_trip() {
        let mut legacy = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("networkProxy");
        legacy
            .as_object_mut()
            .unwrap()
            .remove("terminalPreferences");
        legacy.as_object_mut().unwrap().remove("keyboard");
        let workbench = legacy
            .get_mut("workbench")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap();
        workbench.remove("rememberLayout");
        workbench.remove("showGitChangeCount");
        workbench.remove("defaultNewSessionLocation");
        let composer = legacy
            .get_mut("composer")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap();
        composer.remove("defaultRuntimeSelection");
        composer.remove("queueSendMode");
        composer.remove("messageSendKey");
        let behavior = legacy
            .get_mut("desktopBehavior")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap();
        behavior.remove("startupDestination");
        behavior.remove("launchAtLogin");
        behavior.remove("notificationsEnabled");
        behavior.remove("notifyAgentCompleted");
        behavior.remove("notifyAgentNeedsInput");
        behavior.remove("notifyAgentFailed");
        behavior.remove("showUpdatePrompts");
        // Written before the automatic-updates preference existed, so the file
        // carries no `autoUpdate` field and must decode to the shipped default.
        behavior.remove("autoUpdate");
        behavior.remove("lastUpdatePromptedVersion");

        let decoded = decode_and_migrate(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(decoded.workbench.remember_layout);
        assert!(decoded.workbench.show_git_change_count);
        assert_eq!(
            decoded.workbench.default_new_session_location,
            NewSessionLocation::CurrentCheckout
        );
        assert_eq!(
            decoded.composer.queue_send_mode,
            ComposerQueueSendMode::Automatic
        );
        assert_eq!(decoded.composer.message_send_key, MessageSendKey::Enter);
        assert!(decoded.desktop_behavior.notifications_enabled);
        assert!(decoded.desktop_behavior.show_update_prompts);
        assert!(decoded.desktop_behavior.auto_update);
        assert_eq!(
            decoded.terminal_preferences,
            TerminalPreferencesUiState::default()
        );
        assert!(decoded.keyboard.shortcuts.is_empty());
        assert_eq!(decoded.agent_sort_strategy, AgentSortStrategy::Alphabetical);

        let mut state = decoded;
        state.workbench.remember_layout = false;
        state.workbench.show_git_change_count = false;
        state.workbench.default_new_session_location = NewSessionLocation::NewWorktree;
        state.desktop_behavior.startup_destination = StartupDestination::NewSession;
        state.desktop_behavior.launch_at_login = true;
        state.desktop_behavior.notify_agent_failed = false;
        state.desktop_behavior.show_update_prompts = false;
        state.desktop_behavior.auto_update = false;
        state.composer.queue_send_mode = ComposerQueueSendMode::Manual;
        state.composer.message_send_key = MessageSendKey::CommandEnter;
        state.agent_sort_strategy = AgentSortStrategy::UsageFrequency;
        state.terminal_preferences.shell = Some(" /bin/zsh ".into());
        state.terminal_preferences.working_directory = TerminalWorkingDirectory::ProjectRoot;
        state
            .keyboard
            .shortcuts
            .insert(" open_settings ".into(), " cmd-shift-, ".into());

        state.normalize().unwrap();
        let round_trip = decode_and_migrate(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(!round_trip.workbench.remember_layout);
        assert!(!round_trip.workbench.show_git_change_count);
        assert_eq!(
            round_trip.workbench.default_new_session_location,
            NewSessionLocation::NewWorktree
        );
        assert_eq!(
            round_trip.desktop_behavior.startup_destination,
            StartupDestination::NewSession
        );
        assert!(round_trip.desktop_behavior.launch_at_login);
        assert!(!round_trip.desktop_behavior.notify_agent_failed);
        assert!(!round_trip.desktop_behavior.show_update_prompts);
        assert!(!round_trip.desktop_behavior.auto_update);
        assert_eq!(
            round_trip.composer.queue_send_mode,
            ComposerQueueSendMode::Manual
        );
        assert_eq!(
            round_trip.composer.message_send_key,
            MessageSendKey::CommandEnter
        );
        assert_eq!(
            round_trip.agent_sort_strategy,
            AgentSortStrategy::UsageFrequency
        );
        assert_eq!(
            round_trip.terminal_preferences.shell.as_deref(),
            Some("/bin/zsh")
        );
        assert_eq!(
            round_trip.keyboard.shortcuts.get("open_settings"),
            Some(&"cmd-shift-,".to_string())
        );
    }

    #[test]
    fn auto_continue_preferences_are_normalized_and_cleaned_up() {
        let mut state = DesktopUiStateV1::default();
        state
            .session
            .auto_continue_project_ids
            .insert(" project_kept ".into());
        state
            .session
            .auto_continue_project_ids
            .insert("project_stale".into());
        state.session.auto_continue_enabled_by_default = true;
        state
            .session
            .auto_continue_disabled_project_ids
            .insert(" project_opted_out ".into());
        state
            .session
            .auto_continue_disabled_project_ids
            .insert("project_stale".into());
        state
            .session
            .auto_continue_session_overrides
            .insert(" session_enabled ".into(), true);
        state
            .session
            .auto_continue_session_overrides
            .insert("session_disabled".into(), false);
        state
            .session
            .auto_continue_session_overrides
            .insert("session_stale".into(), true);
        state
            .session
            .auto_continue_paused_session_ids
            .insert(" session_paused ".into());
        state
            .session
            .auto_continue_paused_session_ids
            .insert("session_paused_stale".into());

        state.normalize().unwrap();
        assert!(
            state
                .session
                .auto_continue_project_ids
                .contains("project_kept")
        );
        assert!(state.session.auto_continue_enabled_by_default);
        assert_eq!(
            state.session.auto_continue_disabled_project_ids,
            BTreeSet::from(["project_opted_out".to_string(), "project_stale".to_string()])
        );
        assert_eq!(
            state
                .session
                .auto_continue_session_overrides
                .get("session_enabled"),
            Some(&true)
        );
        assert_eq!(
            state
                .session
                .auto_continue_session_overrides
                .get("session_disabled"),
            Some(&false)
        );
        assert!(
            state
                .session
                .auto_continue_paused_session_ids
                .contains("session_paused")
        );

        state.cleanup_stale_ids(&UiStateReferences {
            project_ids: BTreeSet::from(["project_kept".into(), "project_opted_out".into()]),
            session_ids: BTreeSet::from([
                "session_enabled".into(),
                "session_disabled".into(),
                "session_paused".into(),
            ]),
            ..UiStateReferences::default()
        });
        assert_eq!(
            state.session.auto_continue_project_ids,
            BTreeSet::from(["project_kept".into()])
        );
        assert_eq!(
            state.session.auto_continue_disabled_project_ids,
            BTreeSet::from(["project_opted_out".into()])
        );
        assert_eq!(
            state.session.auto_continue_session_overrides,
            BTreeMap::from([
                ("session_disabled".into(), false),
                ("session_enabled".into(), true),
            ])
        );
        assert_eq!(
            state.session.auto_continue_paused_session_ids,
            BTreeSet::from(["session_paused".into()])
        );
    }

    #[test]
    fn state_normalizes_bounded_runtime_selections_by_agent() {
        let codex = AgentId::parse("codex").unwrap();
        let claude = AgentId::parse("claude").unwrap();
        let mut state = DesktopUiStateV1::default();
        state.composer.runtime_selections_by_agent.insert(
            codex.clone(),
            SessionRuntimeSelection {
                reasoning_effort: Some(" high ".into()),
                mode_id: Some(" agent ".into()),
                config_values: BTreeMap::from([(" web_search ".into(), " true ".into())]),
                ..SessionRuntimeSelection::provider(
                    codex.clone(),
                    vibex_core::ProviderProfileId::new(),
                    "  gpt-5  ",
                )
            },
        );
        state.composer.runtime_selections_by_agent.insert(
            claude,
            SessionRuntimeSelection::provider(
                AgentId::parse("codex").unwrap(),
                vibex_core::ProviderProfileId::new(),
                "stale",
            ),
        );
        state.composer.runtime_selections_by_agent.insert(
            AgentId::parse("opencode").unwrap(),
            SessionRuntimeSelection::provider(
                AgentId::parse("opencode").unwrap(),
                vibex_core::ProviderProfileId::new(),
                "x".repeat(513),
            ),
        );

        state.normalize().unwrap();

        let selection = state
            .composer
            .runtime_selections_by_agent
            .get(&codex)
            .unwrap();
        assert_eq!(selection.model_id(), Some("gpt-5"));
        assert_eq!(selection.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(selection.mode_id.as_deref(), Some("agent"));
        assert_eq!(
            selection.config_values,
            BTreeMap::from([("web_search".into(), "true".into())])
        );
        assert_eq!(state.composer.runtime_selections_by_agent.len(), 1);
        assert_eq!(
            state.composer.runtime_selections_by_model,
            vec![selection.clone()]
        );
    }

    #[test]
    fn runtime_selection_preferences_round_trip_in_ui_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);
        let codex = AgentId::parse("codex").unwrap();
        let mut state = DesktopUiStateV1::default();
        let selection = SessionRuntimeSelection {
            reasoning_effort: Some("medium".into()),
            mode_id: Some("agent".into()),
            config_values: BTreeMap::from([("web_search".into(), "true".into())]),
            ..SessionRuntimeSelection::provider(
                codex.clone(),
                vibex_core::ProviderProfileId::new(),
                "gpt-5",
            )
        };
        state
            .composer
            .runtime_selections_by_agent
            .insert(codex.clone(), selection.clone());
        let mut alternate = selection.clone();
        alternate.model = vibex_core::RuntimeModelSelection::explicit("gpt-5-mini");
        alternate.reasoning_effort = Some("low".into());
        state
            .composer
            .runtime_selections_by_model
            .extend([selection.clone(), alternate.clone()]);

        store.save(&state).unwrap();
        let loaded = store.load_or_default(1).unwrap();

        assert_eq!(
            loaded
                .state
                .composer
                .runtime_selections_by_agent
                .get(&codex),
            Some(&selection)
        );
        assert_eq!(
            loaded.state.composer.runtime_selections_by_model,
            vec![selection, alternate]
        );
    }

    #[test]
    fn current_v1_without_runtime_preferences_defaults_to_empty_collections() {
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        let composer = value
            .get_mut("composer")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap();
        composer.remove("runtimeSelectionsByAgent");
        composer.remove("runtimeSelectionsByModel");

        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();

        assert!(decoded.composer.runtime_selections_by_agent.is_empty());
        assert!(decoded.composer.runtime_selections_by_model.is_empty());
    }

    #[test]
    fn runtime_preferences_keep_model_values_over_legacy_seeds_and_latest_duplicates() {
        let agent_id = AgentId::parse("codex").unwrap();
        let provider_profile_id = vibex_core::ProviderProfileId::new();
        let selection = |model: &str, effort: &str| SessionRuntimeSelection {
            reasoning_effort: Some(effort.into()),
            ..SessionRuntimeSelection::provider(
                agent_id.clone(),
                provider_profile_id.clone(),
                model,
            )
        };
        let mut state = DesktopUiStateV1::default();
        state
            .composer
            .runtime_selections_by_agent
            .insert(agent_id.clone(), selection("gpt-5", "low"));
        state.composer.runtime_selections_by_model = vec![
            selection("gpt-5", "low"),
            selection("gpt-5-mini", "medium"),
            selection("gpt-5", "high"),
        ];

        state.normalize().unwrap();

        assert_eq!(state.composer.runtime_selections_by_model.len(), 2);
        assert_eq!(
            state.composer.runtime_selections_by_model[0]
                .reasoning_effort
                .as_deref(),
            Some("high")
        );
        assert_eq!(
            state.composer.runtime_selections_by_model[1].model_id(),
            Some("gpt-5-mini")
        );
    }

    #[test]
    fn composer_runtime_preferences_isolate_per_authority_and_provide_cross_authority_fallback() {
        let antigravity = AgentId::parse("antigravity").unwrap();
        let local_ctx = vibex_core::AgentAuthContextId::new();
        let remote_ctx = vibex_core::AgentAuthContextId::new();
        let local_selection = SessionRuntimeSelection {
            model: vibex_core::RuntimeModelSelection::explicit("gemini-4-neon"),
            reasoning_effort: Some("xhigh".into()),
            ..SessionRuntimeSelection::agent_default(antigravity.clone(), local_ctx.clone())
        };
        let remote_selection = SessionRuntimeSelection {
            model: vibex_core::RuntimeModelSelection::explicit("gemini-4-neon"),
            reasoning_effort: Some("high".into()),
            ..SessionRuntimeSelection::agent_default(antigravity.clone(), remote_ctx.clone())
        };

        let mut state = DesktopUiStateV1::default();
        state.composer.default_runtime_selection = Some(local_selection.clone());
        state
            .composer
            .runtime_selections_by_agent
            .insert(antigravity.clone(), local_selection.clone());
        state
            .composer
            .runtime_selections_by_model
            .push(local_selection.clone());
        state
            .composer
            .record_runtime_selection_use(&local_selection);

        // Switching to an unvisited remote authority parks local preferences
        // and exposes the previous default as a cross-authority fallback hint.
        state.composer.switch_authority("server:dev");
        assert_eq!(
            state.composer.active_runtime_preferences_authority(),
            "server:dev"
        );
        assert_eq!(state.composer.default_runtime_selection, None);
        assert!(state.composer.runtime_selections_by_agent.is_empty());
        assert_eq!(
            state.composer.fallback_default_runtime_selection(),
            Some(&local_selection)
        );
        assert_eq!(
            state
                .composer
                .fallback_runtime_selection_for_agent(&antigravity),
            Some(&local_selection)
        );
        assert_eq!(
            state
                .composer
                .runtime_preferences_for(SidebarUiState::LOCAL_AUTHORITY)
                .default_runtime_selection,
            Some(local_selection.clone())
        );

        // Recording a choice on the remote authority keeps local preferences intact.
        state.composer.default_runtime_selection = Some(remote_selection.clone());
        state.composer.last_used_runtime_selection = Some(remote_selection.clone());
        state
            .composer
            .runtime_selections_by_agent
            .insert(antigravity.clone(), remote_selection.clone());

        let encoded = serde_json::to_vec(&state).unwrap();
        let mut decoded = decode_and_migrate(&encoded).unwrap();
        assert_eq!(
            decoded.composer.active_runtime_preferences_authority(),
            "server:dev"
        );
        assert_eq!(
            decoded.composer.default_runtime_selection,
            Some(remote_selection.clone())
        );
        assert_eq!(
            decoded
                .composer
                .runtime_preferences_for(SidebarUiState::LOCAL_AUTHORITY)
                .default_runtime_selection,
            Some(local_selection.clone())
        );

        // Switching back to local restores local's own auth_context_id untouched.
        decoded
            .composer
            .switch_authority(SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(
            decoded.composer.default_runtime_selection,
            Some(local_selection.clone())
        );
        assert_eq!(
            decoded
                .composer
                .runtime_selections_by_agent
                .get(&antigravity),
            Some(&local_selection)
        );
        assert_eq!(
            decoded
                .composer
                .runtime_preferences_for("server:dev")
                .default_runtime_selection,
            Some(remote_selection)
        );
    }

    #[test]
    fn read_only_load_reports_corruption_without_mutating_the_home() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        fs::write(&path, b"not json").unwrap();
        let store = UiStateStore::new(&path);

        let loaded = store.load_read_only().unwrap();

        assert!(loaded.recovered_corrupt_state);
        assert!(loaded.corrupt_backup_path.is_none());
        assert_eq!(fs::read(&path).unwrap(), b"not json");
        assert_eq!(loaded.state, DesktopUiStateV1::default());
    }

    #[test]
    fn corrupt_state_is_quarantined_and_defaults_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        fs::write(&path, b"not json").unwrap();
        let store = UiStateStore::new(&path);
        let loaded = store.load_or_default(123).unwrap();
        assert!(loaded.recovered_corrupt_state);
        assert!(!path.exists());
        assert!(loaded.corrupt_backup_path.unwrap().exists());
        assert_eq!(loaded.state, DesktopUiStateV1::default());
    }

    #[test]
    fn atomic_store_and_throttled_exit_flush_round_trip_without_sensitive_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);
        let mut writer = ThrottledUiStateWriter::new(store.clone(), 1);
        let mut state = DesktopUiStateV1::default();
        state.workbench.selected_session_id = Some("session_fixture".into());
        writer.queue(state.clone(), 1_000);
        assert!(!writer.flush_if_due(1_099).unwrap());
        writer.flush().unwrap();

        let serialized = fs::read_to_string(&path).unwrap();
        for forbidden in [
            "prompt",
            "messageContent",
            "terminalOutput",
            "gitPatch",
            "fileContent",
            "secret",
            "cookie",
            "privateKey",
            "authToken",
            "url",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "leaked forbidden field {forbidden}"
            );
        }
        let loaded = store.load_or_default(2_000).unwrap();
        assert_eq!(
            loaded.state.workbench.selected_session_id,
            state.workbench.selected_session_id
        );
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn dismissed_permission_alerts_survive_a_save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);
        let mut state = DesktopUiStateV1::default();
        state
            .session
            .dismissed_permission_alerts
            .insert("session_fixture".into(), "request_a|request_b".into());
        store.save(&state).unwrap();

        let loaded = store.load_or_default(1_000).unwrap().state;
        assert_eq!(
            loaded
                .session
                .dismissed_permission_alerts
                .get("session_fixture")
                .map(String::as_str),
            Some("request_a|request_b")
        );
    }

    #[test]
    fn v0_migration_is_deterministic_and_unknown_future_version_is_not_destroyed() {
        let migrated =
            decode_and_migrate(br#"{"theme":"dark","activeTab":"files","sidebarWidth":320}"#)
                .unwrap();
        assert_eq!(migrated.appearance.theme, ThemeMode::Dark);
        assert_eq!(migrated.workbench.active_tab, "files");
        assert_eq!(
            migrated.migration.source_schema.as_deref(),
            Some("desktop-ui-state.v0")
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        fs::write(&path, br#"{"schemaVersion":99}"#).unwrap();
        let store = UiStateStore::new(&path);
        let error = store.load_or_default(1).unwrap_err();
        assert!(matches!(error, UiStateError::UnsupportedVersion(99)));
        assert!(path.exists());
    }

    /// State written before theme selection existed must keep loading, and must
    /// land on "no explicit choice" rather than on a bogus theme id.
    #[test]
    fn theme_selection_defaults_when_state_predates_it() {
        let migrated =
            decode_and_migrate(br#"{"theme":"dark","activeTab":"files","sidebarWidth":320}"#)
                .unwrap();
        assert_eq!(
            migrated.appearance.theme_selection,
            ThemeSelection::default()
        );
        assert_eq!(migrated.appearance.theme_selection.light(), None);
        assert_eq!(migrated.appearance.theme_selection.dark(), None);
    }

    /// State written before the inactive-window pause existed must keep
    /// loading, and must land on "keep animating" rather than on the pause.
    #[test]
    fn inactive_animation_pause_defaults_when_state_predates_it() {
        assert!(!AppearanceUiState::default().pause_inactive_animation);

        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value
            .get_mut("appearance")
            .and_then(serde_json::Value::as_object_mut)
            .expect("appearance state should serialize as an object")
            .remove("pauseInactiveAnimation");
        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(
            !decoded.appearance.pause_inactive_animation,
            "an older file must not opt into the pause"
        );
    }

    /// A file written before wallpapers existed keeps loading, and lands on the
    /// theme's own background rather than on a half-configured image.
    #[test]
    fn background_image_defaults_when_state_predates_it() {
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value["appearance"]
            .as_object_mut()
            .unwrap()
            .remove("backgroundImage");
        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();

        let background = &decoded.appearance.background_image;
        assert!(!background.is_configured());
        assert_eq!(background.file, None);
        assert_eq!(background.fit, BackgroundImageFit::Cover);
        assert_eq!(background.dim_percent, 40);
        assert_eq!(
            background.blur_percent,
            BACKGROUND_IMAGE_DEFAULT_BLUR_PERCENT
        );
    }

    #[test]
    fn background_image_round_trips_and_normalizes_its_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiStateStore::new(dir.path().join("desktop-ui-state.json"));
        let digest = "a".repeat(64);
        let mut state = DesktopUiStateV1::default();
        assert!(state.appearance.sidebar_frosted_glass);
        assert_eq!(
            state.appearance.sidebar_frosted_glass_opacity_percent,
            SIDEBAR_FROSTED_GLASS_DEFAULT_OPACITY_PERCENT
        );
        state.appearance.background_image = BackgroundImageUiState {
            file: Some(format!("{digest}.webp")),
            fit: BackgroundImageFit::Contain,
            dim_percent: 55,
            blur_percent: 35,
        };
        state.appearance.sidebar_frosted_glass = false;
        state.appearance.sidebar_frosted_glass_opacity_percent = 40;
        store.save(&state).unwrap();
        let loaded = store.load_or_default(2_000).unwrap().state;
        assert_eq!(
            loaded.appearance.background_image,
            state.appearance.background_image
        );
        assert!(!loaded.appearance.sidebar_frosted_glass);
        assert_eq!(loaded.appearance.sidebar_frosted_glass_opacity_percent, 40);

        // A veil, blur, or frosted opacity beyond the authored range comes back
        // inside it, and an unfit stored name is dropped rather than pointed at
        // a file.
        let mut over = state.clone();
        over.appearance.background_image.dim_percent = 400;
        over.appearance.background_image.blur_percent = 250;
        over.appearance.sidebar_frosted_glass_opacity_percent = 150;
        over.normalize().unwrap();
        assert_eq!(
            over.appearance.background_image.dim_percent,
            BACKGROUND_IMAGE_MAX_DIM_PERCENT
        );
        assert_eq!(
            over.appearance.background_image.blur_percent,
            BACKGROUND_IMAGE_MAX_BLUR_PERCENT
        );
        assert_eq!(
            over.appearance.sidebar_frosted_glass_opacity_percent,
            SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT
        );
        let mut under = state.clone();
        under.appearance.sidebar_frosted_glass_opacity_percent = 5;
        under.normalize().unwrap();
        assert_eq!(
            under.appearance.sidebar_frosted_glass_opacity_percent,
            SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT
        );
        let mut traversal = state.clone();
        traversal.appearance.background_image.file = Some("../../../etc/passwd.png".to_string());
        traversal.normalize().unwrap();
        assert_eq!(traversal.appearance.background_image.file, None);
        assert!(!traversal.appearance.background_image.is_configured());
    }

    #[test]
    fn a_background_image_name_must_be_a_content_addressed_supported_image() {
        let digest = "0123456789abcdef".repeat(4);
        for extension in BACKGROUND_IMAGE_EXTENSIONS {
            assert!(background_image_file_name_is_valid(&format!(
                "{digest}.{extension}"
            )));
        }
        for rejected in [
            String::new(),
            "background.png".to_string(),
            format!("{digest}.svg"),
            // The renderer cannot decode it, so the picker must not offer it.
            format!("{digest}.avif"),
            format!("{digest}.PNG"),
            format!("{}x.png", &digest[..63]),
            format!("{}.png", digest.to_uppercase()),
            format!("{digest}.png/../secret"),
            format!("/tmp/{digest}.png"),
            digest.clone(),
        ] {
            assert!(
                !background_image_file_name_is_valid(&rejected),
                "{rejected} must not resolve to a stored background image"
            );
        }
    }

    #[test]
    fn home_arena_defaults_for_existing_state_and_keeps_an_explicit_opt_out() {
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value["appearance"]
            .as_object_mut()
            .unwrap()
            .remove("showHomeArena");
        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(decoded.appearance.show_home_arena);

        let dir = tempfile::tempdir().unwrap();
        let store = UiStateStore::new(dir.path().join("desktop-ui-state.json"));
        let mut state = decoded;
        state.appearance.show_home_arena = false;
        store.save(&state).unwrap();
        assert!(
            !store
                .load_or_default(2_000)
                .unwrap()
                .state
                .appearance
                .show_home_arena
        );
    }

    /// A won encounter is permanent: the unlock survives a save and load, and a
    /// repeat victory reports that nothing changed.
    #[test]
    fn a_won_encounter_unlocks_its_guardian_permanently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let mut state = DesktopUiStateV1::default();
        assert!(state.arena.unlock("claude"));
        assert!(
            !state.arena.unlock("claude"),
            "a repeat win is not a change"
        );
        assert!(state.arena.unlock("deepseek"));
        assert!(state.arena.is_unlocked("claude"));
        assert!(!state.arena.is_unlocked("codex"));
        assert!(!state.arena.unlock("   "), "a blank key is not a victory");
        store.save(&state).unwrap();

        let loaded = store.load_or_default(2_000).unwrap().state;
        assert!(loaded.arena.is_unlocked("claude"));
        assert!(loaded.arena.is_unlocked("deepseek"));
        assert!(!loaded.arena.is_unlocked("codex"));
    }

    /// State written before AI Souls victories were recorded must keep loading,
    /// and must land on "nothing defeated yet".
    #[test]
    fn arena_progress_defaults_to_empty_when_state_predates_it() {
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value
            .as_object_mut()
            .expect("ui state should serialize as an object")
            .remove("arena");
        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(decoded.arena.unlocked.is_empty());
        assert!(!decoded.arena.is_unlocked("claude"));
    }

    #[test]
    fn arena_progress_normalizes_its_keys() {
        let mut state = DesktopUiStateV1::default();
        state.arena.unlocked.insert("  claude  ".to_string());
        state.arena.unlocked.insert("   ".to_string());
        state.arena.unlocked.insert("a".repeat(200));
        state.normalize().unwrap();
        assert_eq!(
            state.arena.unlocked,
            BTreeSet::from(["claude".to_string()]),
            "only a bounded, non-empty key survives normalization"
        );
    }

    /// A clear time only ever improves, and it survives a save and load.
    #[test]
    fn the_fastest_clear_time_is_kept_and_only_a_faster_win_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiStateStore::new(dir.path().join("desktop-ui-state.json"));

        let mut state = DesktopUiStateV1::default();
        assert_eq!(state.arena.best_time("claude"), None);
        assert!(state.arena.record_best("claude", 21_500));
        assert_eq!(state.arena.best_time("claude"), Some(21_500));
        assert!(
            !state.arena.record_best("claude", 30_000),
            "a slower win is not a change"
        );
        assert!(
            !state.arena.record_best("claude", 21_500),
            "an equal win is not a change"
        );
        assert_eq!(state.arena.best_time("claude"), Some(21_500));
        assert!(state.arena.record_best("claude", 18_250));
        assert_eq!(state.arena.best_time("claude"), Some(18_250));
        assert_eq!(
            state.arena.best_time("codex"),
            None,
            "records do not leak between guardians"
        );
        assert!(
            !state.arena.record_best("   ", 9_000),
            "a blank key is not a win"
        );
        assert!(
            !state.arena.record_best("claude", 0),
            "a zero-length run is not a time"
        );
        assert!(
            !state
                .arena
                .record_best("claude", ARENA_BEST_TIME_LIMIT_MS + 1),
            "an implausible duration is rejected"
        );
        store.save(&state).unwrap();

        let loaded = store.load_or_default(2_000).unwrap().state;
        assert_eq!(loaded.arena.best_time("claude"), Some(18_250));
    }

    /// State written before clear times were recorded must keep loading, and
    /// must land on "no pace to beat".
    #[test]
    fn best_times_default_to_empty_when_state_predates_them() {
        let mut state = DesktopUiStateV1::default();
        state.arena.unlock("claude");
        let mut value = serde_json::to_value(&state).unwrap();
        value
            .as_object_mut()
            .and_then(|value| value.get_mut("arena"))
            .and_then(|arena| arena.as_object_mut())
            .expect("arena state should serialize")
            .remove("bestTimes");
        let decoded = decode_and_migrate(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(decoded.arena.best_times.is_empty());
        assert_eq!(decoded.arena.best_time("claude"), None);
        assert!(
            decoded.arena.is_unlocked("claude"),
            "the unlock that predates the record still stands"
        );
    }

    #[test]
    fn best_times_normalize_their_keys_and_values() {
        let mut state = DesktopUiStateV1::default();
        state
            .arena
            .best_times
            .insert("  claude  ".to_string(), 12_000);
        state.arena.best_times.insert("   ".to_string(), 9_000);
        state.arena.best_times.insert("a".repeat(200), 9_000);
        state.arena.best_times.insert("codex".to_string(), 0);
        state
            .arena
            .best_times
            .insert("pi".to_string(), ARENA_BEST_TIME_LIMIT_MS + 1);
        state.normalize().unwrap();
        assert_eq!(
            state.arena.best_times,
            BTreeMap::from([("claude".to_string(), 12_000)]),
            "only a bounded key and a plausible duration survive normalization"
        );
    }

    #[test]
    fn theme_selection_survives_a_save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let mut state = DesktopUiStateV1::default();
        state
            .appearance
            .theme_selection
            .select_light("gruvbox-light");
        state.appearance.theme_selection.select_dark("nord");
        store.save(&state).unwrap();

        let loaded = store.load_or_default(2_000).unwrap();
        assert_eq!(
            loaded.state.appearance.theme_selection.light(),
            Some("gruvbox-light")
        );
        assert_eq!(loaded.state.appearance.theme_selection.dark(), Some("nord"));
    }

    #[test]
    fn authoritative_empty_references_remove_all_stale_ids() {
        let mut state = DesktopUiStateV1::default();
        state.sidebar.project_order = vec!["project".to_string()];
        state.sidebar.project_appearances.insert(
            "project".to_string(),
            SidebarProjectAppearance {
                logo: SidebarProjectLogo::Sparkles,
                color: SidebarProjectLogoColor::Magenta,
                custom_logo_file: None,
            },
        );
        state.sidebar.session_order = vec!["session".to_string()];
        assert!(state.sidebar.organization.create_folder(
            "folder",
            "Folder",
            Some("project".into()),
            None,
        ));
        state
            .sidebar
            .organization
            .reconcile(&["project".into()], &[("session".into(), "project".into())]);
        assert!(state.sidebar.organization.move_into(
            &crate::SidebarOrganizationItem::Session("session".into()),
            "folder",
            &BTreeMap::from([("session".into(), "project".into())]),
        ));
        state.terminal.tab_order = vec!["terminal".to_string()];
        state.composer.terminal_ids = vec!["terminal".to_string()];
        state
            .terminal_tab_titles
            .insert("terminal".to_string(), "T".to_string());
        state.workbench.selected_workspace_id = Some("workspace".to_string());
        state.workbench.selected_session_id = Some("session".to_string());
        state.workbench.selected_file_path = Some("src/main.rs".to_string());
        state.workbench.selected_git_path = Some("src/lib.rs".to_string());
        state.terminal.selected_terminal_id = Some("terminal".to_string());
        state.right_rail.activity_order = vec!["plugin".to_string()];
        state.preview.layout.open(
            crate::PreviewTarget::Terminal {
                terminal_id: "terminal".to_string(),
            },
            None,
            1,
        );

        state.cleanup_stale_ids(&UiStateReferences::default());
        assert!(state.sidebar.project_order.is_empty());
        assert!(state.sidebar.project_appearances.is_empty());
        assert!(state.sidebar.session_order.is_empty());
        assert_eq!(
            state.sidebar.organization,
            SidebarOrganizationState::default()
        );
        assert!(state.terminal.tab_order.is_empty());
        assert!(state.composer.terminal_ids.is_empty());
        assert!(state.terminal_tab_titles.is_empty());
        assert!(state.workbench.selected_workspace_id.is_none());
        assert!(state.workbench.selected_session_id.is_none());
        assert!(state.workbench.selected_file_path.is_none());
        assert!(state.workbench.selected_git_path.is_none());
        assert!(state.terminal.selected_terminal_id.is_none());
        assert!(state.right_rail.activity_order.is_empty());
        assert!(state.preview.layout.tabs.is_empty());
    }

    #[test]
    fn session_order_anchor_decodes_legacy_state_and_survives_a_round_trip() {
        // A pre-anchor snapshot omits the field entirely; it must decode to
        // the serde default so every stale manual entry sorts by recency.
        let mut value = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        value
            .get_mut("sidebar")
            .and_then(serde_json::Value::as_object_mut)
            .unwrap()
            .remove("sessionOrderAnchoredAtMs");
        let legacy: DesktopUiStateV1 = serde_json::from_value(value).unwrap();
        assert_eq!(legacy.sidebar.session_order_anchored_at_ms, 0);

        let mut state = DesktopUiStateV1::default();
        state.sidebar.session_order_anchored_at_ms = -5;
        state.normalize().unwrap();
        assert_eq!(state.sidebar.session_order_anchored_at_ms, 0);

        state.sidebar.session_order_anchored_at_ms = 1234;
        let round_trip: DesktopUiStateV1 =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(round_trip.sidebar.session_order_anchored_at_ms, 1234);
    }

    #[test]
    fn ui_state_backup_returns_redacted_metadata_and_keeps_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);
        let mut state = DesktopUiStateV1::default();
        state.migration.source_schema = Some("desktop-ui-state.v0".to_string());
        state.migration.migrated_at_ms = Some(123);
        store.save(&state).unwrap();
        let metadata = store
            .backup_snapshot(dir.path().join("backup"), 123)
            .unwrap();
        assert_eq!(metadata.schema, "desktop-ui-state-backup.v2");
        assert_eq!(
            metadata.source_schema.as_deref(),
            Some("desktop-ui-state.v0")
        );
        assert!(metadata.size_bytes > 0);
        assert_eq!(metadata.checksum.len(), 64);
        assert!(path.exists());
        let serialized = serde_json::to_string(&metadata).unwrap();
        assert!(!serialized.contains("prompt"));
        assert!(!serialized.contains("secret"));
    }

    #[test]
    fn delegated_collapse_state_isolated_by_authority_survives_a_restart() {
        let mut state = DesktopUiStateV1::default();
        state
            .sidebar
            .collapsed_delegated_session_ids
            .insert("shared-session-id".into());
        state.sidebar.switch_authority("server:team");
        assert!(state.sidebar.collapsed_delegated_session_ids.is_empty());
        state
            .sidebar
            .collapsed_delegated_session_ids
            .insert("remote-parent".into());
        state.normalize().unwrap();
        let mut restored: DesktopUiStateV1 =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        restored
            .sidebar
            .switch_authority(SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(
            restored.sidebar.collapsed_delegated_session_ids,
            BTreeSet::from(["shared-session-id".into()])
        );
        restored.sidebar.switch_authority("server:team");
        assert_eq!(
            restored.sidebar.collapsed_delegated_session_ids,
            BTreeSet::from(["remote-parent".into()])
        );
    }

    #[test]
    fn a_scheduled_message_round_trips_selected_mentions_without_inventing_them_from_text() {
        let selection = SessionRuntimeSelection::provider(
            AgentId::parse("codex").unwrap(),
            vibex_core::ProviderProfileId::new(),
            "model",
        );
        let mention = vibex_core::VibexUseMention::session(
            &vibex_core::VibexSessionId::new(),
            Some("Reviewer"),
        );
        let mut state = DesktopUiStateV1::default();
        state.composer.queue.push(ComposerQueueEntry {
            id: 1,
            session_id: vibex_core::VibexSessionId::new().to_string(),
            desired_runtime: selection,
            text: "Ask @Reviewer and @TypedName".into(),
            attachments: Vec::new(),
            mentions: vec![mention.clone(), mention.clone()],
            command: None,
            scheduled_at_ms: Some(1_800_000_000_000),
            dispatch_key: None,
        });
        state.normalize().unwrap();
        let restored: DesktopUiStateV1 =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(restored.composer.queue[0].mentions, [mention]);
        assert_eq!(
            restored.composer.queue[0].text,
            "Ask @Reviewer and @TypedName"
        );
    }

    #[test]
    fn mutate_arrangement_for_updates_parked_and_active_authorities_cleanly() {
        let mut sidebar = SidebarUiState::default();
        sidebar.mutate_arrangement_for("server:target", |arrangement| {
            arrangement.project_order.push("project_target".into());
            arrangement
                .pinned_session_ids
                .insert("session_cloned".into());
        });
        assert!(sidebar.project_order.is_empty());
        assert_eq!(
            sidebar.arrangement_for("server:target").project_order,
            vec!["project_target".to_string()]
        );

        sidebar.switch_authority("server:target");
        assert_eq!(sidebar.project_order, vec!["project_target".to_string()]);
        assert!(sidebar.pinned_session_ids.contains("session_cloned"));

        let mut map = BTreeMap::new();
        map.insert("src_a".to_string(), "dst_a".to_string());
        map.insert("src_b".to_string(), "dst_b".to_string());
        let group = crate::SessionGroupUiState::new(
            "Backend Squad",
            "project_source",
            "workspace_source",
            vec!["src_a".into(), "src_b".into()],
        );
        let remapped = group
            .remap_sessions("project_target", "workspace_target", &map)
            .expect("group should remap");
        assert_eq!(remapped.project_id, "project_target");
        assert_eq!(remapped.workspace_id, "workspace_target");
        assert_eq!(
            remapped.member_session_ids,
            vec!["dst_a".to_string(), "dst_b".to_string()]
        );
    }

    #[test]
    fn new_session_transports_by_agent_round_trip_and_fallback_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);
        let antigravity = AgentId::parse("antigravity").unwrap();
        let claude = AgentId::parse("claude").unwrap();
        let codex = AgentId::parse("codex").unwrap();

        // A legacy saved state with only the single global field still seeds
        // the transport until per-Agent choices are recorded.
        let mut legacy = SessionUiState {
            new_session_transport: NewSessionTransport::Terminal,
            ..SessionUiState::default()
        };
        assert_eq!(
            legacy.remembered_new_session_transport(Some(&antigravity)),
            NewSessionTransport::Terminal
        );

        // Once an Agent records its own choice, other unrecorded Agents default
        // to the Vibex interface rather than inheriting another Agent's
        // terminal setting.
        legacy.remember_new_session_transport(Some(&antigravity), NewSessionTransport::Terminal);
        legacy.remember_new_session_transport(Some(&claude), NewSessionTransport::Acp);
        assert_eq!(
            legacy.remembered_new_session_transport(Some(&antigravity)),
            NewSessionTransport::Terminal
        );
        assert_eq!(
            legacy.remembered_new_session_transport(Some(&claude)),
            NewSessionTransport::Acp
        );
        assert_eq!(
            legacy.remembered_new_session_transport(Some(&codex)),
            NewSessionTransport::Acp
        );

        let state = DesktopUiStateV1 {
            session: legacy,
            ..DesktopUiStateV1::default()
        };
        store.save(&state).unwrap();
        let loaded = store.load_or_default(1).unwrap();
        assert_eq!(
            loaded
                .state
                .session
                .remembered_new_session_transport(Some(&antigravity)),
            NewSessionTransport::Terminal
        );
        assert_eq!(
            loaded
                .state
                .session
                .remembered_new_session_transport(Some(&claude)),
            NewSessionTransport::Acp
        );
    }

    #[test]
    fn onboarding_defaults_pending_on_missing_file_and_auto_skips_legacy_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let fresh = store.load_read_only().unwrap();
        assert!(!fresh.existed_on_disk);
        assert!(fresh.state.onboarding.should_show_on_launch());
        assert_eq!(
            fresh.state.onboarding.flow_version,
            CURRENT_ONBOARDING_FLOW_VERSION
        );
        assert_eq!(fresh.state.onboarding.outcome, OnboardingOutcome::Pending);
        assert_eq!(fresh.state.onboarding.last_step, 0);

        let mut legacy_json = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        legacy_json
            .as_object_mut()
            .expect("root state should serialize as an object")
            .remove("onboarding");
        fs::write(&path, serde_json::to_vec(&legacy_json).unwrap()).unwrap();

        let upgraded = store.load_or_default(42_000).unwrap();
        assert!(upgraded.existed_on_disk);
        assert!(!upgraded.state.onboarding.should_show_on_launch());
        assert_eq!(
            upgraded.state.onboarding.outcome,
            OnboardingOutcome::AutoSkippedExistingUser
        );
        assert_eq!(
            upgraded.state.onboarding.flow_version,
            CURRENT_ONBOARDING_FLOW_VERSION
        );
        assert_eq!(upgraded.state.onboarding.completed_at_ms, Some(42_000));
    }

    #[test]
    fn onboarding_round_trips_pending_step_completed_and_dismissed_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let mut state = DesktopUiStateV1::default();
        state.onboarding.set_last_step(2);
        store.save(&state).unwrap();

        let resumed = store.load_or_default(1_000).unwrap();
        assert!(resumed.existed_on_disk);
        assert!(resumed.state.onboarding.should_show_on_launch());
        assert_eq!(resumed.state.onboarding.last_step, 2);

        let mut completed = resumed.state;
        completed.onboarding.mark_completed(2_000);
        store.save(&completed).unwrap();
        let loaded_completed = store.load_or_default(3_000).unwrap();
        assert!(!loaded_completed.state.onboarding.should_show_on_launch());
        assert_eq!(
            loaded_completed.state.onboarding.outcome,
            OnboardingOutcome::Completed
        );
        assert_eq!(
            loaded_completed.state.onboarding.last_step,
            ONBOARDING_STEP_COUNT - 1
        );
        assert_eq!(
            loaded_completed.state.onboarding.completed_at_ms,
            Some(2_000)
        );

        let mut dismissed = loaded_completed.state;
        dismissed.onboarding.mark_dismissed(4_000);
        store.save(&dismissed).unwrap();
        let loaded_dismissed = store.load_or_default(5_000).unwrap();
        assert!(!loaded_dismissed.state.onboarding.should_show_on_launch());
        assert_eq!(
            loaded_dismissed.state.onboarding.outcome,
            OnboardingOutcome::Dismissed
        );
        assert_eq!(
            loaded_dismissed.state.onboarding.completed_at_ms,
            Some(4_000)
        );
    }

    #[test]
    fn onboarding_normalization_clamps_last_step_and_corrupt_load_marks_existed_on_disk() {
        let mut state = DesktopUiStateV1::default();
        state.onboarding.last_step = 99;
        state.normalize().unwrap();
        assert_eq!(state.onboarding.last_step, ONBOARDING_STEP_COUNT - 1);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        fs::write(&path, b"{invalid").unwrap();
        let store = UiStateStore::new(&path);
        let recovered = store.load_read_only().unwrap();
        assert!(recovered.existed_on_disk);
        assert!(recovered.recovered_corrupt_state);
    }

    #[test]
    fn route_group_recommendations_dismissed_defaults_false_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let default_state = DesktopUiStateV1::default();
        assert!(!default_state.route_group_recommendations_dismissed);

        let mut legacy_json: serde_json::Value = serde_json::to_value(&default_state).unwrap();
        legacy_json
            .as_object_mut()
            .unwrap()
            .remove("routeGroupRecommendationsDismissed");
        fs::write(&path, serde_json::to_vec_pretty(&legacy_json).unwrap()).unwrap();

        let loaded_legacy = store.load_or_default(1_000).unwrap();
        assert!(!loaded_legacy.state.route_group_recommendations_dismissed);

        let mut dismissed = loaded_legacy.state;
        dismissed.route_group_recommendations_dismissed = true;
        store.save(&dismissed).unwrap();

        let reloaded = store.load_or_default(2_000).unwrap();
        assert!(reloaded.state.route_group_recommendations_dismissed);
    }

    #[test]
    fn bot_sidebar_ui_state_normalizes_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let mut state = DesktopUiStateV1::default();
        state.bot_sidebar.pinned_keys = vec![
            " bot:a ".to_string(),
            "".to_string(),
            "bot:a".to_string(),
            "room:r1".to_string(),
        ];
        state.bot_sidebar.groups = vec![
            BotCustomGroupState {
                id: " g1 ".to_string(),
                name: "  Productivity  ".to_string(),
                collapsed: false,
            },
            BotCustomGroupState {
                id: "g1".to_string(),
                name: "Duplicate".to_string(),
                collapsed: true,
            },
            BotCustomGroupState {
                id: "empty".to_string(),
                name: "   ".to_string(),
                collapsed: false,
            },
        ];
        state
            .bot_sidebar
            .bot_group_assignments
            .insert("bot_1".to_string(), " g1 ".to_string());
        state
            .bot_sidebar
            .bot_group_assignments
            .insert("bot_2".to_string(), "missing_group".to_string());
        state
            .bot_sidebar
            .bot_tags
            .insert("bot_1".to_string(), "  Research  ".to_string());
        state
            .bot_sidebar
            .bot_tags
            .insert("bot_2".to_string(), "   ".to_string());
        state.bot_sidebar.inspector_width = Some(999);

        store.save(&state).unwrap();
        let reloaded = store.load_or_default(3_000).unwrap();
        let sb = &reloaded.state.bot_sidebar;
        assert_eq!(sb.pinned_keys, vec!["bot:a", "room:r1"]);
        assert_eq!(sb.groups.len(), 1);
        assert_eq!(sb.groups[0].id, "g1");
        assert_eq!(sb.groups[0].name, "Productivity");
        assert_eq!(
            sb.bot_group_assignments.get("bot_1").map(String::as_str),
            Some("g1")
        );
        assert!(!sb.bot_group_assignments.contains_key("bot_2"));
        assert_eq!(
            sb.bot_tags.get("bot_1").map(String::as_str),
            Some("Research")
        );
        assert!(!sb.bot_tags.contains_key("bot_2"));
        assert_eq!(sb.inspector_width, Some(560));
    }

    #[test]
    fn bot_sidebar_sort_modes_and_bot_order_round_trip_and_normalize() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        // Legacy JSON omitting sortMode, topicSortMode, and botOrder defaults safely.
        let legacy: BotSidebarUiState =
            serde_json::from_str(r#"{"pinnedKeys":["bot:a"]}"#).unwrap();
        assert_eq!(legacy.sort_mode, BotSidebarSortMode::Created);
        assert_eq!(legacy.topic_sort_mode, BotTopicSortMode::Created);
        assert!(legacy.bot_order.is_empty());

        // Unknown future/legacy enum strings also fall back cleanly to Created.
        let unknown_modes: BotSidebarUiState =
            serde_json::from_str(r#"{"sortMode":"smart","topicSortMode":"magic"}"#).unwrap();
        assert_eq!(unknown_modes.sort_mode, BotSidebarSortMode::Created);
        assert_eq!(unknown_modes.topic_sort_mode, BotTopicSortMode::Created);

        let mut state = DesktopUiStateV1::default();
        state.bot_sidebar.sort_mode = BotSidebarSortMode::Manual;
        state.bot_sidebar.topic_sort_mode = BotTopicSortMode::Name;
        let mut raw_order = vec![
            " bot_b ".to_string(),
            "".to_string(),
            "   ".to_string(),
            "bot_a".to_string(),
            "bot_b".to_string(),
        ];
        for i in 0..600 {
            raw_order.push(format!("bot_extra_{i}"));
        }
        state.bot_sidebar.bot_order = raw_order;

        // Verify snake_case wire format before persistence round-trip.
        let serialized = serde_json::to_string(&state.bot_sidebar).unwrap();
        assert!(serialized.contains(r#""sortMode":"manual""#));
        assert!(serialized.contains(r#""topicSortMode":"name""#));
        assert!(serialized.contains(r#""botOrder""#));

        store.save(&state).unwrap();
        let reloaded = store.load_or_default(4_000).unwrap();
        let sb = &reloaded.state.bot_sidebar;
        assert_eq!(sb.sort_mode, BotSidebarSortMode::Manual);
        assert_eq!(sb.topic_sort_mode, BotTopicSortMode::Name);
        assert_eq!(sb.bot_order.len(), 512);
        assert_eq!(sb.bot_order[0], "bot_b");
        assert_eq!(sb.bot_order[1], "bot_a");
        assert_eq!(sb.bot_order[2], "bot_extra_0");

        // Manual bot_order is isolated per authority while sort modes stay shared.
        let mut auth_state = DesktopUiStateV1::default();
        auth_state.bot_sidebar.bot_order = vec!["bot_local_1".to_string()];
        auth_state.bot_sidebar.switch_authority("server:remote-z");
        assert!(auth_state.bot_sidebar.bot_order.is_empty());
        auth_state.bot_sidebar.bot_order = vec!["bot_remote_9".to_string()];
        assert_eq!(
            auth_state
                .bot_sidebar
                .state_for(SidebarUiState::LOCAL_AUTHORITY)
                .bot_order,
            vec!["bot_local_1"]
        );
        auth_state
            .bot_sidebar
            .switch_authority(SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(auth_state.bot_sidebar.bot_order, vec!["bot_local_1"]);
    }

    #[test]
    fn bot_sidebar_ui_state_isolates_groups_pins_and_tags_per_authority() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let mut state = DesktopUiStateV1::default();
        assert_eq!(
            state.bot_sidebar.active_authority(),
            SidebarUiState::LOCAL_AUTHORITY
        );

        // Local instance creates a group, pin, and tag.
        state.bot_sidebar.groups.push(BotCustomGroupState {
            id: "grp-local".to_string(),
            name: "Local Team".to_string(),
            collapsed: false,
        });
        state
            .bot_sidebar
            .pinned_keys
            .push("bot:local-1".to_string());
        state
            .bot_sidebar
            .bot_group_assignments
            .insert("local-1".to_string(), "grp-local".to_string());
        state
            .bot_sidebar
            .bot_tags
            .insert("local-1".to_string(), "LocalTag".to_string());

        // Switching to remote instance B starts clean (zero bleed from local).
        state.bot_sidebar.switch_authority("server:remote-b");
        assert!(state.bot_sidebar.groups.is_empty());
        assert!(state.bot_sidebar.pinned_keys.is_empty());
        assert!(state.bot_sidebar.bot_group_assignments.is_empty());
        assert!(state.bot_sidebar.bot_tags.is_empty());

        // Creating and then deleting a group on remote B must never touch local.
        state.bot_sidebar.groups.push(BotCustomGroupState {
            id: "grp-remote".to_string(),
            name: "Remote Ops".to_string(),
            collapsed: false,
        });
        state
            .bot_sidebar
            .pinned_keys
            .push("bot:remote-1".to_string());
        state.bot_sidebar.groups.clear();

        // Parked local state remains completely intact.
        let local_parked = state.bot_sidebar.state_for(SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(local_parked.groups.len(), 1);
        assert_eq!(local_parked.groups[0].id, "grp-local");
        assert_eq!(local_parked.pinned_keys, vec!["bot:local-1"]);
        assert_eq!(
            local_parked.bot_tags.get("local-1").map(String::as_str),
            Some("LocalTag")
        );

        // Mutating parked local state must not touch active remote B.
        state
            .bot_sidebar
            .mutate_state_for(SidebarUiState::LOCAL_AUTHORITY, |local| {
                local.pinned_keys.push("room:local-room".to_string());
            });
        assert_eq!(state.bot_sidebar.pinned_keys, vec!["bot:remote-1"]);

        // Persist and reload: switching back to local restores everything cleanly.
        store.save(&state).unwrap();
        let mut reloaded = store.load_or_default(3_000).unwrap().state;
        assert_eq!(reloaded.bot_sidebar.active_authority(), "server:remote-b");
        assert_eq!(reloaded.bot_sidebar.pinned_keys, vec!["bot:remote-1"]);

        reloaded
            .bot_sidebar
            .switch_authority(SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(reloaded.bot_sidebar.groups.len(), 1);
        assert_eq!(reloaded.bot_sidebar.groups[0].name, "Local Team");
        assert_eq!(
            reloaded.bot_sidebar.pinned_keys,
            vec!["bot:local-1", "room:local-room"]
        );
        assert_eq!(
            reloaded
                .bot_sidebar
                .bot_group_assignments
                .get("local-1")
                .map(String::as_str),
            Some("grp-local")
        );
    }

    /// A group's split workspace moved into `PaneLayout`, flattened into the
    /// group. The saved document must not notice: the same bytes load and
    /// save back unchanged, in the same key order.
    #[test]
    fn session_group_pane_layout_keeps_the_saved_document_byte_for_byte() {
        let group: crate::SessionGroupUiState =
            serde_json::from_str(crate::session_group::SESSION_GROUP_DOCUMENT_FIXTURE).unwrap();
        let mut state = DesktopUiStateV1::default();
        state
            .sidebar
            .organization
            .groups
            .insert("group-1".into(), group);
        state.normalize().unwrap();
        let compact = serde_json::to_string(&state).unwrap();
        assert!(
            compact.contains(&format!(
                "\"groups\":{{\"group-1\":{}}}",
                crate::session_group::SESSION_GROUP_DOCUMENT_FIXTURE
            )),
            "group document changed: {compact}"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);
        store.save(&state).unwrap();
        let saved = std::fs::read(&path).unwrap();
        let loaded = store.load_read_only().unwrap().state;
        assert_eq!(
            loaded.sidebar.organization.groups,
            state.sidebar.organization.groups
        );
        store.save(&loaded).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), saved);
    }

    /// The ad-hoc split as `desktop-ui-state.json` stores it under one runtime
    /// authority: two panes, the second focused.
    const SESSION_SPLIT_FIXTURE: &str = r#"{"local":{"layout":{"kind":"split","id":"split-1","direction":"horizontal","children":[{"kind":"pane","pane":{"id":"session-group-pane-main","sessionIds":["a","b"],"activeSessionId":"a"}},{"kind":"pane","pane":{"id":"pane-2","sessionIds":["c"],"activeSessionId":"c"}}],"sizes":[500,500]},"focusedPaneId":"pane-2"}}"#;

    /// `session_split` is additive: a document that never had a split keeps
    /// its exact bytes, and one that has a split saves and loads it back
    /// unchanged under its authority.
    #[test]
    fn session_split_is_additive_and_round_trips_per_authority() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let mut plain = DesktopUiStateV1::default();
        plain.normalize().unwrap();
        let plain_json = serde_json::to_string(&plain).unwrap();
        assert!(!plain_json.contains("sessionSplit"), "{plain_json}");
        store.save(&plain).unwrap();
        let plain_bytes = std::fs::read(&path).unwrap();
        let reloaded = store.load_read_only().unwrap().state;
        assert!(reloaded.session_split.is_empty());
        store.save(&reloaded).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), plain_bytes);

        // A document written before the field existed still loads.
        let mut legacy = serde_json::to_value(&plain).unwrap();
        legacy.as_object_mut().unwrap().remove("sessionSplit");
        let legacy: DesktopUiStateV1 = serde_json::from_value(legacy).unwrap();
        assert!(legacy.session_split.is_empty());

        let mut state = plain.clone();
        state.session_split =
            serde_json::from_str::<BTreeMap<String, crate::PaneLayout>>(SESSION_SPLIT_FIXTURE)
                .unwrap();
        state.normalize().unwrap();
        let compact = serde_json::to_string(&state).unwrap();
        assert!(
            compact.contains(&format!("\"sessionSplit\":{SESSION_SPLIT_FIXTURE}")),
            "session split changed: {compact}"
        );
        store.save(&state).unwrap();
        let saved = std::fs::read(&path).unwrap();
        let loaded = store.load_or_default(1).unwrap().state;
        assert_eq!(loaded.session_split, state.session_split);
        store.save(&loaded).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        // The split is desktop-local presentation: it is not sidebar state.
        assert_eq!(loaded.sidebar, state.sidebar);
    }

    #[test]
    fn session_split_normalization_bounds_authorities_and_spent_splits() {
        let split: crate::PaneLayout =
            serde_json::from_str::<BTreeMap<String, crate::PaneLayout>>(SESSION_SPLIT_FIXTURE)
                .unwrap()
                .remove("local")
                .unwrap();
        let mut state = DesktopUiStateV1::default();
        for index in 0..SESSION_SPLIT_AUTHORITY_LIMIT + 3 {
            state
                .session_split
                .insert(format!("server:{index:02}"), split.clone());
        }
        // One pane showing one session is the plain session view.
        state.session_split.insert(
            "local".into(),
            crate::PaneLayout::single_pane("pane-1", &["a".to_string()]),
        );
        state.session_split.insert("   ".into(), split.clone());
        state.normalize().unwrap();
        assert_eq!(state.session_split.len(), SESSION_SPLIT_AUTHORITY_LIMIT);
        assert!(!state.session_split.contains_key("local"));
        assert!(!state.session_split.contains_key("   "));
        assert!(state.session_split.values().all(|layout| layout == &split));
    }

    #[test]
    fn sidebar_top_nav_order_and_workspace_feature_prefs_round_trip() {
        assert_eq!(
            SidebarTopNavItem::normalize_order(&[
                SidebarTopNavItem::UsageStatistics,
                SidebarTopNavItem::UsageStatistics,
                SidebarTopNavItem::NewSession,
            ]),
            vec![
                SidebarTopNavItem::UsageStatistics,
                SidebarTopNavItem::NewSession,
                SidebarTopNavItem::ConfigCenter,
                SidebarTopNavItem::RepoHub,
                SidebarTopNavItem::Workflows,
            ]
        );
        assert!(SidebarTopNavItem::is_default_order(&[]));
        assert!(SidebarTopNavItem::is_default_order(
            &SidebarTopNavItem::DEFAULT_ORDER
        ));

        // Moving relative to visible items skips hidden items cleanly.
        let order = vec![
            SidebarTopNavItem::NewSession,
            SidebarTopNavItem::RepoHub,
            SidebarTopNavItem::ConfigCenter,
            SidebarTopNavItem::UsageStatistics,
            SidebarTopNavItem::Workflows,
        ];
        let visible = vec![
            SidebarTopNavItem::NewSession,
            SidebarTopNavItem::ConfigCenter,
            SidebarTopNavItem::UsageStatistics,
            SidebarTopNavItem::Workflows,
        ];
        let moved_up = SidebarTopNavItem::move_visible_item(
            &order,
            &visible,
            SidebarTopNavItem::ConfigCenter,
            SidebarTopNavMoveAction::MoveUp,
        );
        assert_eq!(
            moved_up,
            vec![
                SidebarTopNavItem::ConfigCenter,
                SidebarTopNavItem::NewSession,
                SidebarTopNavItem::RepoHub,
                SidebarTopNavItem::UsageStatistics,
                SidebarTopNavItem::Workflows,
            ]
        );
        let moved_bottom = SidebarTopNavItem::move_visible_item(
            &moved_up,
            &[
                SidebarTopNavItem::ConfigCenter,
                SidebarTopNavItem::NewSession,
                SidebarTopNavItem::UsageStatistics,
                SidebarTopNavItem::Workflows,
            ],
            SidebarTopNavItem::ConfigCenter,
            SidebarTopNavMoveAction::MoveToBottom,
        );
        assert_eq!(
            moved_bottom,
            vec![
                SidebarTopNavItem::NewSession,
                SidebarTopNavItem::RepoHub,
                SidebarTopNavItem::UsageStatistics,
                SidebarTopNavItem::Workflows,
                SidebarTopNavItem::ConfigCenter,
            ]
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let mut state = DesktopUiStateV1::default();
        state.sidebar.top_nav_order = vec![
            SidebarTopNavItem::UsageStatistics,
            SidebarTopNavItem::ConfigCenter,
        ];
        state.sidebar.repo_hub_sidebar_disabled = true;
        state.bot_sidebar.enabled = false;
        state.bot_sidebar.show_unread_badge = false;
        state.workbench.repo_hub_composer_references = false;
        state.workbench.repo_hub_git_branch_card = false;
        state.workbench.repo_hub_default_tab = RepoHubDefaultTab::Issues;

        store.save(&state).unwrap();
        let reloaded = store.load_or_default(4_000).unwrap().state;
        assert_eq!(
            reloaded.sidebar.top_nav_order,
            vec![
                SidebarTopNavItem::UsageStatistics,
                SidebarTopNavItem::ConfigCenter,
                SidebarTopNavItem::NewSession,
                SidebarTopNavItem::RepoHub,
                SidebarTopNavItem::Workflows,
            ]
        );
        assert!(reloaded.sidebar.repo_hub_sidebar_disabled);
        assert!(!reloaded.bot_sidebar.enabled);
        assert!(!reloaded.bot_sidebar.show_unread_badge);
        assert!(!reloaded.workbench.repo_hub_composer_references);
        assert!(!reloaded.workbench.repo_hub_git_branch_card);
        assert_eq!(
            reloaded.workbench.repo_hub_default_tab,
            RepoHubDefaultTab::Issues
        );
    }

    #[test]
    fn repo_hub_ui_state_round_trips_normalizes_and_clears_stale_workspace_selections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        // Default state omits the `repoHub` key to preserve existing payload shape.
        let default_json = serde_json::to_string(&DesktopUiStateV1::default()).unwrap();
        assert!(!default_json.contains("\"repoHub\""));

        let mut state = DesktopUiStateV1::default();
        state.workbench.repo_hub_workspace_id = Some("ws_target".to_string());
        state.workbench.repo_hub = RepoHubUiState {
            all_projects_scope: false,
            active_tab: Some(RepoHubActiveTab::Branches),
            state_filter: "merged".to_string(),
            quick_filter: Some(RepoHubPrQuickFilter::ReviewRequested),
            pr_sub_tab: RepoHubPrSubTab::Files,
            selected_pr_number: Some(42),
            selected_issue_number: Some(17),
            selected_ci_run_id: Some(9001),
            ci_status_filter: RepoHubCiStatusFilter::Failing,
            ci_workflow_filter: Some("CI".to_string()),
            selected_release_tag: Some("v0.2.1".to_string()),
            selected_board_id: Some("board_1".to_string()),
            git_history_all_branches: false,
            git_history_branch_filter: Some("feat/memory".to_string()),
            selected_commit_hash: Some("abcdef123456".to_string()),
            steward_activity_filter: RepoHubStewardActivityFilter::WaitingApproval,
            list_pane_width: Some(372.0),
        };

        store.save(&state).unwrap();
        let mut reloaded = store.load_or_default(4_000).unwrap().state;
        assert_eq!(
            reloaded.workbench.repo_hub_workspace_id.as_deref(),
            Some("ws_target")
        );
        assert_eq!(reloaded.workbench.repo_hub, state.workbench.repo_hub);

        // Normalization clamps invalid filter/width values and reconciles all-projects + Branches.
        reloaded.workbench.repo_hub.all_projects_scope = true;
        reloaded.workbench.repo_hub.state_filter = "bogus".to_string();
        reloaded.workbench.repo_hub.list_pane_width = Some(999.0);
        reloaded.workbench.repo_hub.git_history_all_branches = true;
        reloaded.workbench.repo_hub.git_history_branch_filter = Some("stale".to_string());
        reloaded.normalize().unwrap();
        assert_eq!(
            reloaded.workbench.repo_hub.active_tab,
            Some(RepoHubActiveTab::ChangeRequests)
        );
        assert_eq!(reloaded.workbench.repo_hub.state_filter, "open");
        assert_eq!(reloaded.workbench.repo_hub.list_pane_width, Some(440.0));
        assert_eq!(reloaded.workbench.repo_hub.git_history_branch_filter, None);

        // Stale workspace cleanup drops workspace-scoped selections while keeping user preferences.
        reloaded.cleanup_stale_ids(&UiStateReferences::default());
        assert_eq!(reloaded.workbench.repo_hub_workspace_id, None);
        assert_eq!(reloaded.workbench.repo_hub.selected_pr_number, None);
        assert_eq!(reloaded.workbench.repo_hub.selected_issue_number, None);
        assert_eq!(reloaded.workbench.repo_hub.selected_ci_run_id, None);
        assert_eq!(reloaded.workbench.repo_hub.ci_workflow_filter, None);
        assert_eq!(reloaded.workbench.repo_hub.selected_release_tag, None);
        assert_eq!(reloaded.workbench.repo_hub.selected_board_id, None);
        assert_eq!(reloaded.workbench.repo_hub.selected_commit_hash, None);
        assert_eq!(
            reloaded.workbench.repo_hub.pr_sub_tab,
            RepoHubPrSubTab::Files
        );
        assert_eq!(
            reloaded.workbench.repo_hub.ci_status_filter,
            RepoHubCiStatusFilter::Failing
        );
        assert_eq!(
            reloaded.workbench.repo_hub.steward_activity_filter,
            RepoHubStewardActivityFilter::WaitingApproval
        );
        assert_eq!(reloaded.workbench.repo_hub.list_pane_width, Some(440.0));
    }

    #[test]
    fn sidebar_mode_tab_order_defaults_maps_indices_and_round_trips() {
        assert_eq!(
            WorkbenchUiState::default().sidebar_mode_tab_order,
            SidebarModeTabOrder::ProjectsFirst
        );
        assert!(SidebarModeTabOrder::ProjectsFirst.is_default());
        assert!(!SidebarModeTabOrder::BotsFirst.is_default());

        assert_eq!(SidebarModeTabOrder::ProjectsFirst.selected_index(false), 0);
        assert_eq!(SidebarModeTabOrder::ProjectsFirst.selected_index(true), 1);
        assert_eq!(SidebarModeTabOrder::BotsFirst.selected_index(false), 1);
        assert_eq!(SidebarModeTabOrder::BotsFirst.selected_index(true), 0);

        assert_eq!(
            SidebarModeTabOrder::ProjectsFirst.bot_mode_for_index(0),
            Some(false)
        );
        assert_eq!(
            SidebarModeTabOrder::ProjectsFirst.bot_mode_for_index(1),
            Some(true)
        );
        assert_eq!(
            SidebarModeTabOrder::ProjectsFirst.bot_mode_for_index(2),
            None
        );
        assert_eq!(
            SidebarModeTabOrder::BotsFirst.bot_mode_for_index(0),
            Some(true)
        );
        assert_eq!(
            SidebarModeTabOrder::BotsFirst.bot_mode_for_index(1),
            Some(false)
        );
        assert_eq!(SidebarModeTabOrder::BotsFirst.bot_mode_for_index(2), None);

        assert!(!SidebarModeTabOrder::ProjectsFirst.default_bot_mode(true));
        assert!(!SidebarModeTabOrder::ProjectsFirst.default_bot_mode(false));
        assert!(SidebarModeTabOrder::BotsFirst.default_bot_mode(true));
        assert!(!SidebarModeTabOrder::BotsFirst.default_bot_mode(false));

        let default_json = serde_json::to_value(DesktopUiStateV1::default()).unwrap();
        assert!(
            default_json["workbench"]
                .as_object()
                .is_some_and(|wb| !wb.contains_key("sidebarModeTabOrder"))
        );

        let legacy_decoded =
            decode_and_migrate(&serde_json::to_vec(&default_json).unwrap()).unwrap();
        assert_eq!(
            legacy_decoded.workbench.sidebar_mode_tab_order,
            SidebarModeTabOrder::ProjectsFirst
        );

        let mut custom = DesktopUiStateV1::default();
        custom.workbench.sidebar_mode_tab_order = SidebarModeTabOrder::BotsFirst;
        let round_trip = decode_and_migrate(&serde_json::to_vec(&custom).unwrap()).unwrap();
        assert_eq!(
            round_trip.workbench.sidebar_mode_tab_order,
            SidebarModeTabOrder::BotsFirst
        );
    }

    #[test]
    fn bot_live_configs_round_trip_clamp_and_decode_legacy_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let bot_id = vibex_core::BotId::new();
        let mut state = DesktopUiStateV1::default();
        assert_eq!(
            state
                .bot_live_config_for(&bot_id, vibex_core::BotAutonomyPreset::Cautious)
                .default_mode,
            vibex_core::BotLiveCoPilotMode::Guide
        );

        let cfg = vibex_core::BotLiveCoPilotConfig {
            backend: Some(vibex_core::BotLiveBackendSelection::Composed {
                brain_source: vibex_core::BotLiveBrainSource::Gateway {
                    model: "claude-sonnet-4-5".to_string(),
                },
                stt: vibex_core::BotLiveSttConfig::LocalLoopback {
                    base_url: "http://127.0.0.1:8178".to_string(),
                    language: Some("zh".to_string()),
                },
                tts: vibex_core::BotLiveTtsConfig::SystemNative { voice: None },
            }),
            default_mode: vibex_core::BotLiveCoPilotMode::Demonstrate,
            default_capture_scope: vibex_core::BotLiveCaptureScope::VirtualDesktop,
            speak_replies: false,
            pointer_copilot_enabled: true,
            show_subtitles: false,
            idle_timeout_secs: 99_999, // exceeds max; must clamp
            ..Default::default()
        };

        state.set_bot_live_config(&bot_id, cfg);
        state.bot_live_configs.insert(
            "   ".to_string(),
            vibex_core::BotLiveCoPilotConfig::default(),
        );

        store.save(&state).unwrap();
        let reloaded = store.load_or_default(4_000).unwrap().state;
        assert_eq!(reloaded.bot_live_configs.len(), 1);
        let saved = reloaded
            .bot_live_config_for(&bot_id, vibex_core::BotAutonomyPreset::StandardEngineering);
        assert_eq!(
            saved.idle_timeout_secs,
            vibex_core::BOT_LIVE_MAX_IDLE_TIMEOUT_SECS
        );
        assert_eq!(
            saved.default_mode,
            vibex_core::BotLiveCoPilotMode::Demonstrate
        );
        assert_eq!(
            saved.default_capture_scope,
            vibex_core::BotLiveCaptureScope::VirtualDesktop
        );
        assert!(!saved.speak_replies);
        assert!(!saved.show_subtitles);
        assert!(matches!(
            saved.backend,
            Some(vibex_core::BotLiveBackendSelection::Composed { .. })
        ));

        // Legacy JSON missing `botLiveConfigs` decodes cleanly with empty map.
        let mut raw_value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        raw_value.as_object_mut().unwrap().remove("botLiveConfigs");
        std::fs::write(&path, serde_json::to_string_pretty(&raw_value).unwrap()).unwrap();
        let legacy = store.load_or_default(4_000).unwrap().state;
        assert!(legacy.bot_live_configs.is_empty());
    }

    #[test]
    fn concurrent_atomic_save_and_backup_snapshot_use_private_unique_temps_with_zero_leaks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&path);

        let handles: Vec<_> = (0..6)
            .map(|worker| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for iter in 0..8 {
                        let mut state = DesktopUiStateV1::default();
                        state.workbench.selected_session_id =
                            Some(format!("session_{worker}_{iter}"));
                        store.save(&state).unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }

        let loaded = store.load_or_default(5_000).unwrap();
        assert!(loaded.existed_on_disk);
        assert!(!loaded.recovered_corrupt_state);

        #[cfg(unix)]
        {
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "saved desktop-ui-state.json must be 0600");
        }

        let backup_dir = dir.path().join("backups");
        let meta = store.backup_snapshot(&backup_dir, 9_001).unwrap();
        let backup_path = backup_dir.join(&meta.backup_file);
        let backup_bytes = fs::read(&backup_path).unwrap();
        assert_eq!(meta.size_bytes, backup_bytes.len() as u64);
        assert_eq!(meta.checksum, sha256_bytes(&backup_bytes));

        #[cfg(unix)]
        {
            let mode = fs::metadata(&backup_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "backup snapshot must be 0600");
        }

        for check_dir in [dir.path(), backup_dir.as_path()] {
            let leftovers: Vec<String> = fs::read_dir(check_dir)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.contains(".tmp-"))
                .collect();
            assert!(
                leftovers.is_empty(),
                "found leftover temp files in {}: {leftovers:?}",
                check_dir.display()
            );
        }
    }

    #[test]
    fn oversized_ui_state_recovers_via_quarantine_without_unbounded_read() {
        struct CountingReader {
            remaining: usize,
            bytes_read: usize,
        }

        impl Read for CountingReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.remaining == 0 {
                    return Ok(0);
                }
                let n = buf.len().min(self.remaining);
                buf[..n].fill(b' ');
                self.remaining -= n;
                self.bytes_read += n;
                Ok(n)
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-ui-state.json");
        {
            let file = File::create(&path).unwrap();
            file.set_len(MAX_UI_STATE_FILE_BYTES + 1).unwrap();
        }
        let store = UiStateStore::new(&path);

        // Read-only load reports corruption without mutating disk or reading > 32 MiB.
        let read_only = store.load_read_only().unwrap();
        assert!(read_only.existed_on_disk);
        assert!(read_only.recovered_corrupt_state);
        assert!(read_only.corrupt_backup_path.is_none());
        assert_eq!(read_only.state, DesktopUiStateV1::default());
        assert!(path.exists());

        // Quarantine load renames the oversized file aside and recovers defaults.
        let recovered = store.load_or_default(7_777).unwrap();
        assert!(recovered.existed_on_disk);
        assert!(recovered.recovered_corrupt_state);
        assert!(!path.exists());
        let quarantined = recovered
            .corrupt_backup_path
            .expect("oversized state must be quarantined");
        assert!(quarantined.exists());
        assert_eq!(
            fs::metadata(&quarantined).unwrap().len(),
            MAX_UI_STATE_FILE_BYTES + 1
        );
        assert_eq!(recovered.state, DesktopUiStateV1::default());

        // Streaming reader stops at MAX_UI_STATE_FILE_BYTES + 1 even if a file grows mid-read.
        let mut reader = CountingReader {
            remaining: MAX_UI_STATE_FILE_BYTES as usize + 65_536,
            bytes_read: 0,
        };
        let outcome = read_bounded_bytes_from_reader(&mut reader, MAX_UI_STATE_FILE_BYTES).unwrap();
        assert!(matches!(outcome, BoundedUiStateRead::Oversized));
        assert_eq!(reader.bytes_read, MAX_UI_STATE_FILE_BYTES as usize + 1);
    }

    #[test]
    fn prune_corrupt_backups_skips_symlinks_dirs_and_honors_scan_limit() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("desktop-ui-state.json");
        let store = UiStateStore::new(&state_path).with_corrupt_backup_limit(2);

        // Create 4 regular corrupt backups; the 2 oldest should be pruned.
        for ts in [1001, 1002, 1003, 1004] {
            fs::write(
                dir.path()
                    .join(format!("desktop-ui-state.json.corrupt-{ts}.json")),
                b"{bad",
            )
            .unwrap();
        }
        // Create a directory matching the corrupt backup pattern (sorts earliest).
        let dir_backup = dir.path().join("desktop-ui-state.json.corrupt-0001.json");
        fs::create_dir(&dir_backup).unwrap();

        #[cfg(unix)]
        let (target_file, live_link, dangling_link) = {
            use std::os::unix::fs::symlink;

            let target_file = dir.path().join("outside-target.json");
            fs::write(&target_file, b"keep-target").unwrap();
            let live_link = dir.path().join("desktop-ui-state.json.corrupt-0000.json");
            symlink(&target_file, &live_link).unwrap();

            let dangling_link = dir.path().join("desktop-ui-state.json.corrupt-0002.json");
            symlink(dir.path().join("does-not-exist.json"), &dangling_link).unwrap();

            (target_file, live_link, dangling_link)
        };

        store.prune_corrupt_backups().unwrap();

        // Only regular backups 1001 and 1002 are pruned; 1003 and 1004 remain.
        assert!(
            !dir.path()
                .join("desktop-ui-state.json.corrupt-1001.json")
                .exists()
        );
        assert!(
            !dir.path()
                .join("desktop-ui-state.json.corrupt-1002.json")
                .exists()
        );
        assert!(
            dir.path()
                .join("desktop-ui-state.json.corrupt-1003.json")
                .is_file()
        );
        assert!(
            dir.path()
                .join("desktop-ui-state.json.corrupt-1004.json")
                .is_file()
        );
        assert!(
            dir_backup.is_dir(),
            "matching directory must never be removed"
        );

        #[cfg(unix)]
        {
            assert!(
                fs::symlink_metadata(&live_link)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "matching symlink must never be removed"
            );
            assert_eq!(fs::read(&target_file).unwrap(), b"keep-target");
            assert!(
                fs::symlink_metadata(&dangling_link)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "matching dangling symlink must never be removed"
            );
        }

        // Verify scan cap bounds directory traversal cleanly.
        let capped_dir = tempfile::tempdir().unwrap();
        let capped_store = UiStateStore::new(capped_dir.path().join("desktop-ui-state.json"))
            .with_corrupt_backup_limit(2);
        for idx in 0..20 {
            fs::write(
                capped_dir
                    .path()
                    .join(format!("desktop-ui-state.json.corrupt-{idx:04}.json")),
                b"{bad",
            )
            .unwrap();
        }
        capped_store
            .prune_corrupt_backups_with_scan_limit(5)
            .unwrap();
        let remaining = fs::read_dir(capped_dir.path()).unwrap().count();
        assert_eq!(
            remaining, 17,
            "scanning at most 5 entries with limit 2 removes exactly 3 backups (20 -> 17)"
        );
    }

    #[test]
    fn whats_new_state_defaults_decodes_legacy_and_normalizes_bounds() {
        let defaults = DesktopUiStateV1::default();
        assert_eq!(defaults.whats_new.last_seen_version, None);
        assert!(defaults.whats_new.show_after_update);
        assert!(defaults.whats_new.dismissed_tip_ids.is_empty());

        // A state file serialized before `whatsNew` existed must decode with defaults.
        let mut legacy_json = serde_json::to_value(&defaults).unwrap();
        legacy_json.as_object_mut().unwrap().remove("whatsNew");
        let decoded: DesktopUiStateV1 = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(decoded.whats_new.last_seen_version, None);
        assert!(decoded.whats_new.show_after_update);
        assert!(decoded.whats_new.dismissed_tip_ids.is_empty());

        // Round-trip + normalization bounds.
        let mut state = DesktopUiStateV1::default();
        state.whats_new.last_seen_version = Some("  0.2.1  ".to_string());
        state.whats_new.show_after_update = false;
        state.whats_new.dismissed_tip_ids.insert("   ".to_string());
        for idx in 0..(WHATS_NEW_DISMISSED_TIP_LIMIT + 20) {
            state
                .whats_new
                .dismissed_tip_ids
                .insert(format!("tip-{idx:03}"));
        }
        state.normalize().unwrap();
        assert_eq!(state.whats_new.last_seen_version.as_deref(), Some("0.2.1"));
        assert!(!state.whats_new.show_after_update);
        assert_eq!(
            state.whats_new.dismissed_tip_ids.len(),
            WHATS_NEW_DISMISSED_TIP_LIMIT
        );

        let serialized = serde_json::to_string(&state).unwrap();
        let round_trip: DesktopUiStateV1 = serde_json::from_str(&serialized).unwrap();
        assert_eq!(round_trip.whats_new, state.whats_new);
    }

    #[test]
    fn prompt_drafts_round_trip_legacy_compat_and_normalization_bounds() {
        // Legacy composer JSON without `promptDrafts` decodes empty.
        let legacy: ComposerUiState =
            serde_json::from_str(r#"{"terminalIds":[]}"#).expect("legacy composer state decodes");
        assert!(legacy.prompt_drafts.is_empty());

        let valid_blob = format!("{}{}.png", COMPOSER_DRAFT_BLOB_URI_PREFIX, "a".repeat(64));
        let traversal_blob = format!("{}../escape.png", COMPOSER_DRAFT_BLOB_URI_PREFIX);
        let mut state = DesktopUiStateV1::default();
        state.composer.prompt_drafts = vec![
            // Empty entry should be dropped.
            ComposerPromptDraftEntry {
                id: "empty".into(),
                authority_id: "local".into(),
                scope: ComposerDraftScope::NewSession { project_id: None },
                source_label: None,
                created_at_ms: 100,
                text: "   \n ".into(),
                tokens: Vec::new(),
                attachments: Vec::new(),
                command: None,
            },
            // Older entry with valid token, corrupt token, valid blob, and traversal blob.
            ComposerPromptDraftEntry {
                id: "draft-old".into(),
                authority_id: "  ".into(),
                scope: ComposerDraftScope::Session {
                    session_id: "sess-1".into(),
                },
                source_label: Some("vibex".into()),
                created_at_ms: 200,
                text: "check @src/lib.rs\r\nnow".into(),
                tokens: vec![
                    PersistedInlineToken {
                        id: "reference:file:src/lib.rs".into(),
                        start: 6,
                        end: 17,
                        text: "@src/lib.rs".into(),
                    },
                    // Overlapping / mismatched token must be dropped cleanly.
                    PersistedInlineToken {
                        id: "bad-overlap".into(),
                        start: 10,
                        end: 17,
                        text: "lib.rs".into(),
                    },
                    PersistedInlineToken {
                        id: "bad-oob".into(),
                        start: 50,
                        end: 60,
                        text: "oob".into(),
                    },
                ],
                attachments: vec![
                    vibex_core::MessageAttachment {
                        label: "shot.png".into(),
                        mime_type: Some("image/png".into()),
                        uri: Some(valid_blob.clone()),
                        inline_text_offset: Some(0),
                    },
                    vibex_core::MessageAttachment {
                        label: "bad.png".into(),
                        mime_type: Some("image/png".into()),
                        uri: Some(traversal_blob),
                        inline_text_offset: Some(9999),
                    },
                ],
                command: None,
            },
            // Newer entry.
            ComposerPromptDraftEntry {
                id: "draft-new".into(),
                authority_id: "local".into(),
                scope: ComposerDraftScope::NewSession {
                    project_id: Some("proj-1".into()),
                },
                source_label: Some("Home".into()),
                created_at_ms: 500,
                text: "later task".into(),
                tokens: Vec::new(),
                attachments: Vec::new(),
                command: None,
            },
        ];

        state.normalize().expect("state normalizes");
        assert_eq!(state.composer.prompt_drafts.len(), 2);
        // Sorted newest first.
        assert_eq!(state.composer.prompt_drafts[0].id, "draft-new");
        assert_eq!(state.composer.prompt_drafts[1].id, "draft-old");
        let old = &state.composer.prompt_drafts[1];
        assert_eq!(old.authority_id, SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(old.text, "check @src/lib.rs\nnow");
        assert_eq!(old.tokens.len(), 1);
        assert_eq!(old.tokens[0].id, "reference:file:src/lib.rs");
        assert_eq!(old.attachments[0].uri.as_deref(), Some(valid_blob.as_str()));
        assert_eq!(old.attachments[1].uri, None);
        assert_eq!(
            old.attachments[1].inline_text_offset,
            Some(old.text.encode_utf16().count() as u32)
        );

        let encoded = serde_json::to_string(&state).unwrap();
        let decoded: DesktopUiStateV1 = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.composer.prompt_drafts, state.composer.prompt_drafts);
    }

    #[test]
    fn prompt_draft_transitions_enforce_cap_swap_undo_and_session_cleanup() {
        let make = |id: &str, session: &str, ts: i64| ComposerPromptDraftEntry {
            id: id.into(),
            authority_id: "local".into(),
            scope: ComposerDraftScope::Session {
                session_id: session.into(),
            },
            source_label: None,
            created_at_ms: ts,
            text: format!("body {id}"),
            tokens: Vec::new(),
            attachments: Vec::new(),
            command: None,
        };

        let mut drafts = Vec::new();
        for idx in 0..(COMPOSER_PROMPT_DRAFT_LIMIT + 3) {
            let evicted = push_prompt_draft(
                &mut drafts,
                make(&format!("d-{idx}"), "sess-a", idx as i64 + 1),
            );
            if idx < COMPOSER_PROMPT_DRAFT_LIMIT {
                assert!(evicted.is_empty());
            } else {
                assert_eq!(evicted.len(), 1);
            }
        }
        assert_eq!(drafts.len(), COMPOSER_PROMPT_DRAFT_LIMIT);
        assert_eq!(
            drafts[0].id,
            format!("d-{}", COMPOSER_PROMPT_DRAFT_LIMIT + 2)
        );

        // Atomic swap removes target and pushes replacement at top.
        let (restored, evicted) = swap_prompt_draft(
            &mut drafts,
            "d-10",
            Some(make("swapped-in", "sess-a", 10_000)),
        )
        .expect("target exists");
        assert_eq!(restored.id, "d-10");
        assert!(evicted.is_empty());
        assert_eq!(drafts[0].id, "swapped-in");
        assert!(!drafts.iter().any(|entry| entry.id == "d-10"));

        // Session cleanup only removes that session's entries.
        push_prompt_draft(&mut drafts, make("other-sess", "sess-b", 20_000));
        let removed = remove_prompt_drafts_for_session(&mut drafts, "local", "sess-a");
        assert_eq!(removed.len(), COMPOSER_PROMPT_DRAFT_LIMIT - 1);
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].id, "other-sess");

        // Adding another draft before undo causes undo to evict 1 oldest entry past the cap.
        push_prompt_draft(&mut drafts, make("other-sess-2", "sess-b", 21_000));
        let undo_evicted = restore_removed_prompt_drafts(&mut drafts, removed);
        assert_eq!(drafts.len(), COMPOSER_PROMPT_DRAFT_LIMIT);
        assert_eq!(drafts[0].id, "other-sess-2");
        assert_eq!(drafts[1].id, "other-sess");
        assert_eq!(undo_evicted.len(), 1);
    }

    #[test]
    fn desktop_layout_surface_sidebar_and_right_workbench_models_round_trip() {
        let defaults = DesktopUiStateV1::default();
        assert_eq!(
            defaults.appearance.surface_style,
            WorkspaceSurfaceStyle::FloatingSheets
        );
        assert!(defaults.appearance.sidebar_frosted_glass);
        assert_eq!(defaults.sidebar.layout_style, SidebarLayoutStyle::Classic);
        assert_eq!(
            defaults.sidebar.multi_instance_layout,
            SidebarMultiInstanceLayout::Tabs
        );
        assert!(defaults.sidebar.hover_peek_enabled);
        assert!(defaults.sidebar.auto_follow_active_session);
        assert!(defaults.sidebar.show_session_activity_time);
        assert!(!defaults.sidebar.auto_collapse_on_stage_page);
        assert_eq!(defaults.right_rail.style, RightWorkbenchStyle::ActivityRail);
        assert_eq!(
            defaults.right_rail.split_policy,
            RightPanelSplitPolicy::SideBySide
        );
        assert!(!defaults.right_rail.unified_pin_file_tree);
        assert_eq!(
            defaults.workbench.bottom_terminal_span,
            BottomTerminalSpan::FullWorkspace
        );
        assert!(defaults.workbench.topbar_show_history_buttons);
        assert!(defaults.workbench.topbar_show_capability_pills);

        let mut custom = defaults;
        custom.appearance.surface_style = WorkspaceSurfaceStyle::Tiled;
        custom.sidebar.layout_style = SidebarLayoutStyle::ActivityRail;
        custom.sidebar.hover_peek_enabled = false;
        custom.sidebar.auto_collapse_on_stage_page = true;
        assert!(
            custom
                .sidebar
                .set_top_nav_item_hidden(SidebarTopNavItem::RepoHub, true)
        );
        assert!(custom.sidebar.repo_hub_sidebar_disabled);
        assert!(
            custom
                .sidebar
                .set_top_nav_item_hidden(SidebarTopNavItem::Workflows, true)
        );
        custom.right_rail.style = RightWorkbenchStyle::UnifiedPanel;
        custom.right_rail.split_policy = RightPanelSplitPolicy::SingleColumn;
        custom.right_rail.unified_pin_file_tree = true;
        custom.workbench.bottom_terminal_span = BottomTerminalSpan::ConversationOnly;
        custom.workbench.topbar_show_history_buttons = false;

        let json = serde_json::to_string(&custom).unwrap();
        let mut loaded: DesktopUiStateV1 = serde_json::from_str(&json).unwrap();
        loaded.normalize().unwrap();

        assert_eq!(
            loaded.appearance.surface_style,
            WorkspaceSurfaceStyle::Tiled
        );
        assert_eq!(
            loaded.sidebar.layout_style,
            SidebarLayoutStyle::ActivityRail
        );
        assert!(!loaded.sidebar.hover_peek_enabled);
        assert!(loaded.sidebar.auto_collapse_on_stage_page);
        assert!(
            loaded
                .sidebar
                .is_top_nav_item_hidden(SidebarTopNavItem::RepoHub)
        );
        assert!(
            loaded
                .sidebar
                .is_top_nav_item_hidden(SidebarTopNavItem::Workflows)
        );
        assert_eq!(loaded.right_rail.style, RightWorkbenchStyle::UnifiedPanel);
        assert_eq!(
            loaded.right_rail.split_policy,
            RightPanelSplitPolicy::SingleColumn
        );
        assert!(loaded.right_rail.unified_pin_file_tree);
        assert_eq!(
            loaded.workbench.bottom_terminal_span,
            BottomTerminalSpan::ConversationOnly
        );
        assert!(!loaded.workbench.topbar_show_history_buttons);

        assert!(loaded.sidebar.reset_top_nav_customization());
        assert!(loaded.sidebar.is_top_nav_default());
        assert!(!loaded.sidebar.repo_hub_sidebar_disabled);
    }
}
