//! The engine seam: what the runtime needs from a desktop-automation backend.
//!
//! The runtime never talks to a native automation API directly. It talks to
//! one **engine** through this trait, and the shipped engine is the signed
//! third-party driver the helper process wraps. Two properties of the seam are
//! load-bearing:
//!
//! * **The trait is Vibex's vocabulary, not the engine's.** Tool names, result
//!   shapes and delivery modes are defined here, so replacing the engine never
//!   changes what an Agent sees or what the approval cards say. The upstream
//!   driver's own tool surface is explicitly *not* passed through — it is not
//!   even stable between its own contract snapshot and its runtime registry.
//! * **Unknown tool facts stay unknown.** The engine reports
//!   [`EngineAppState::degraded`] and `degraded_reason` instead of an empty
//!   element list when it cannot read the tree, because "this window has no
//!   controls" and "the accessibility bridge is missing" demand opposite
//!   responses.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use vibex_core::{
    ComputerApplication, ComputerDeliveryMode, ComputerPermissionReport, ComputerPlatform,
    ComputerRect, ComputerScreenshot, ComputerUnverifiedReason,
};

use crate::error::{ComputerError, ComputerResult, codes};

/// Minimum verified `cua-driver` version floor required for full Bot Live
/// Co-Pilot features (persistent MCP session, `tree_format: "elements"`,
/// differential `since` reads, background drag, and agent cursor badges).
pub const MIN_LIVE_COPILOT_DRIVER_VERSION: (u64, u64, u64) = (0, 79, 3);

/// Latest verified `cua-driver` release pinned by Vibex.
///
/// Fresh installs default to this verified version, and Settings › Computer use
/// offers pinning and one-click rollback against it (matching managed Agent
/// version pins).
pub const PINNED_CUA_DRIVER_VERSION: &str = "0.84.0";

/// Probed capabilities of the underlying desktop-automation engine.
///
/// Populated conservatively from actual driver probes (`manifest`,
/// `list-tools`, and MCP `tools/list` input schemas) — never inferred blindly
/// from a filename or OS string.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineCapabilities {
    /// Parsed `major.minor.patch` driver version string when reported.
    pub driver_version: Option<String>,
    /// True when the client is using a persistent session transport instead of
    /// spawning a fresh subprocess per action.
    pub persistent_transport: bool,
    /// True when `get_window_state` accepts `tree_format: "elements"` (required
    /// on `cua-driver >= 0.35.0`, where compact Markdown is the default).
    pub tree_format: bool,
    /// True when `get_window_state` supports incremental `since` / `query`
    /// differential observations (`cua-driver >= 0.75.0`).
    pub diff_observation: bool,
    /// True when the engine exposes `drag` (including macOS background drag on
    /// `cua-driver >= 0.36.0`).
    pub drag: bool,
    /// True when the engine exposes region cropping via `zoom`.
    pub zoom_region: bool,
    /// True when the engine exposes synthetic agent cursor controls
    /// (`move_cursor`, `set_agent_cursor_enabled`).
    pub agent_cursor: bool,
    /// True when the engine supports session cursor badge toggles
    /// (`set_agent_cursor_badge`).
    pub agent_cursor_badge: bool,
    /// True when the engine exposes deterministic `verify_state`.
    pub verify_state: bool,
    /// True when the engine exposes batched `run_steps`.
    pub run_steps: bool,
    /// True when the driver reports native Wayland IPC support.
    pub wayland_native: bool,
}

impl EngineCapabilities {
    /// Returns `true` when the reported version satisfies
    /// [`MIN_LIVE_COPILOT_DRIVER_VERSION`] (`0.79.3+`).
    pub fn meets_live_copilot_floor(&self) -> bool {
        self.driver_version
            .as_deref()
            .and_then(parse_version_triple)
            .is_some_and(|version| version >= MIN_LIVE_COPILOT_DRIVER_VERSION)
    }
}

/// Parses a `major.minor.patch` prefix out of a driver version string such as
/// `"0.79.3"`, `"cua-driver 0.79.3"`, or `"0.79.3-beta.1"`.
pub fn parse_version_triple(raw: &str) -> Option<(u64, u64, u64)> {
    for token in raw.split_whitespace() {
        let trimmed = token.trim_start_matches('v');
        let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
        let mut parts = core.split('.');
        let (Some(major), Some(minor), Some(patch)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if let (Ok(major), Ok(minor), Ok(patch)) = (
            major.parse::<u64>(),
            minor.parse::<u64>(),
            patch.parse::<u64>(),
        ) {
            return Some((major, minor, patch));
        }
    }
    None
}

/// One element of a tree the engine returned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineElement {
    /// Engine-local index; the service turns it into a generation-scoped
    /// reference.
    pub index: usize,
    pub role: String,
    pub name: String,
    pub value: Option<String>,
    pub editable: bool,
    pub secure: bool,
    pub disabled: bool,
    pub bounds: Option<ComputerRect>,
}

/// A request for one application's accessibility state.
#[derive(Debug, Clone)]
pub struct EngineStateRequest {
    pub app_id: String,
    pub window_id: Option<String>,
    pub max_elements: usize,
    /// Include every element, not just the addressable ones.
    pub extended: bool,
    /// Ask for pixels as well. The engine may refuse on a platform where
    /// capture is not permitted.
    pub screenshot: bool,
}

/// One application's accessibility state.
#[derive(Debug, Clone)]
pub struct EngineAppState {
    pub app: ComputerApplication,
    pub window_id: Option<String>,
    pub window_title: Option<String>,
    /// Digest of the tree, used to detect that references went stale.
    pub tree_digest: String,
    pub elements: Vec<EngineElement>,
    pub truncated: bool,
    pub degraded: bool,
    pub degraded_reason: Option<String>,
    pub screenshot: Option<ComputerScreenshot>,
    /// The window rectangle in desktop coordinates, for the self-target guard.
    pub window_bounds: Option<ComputerRect>,
}

/// One drag request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineDrag {
    pub app_id: String,
    pub window_id: Option<String>,
    /// Start coordinates in desktop space.
    pub from: (f64, f64),
    /// End coordinates in desktop space.
    pub to: (f64, f64),
    /// `left`, `right`, or `middle`.
    pub button: String,
    pub duration_ms: Option<u32>,
    pub steps: Option<u32>,
    pub modifiers: Vec<String>,
    pub delivery: EngineDelivery,
}

/// One cropped region capture request (`zoom`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineZoomRequest {
    pub app_id: String,
    pub window_id: Option<String>,
    /// Region rectangle in screenshot pixels of the target window.
    pub region: ComputerRect,
}

/// Incremental / filtered accessibility observation request (`query` / `since`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineDiffRequest {
    pub app_id: String,
    pub window_id: Option<String>,
    pub max_elements: usize,
    pub screenshot: bool,
    /// Optional case-insensitive filter (`a|b`) matching element labels/roles.
    pub query: Option<String>,
    /// Previous `snapshot_id` or `"latest"` for incremental diff reads.
    pub since: Option<String>,
}

/// Result of an incremental / filtered observation.
#[derive(Debug, Clone)]
pub struct EngineDiffObservation {
    pub state: EngineAppState,
    pub snapshot_id: Option<String>,
    pub ui_tree_revision: Option<u64>,
    pub since_status: Option<String>,
    pub changed: bool,
    pub diff_markdown: Option<String>,
}

/// Result of resolving what application, window, and accessibility element sit
/// under a desktop pointer coordinate (used for deictic human-Bot pointing).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineCursorHit {
    pub point: (f64, f64),
    pub app: Option<ComputerApplication>,
    pub window_id: Option<String>,
    pub window_title: Option<String>,
    pub element: Option<EngineElement>,
    /// True when the hit target was a credential application or secure field
    /// and its label/value were stripped.
    pub redacted: bool,
}

/// Controls for the engine's synthetic agent cursor overlay (moves without
/// touching the human user's physical pointer).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EngineAgentCursorCommand {
    SetEnabled {
        enabled: bool,
    },
    SetBadge {
        show_label: bool,
    },
    Move {
        app_id: Option<String>,
        window_id: Option<String>,
        point: (f64, f64),
    },
    SetMotion {
        style: Option<String>,
        timing: Option<String>,
    },
}

/// Element selector for deterministic [`EngineVerifyRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineVerifyElementSelector {
    pub role: Option<String>,
    pub label_contains: Option<String>,
}

/// Expected element condition inside [`EngineVerifyPredicate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineVerifyElementExpectation {
    pub selector: EngineVerifyElementSelector,
    pub exists: Option<bool>,
    pub enabled: Option<bool>,
    pub selected: Option<bool>,
    pub value_equals: Option<String>,
}

/// Expected window condition inside [`EngineVerifyPredicate`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineVerifyWindowExpectation {
    pub exists: Option<bool>,
    pub bounds: Option<ComputerRect>,
    pub tolerance_px: Option<f64>,
}

/// One predicate evaluated by [`ComputerEngine::verify_state`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineVerifyPredicate {
    pub element: Option<EngineVerifyElementExpectation>,
    pub window: Option<EngineVerifyWindowExpectation>,
}

/// Deterministic post-action verification request (`verify_state`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineVerifyRequest {
    pub app_id: String,
    pub window_id: Option<String>,
    pub expect: Vec<EngineVerifyPredicate>,
    pub timeout_ms: Option<u32>,
    pub stable_samples: Option<u32>,
    pub include_screenshot: bool,
}

/// Conservative outcome of [`ComputerEngine::verify_state`].
///
/// `Unknown` never implies success.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineVerifyOutcome {
    Satisfied,
    Unsatisfied,
    Unknown,
}

/// Result returned by [`ComputerEngine::verify_state`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineVerifyResult {
    pub outcome: EngineVerifyOutcome,
    pub detail: Option<String>,
    pub screenshot: Option<ComputerScreenshot>,
}

/// Where an input action should be delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineDelivery {
    Background,
    Foreground,
}

impl EngineDelivery {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Foreground => "foreground",
        }
    }

    pub fn from_mode(mode: ComputerDeliveryMode) -> Self {
        match mode {
            ComputerDeliveryMode::Background => Self::Background,
            ComputerDeliveryMode::Foreground => Self::Foreground,
        }
    }
}

/// One click request.
#[derive(Debug, Clone)]
pub struct EngineClick {
    pub app_id: String,
    pub window_id: Option<String>,
    /// Element index when the caller had a fresh reference.
    pub element_index: Option<usize>,
    /// Desktop coordinates when the caller clicked a point.
    pub point: Option<(f64, f64)>,
    /// `left` or `right`.
    pub button: String,
    pub click_count: u32,
    pub delivery: EngineDelivery,
}

/// One text request.
#[derive(Debug, Clone)]
pub struct EngineTypeText {
    pub app_id: String,
    pub window_id: Option<String>,
    /// The text to type. Never logged, never audited.
    pub text: String,
    pub delivery: EngineDelivery,
}

/// One semantic value write.
#[derive(Debug, Clone)]
pub struct EngineSetValue {
    pub app_id: String,
    pub window_id: Option<String>,
    pub element_index: usize,
    /// The value to write. Never logged, never audited.
    pub value: String,
    pub delivery: EngineDelivery,
}

/// One key press.
#[derive(Debug, Clone)]
pub struct EnginePressKey {
    pub app_id: String,
    pub window_id: Option<String>,
    pub key: String,
    pub modifiers: Vec<String>,
    pub delivery: EngineDelivery,
}

/// One scroll request.
#[derive(Debug, Clone)]
pub struct EngineScroll {
    pub app_id: String,
    pub window_id: Option<String>,
    pub element_index: Option<usize>,
    pub point: Option<(f64, f64)>,
    pub delta_x: f64,
    pub delta_y: f64,
    pub delivery: EngineDelivery,
}

/// What the engine says happened.
#[derive(Debug, Clone)]
pub struct EngineActionResult {
    /// The engine asserted the effect (an accessibility action with a
    /// post-check, or a state comparison the engine performed itself).
    pub asserted: bool,
    /// Why the effect is unproven when it is not asserted. `None` with
    /// `asserted == false` means the engine sent no metadata at all, which the
    /// class contract maps to
    /// [`ComputerUnverifiedReason::MissingMetadata`].
    pub unverified_reason: Option<ComputerUnverifiedReason>,
    /// A short engine-supplied detail, safe to show in the ledger.
    pub detail: Option<String>,
    /// Where the pointer ended up, when the engine knows.
    pub cursor: Option<(f64, f64)>,
    /// The tree digest after the action, when the engine re-read the tree.
    pub tree_digest_after: Option<String>,
}

impl EngineActionResult {
    pub fn asserted() -> Self {
        Self {
            asserted: true,
            unverified_reason: None,
            detail: None,
            cursor: None,
            tree_digest_after: None,
        }
    }

    pub fn unverified(reason: ComputerUnverifiedReason) -> Self {
        Self {
            asserted: false,
            unverified_reason: Some(reason),
            detail: None,
            cursor: None,
            tree_digest_after: None,
        }
    }
}

/// What the engine reports about itself and this machine.
#[derive(Debug, Clone)]
pub struct EngineProbe {
    /// The engine's own name and version.
    pub engine: Option<String>,
    pub platform: ComputerPlatform,
    pub permissions: ComputerPermissionReport,
    /// The engine's tool-surface fingerprint, pinned next to the engine version
    /// so an upgrade that changes the surface is visible.
    pub tool_surface: Option<String>,
    /// Per-capability degradations, passed through rather than flattened.
    pub degraded: Vec<String>,
    /// Reasons the engine is unusable here, in the runtime's vocabulary.
    pub unavailable_reason: Option<vibex_core::ComputerUnavailableReason>,
    pub detail: Option<String>,
}

/// The desktop-automation backend.
///
/// Every method is fallible and every failure carries a code. Implementations
/// must not translate a missing capability into an empty successful result:
/// that is the silent failure this whole module exists to prevent.
#[async_trait]
pub trait ComputerEngine: Send + Sync + 'static {
    /// Reports the engine's readiness. Must be read-only: probing never
    /// installs, never prompts and never starts an application.
    async fn probe(&self) -> ComputerResult<EngineProbe>;

    async fn list_apps(&self) -> ComputerResult<Vec<ComputerApplication>>;

    async fn get_app_state(&self, request: EngineStateRequest) -> ComputerResult<EngineAppState>;

    async fn click(&self, request: EngineClick) -> ComputerResult<EngineActionResult>;

    async fn type_text(&self, request: EngineTypeText) -> ComputerResult<EngineActionResult>;

    async fn set_value(&self, request: EngineSetValue) -> ComputerResult<EngineActionResult>;

    async fn press_key(&self, request: EnginePressKey) -> ComputerResult<EngineActionResult>;

    async fn scroll(&self, request: EngineScroll) -> ComputerResult<EngineActionResult>;

    /// Captures one window or the desktop without touching the tree.
    async fn screenshot(
        &self,
        app_id: Option<&str>,
        window_id: Option<&str>,
    ) -> ComputerResult<Option<ComputerScreenshot>>;

    /// Releases every mouse button and key the engine may be holding.
    ///
    /// This is the emergency-stop primitive: a key left down makes the whole
    /// machine unusable for its owner, which is the most severe secondary
    /// failure this feature can cause.
    async fn release_all_keys(&self) -> ComputerResult<()>;

    /// How long ago the human last produced input, when the engine can tell.
    async fn user_activity_age_ms(&self) -> ComputerResult<Option<i64>>;

    /// Starts an application. Used by the CLI and the panel; the policy for it
    /// lives in the service, not here.
    async fn launch_app(&self, app_id: &str) -> ComputerResult<ComputerApplication>;

    /// Terminates an application.
    async fn kill_app(&self, app_id: &str) -> ComputerResult<()>;

    /// Gives back what the engine can rebuild on its next call, once the
    /// helper has had no work for a while.
    ///
    /// Answers whether anything was released. An engine holding nothing worth
    /// releasing keeps this default; the next call must work either way.
    async fn release_idle_resources(&self) -> ComputerResult<bool> {
        Ok(false)
    }

    /// Reports conservative engine capabilities probed from the active driver.
    async fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities::default()
    }

    /// Press-drag-release gesture from one coordinate to another.
    async fn drag(&self, _request: EngineDrag) -> ComputerResult<EngineActionResult> {
        Err(ComputerError::capability(
            codes::DRIVER_REFUSED,
            "this desktop engine does not support drag gestures",
        ))
    }

    /// Captures a cropped high-resolution screenshot of a window region (`zoom`).
    async fn zoom_region(
        &self,
        _request: EngineZoomRequest,
    ) -> ComputerResult<Option<ComputerScreenshot>> {
        Err(ComputerError::capability(
            codes::DRIVER_REFUSED,
            "this desktop engine does not support region zoom captures",
        ))
    }

    /// Performs a filtered or incremental (`query` / `since`) accessibility
    /// observation, falling back cleanly to a full state read when the backend
    /// does not support diff parameters.
    async fn observe_diff(
        &self,
        request: EngineDiffRequest,
    ) -> ComputerResult<EngineDiffObservation> {
        let state = self
            .get_app_state(EngineStateRequest {
                app_id: request.app_id,
                window_id: request.window_id,
                max_elements: request.max_elements,
                extended: false,
                screenshot: request.screenshot,
            })
            .await?;
        Ok(EngineDiffObservation {
            state,
            snapshot_id: None,
            ui_tree_revision: None,
            since_status: None,
            changed: true,
            diff_markdown: None,
        })
    }

    /// Returns the human pointer's current logical desktop coordinates when
    /// available.
    async fn cursor_position(&self) -> ComputerResult<Option<(f64, f64)>> {
        Ok(None)
    }

    /// Resolves the canonical application, window, and accessibility element
    /// under a desktop coordinate, redacting credential applications and secure
    /// fields.
    async fn ax_hit_test(&self, point: (f64, f64)) -> ComputerResult<EngineCursorHit> {
        Ok(EngineCursorHit {
            point,
            app: None,
            window_id: None,
            window_title: None,
            element: None,
            redacted: false,
        })
    }

    /// Controls the engine's synthetic agent cursor without moving the user's
    /// physical pointer.
    async fn set_agent_cursor(&self, _command: EngineAgentCursorCommand) -> ComputerResult<()> {
        Err(ComputerError::capability(
            codes::DRIVER_REFUSED,
            "this desktop engine does not support synthetic agent cursor controls",
        ))
    }

    /// Deterministically evaluates bounded predicates against one window.
    async fn verify_state(
        &self,
        _request: EngineVerifyRequest,
    ) -> ComputerResult<EngineVerifyResult> {
        Err(ComputerError::capability(
            codes::DRIVER_REFUSED,
            "this desktop engine does not support deterministic state verification",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_modes_map_onto_engine_delivery() {
        assert_eq!(
            EngineDelivery::from_mode(ComputerDeliveryMode::Background),
            EngineDelivery::Background
        );
        assert_eq!(
            EngineDelivery::from_mode(ComputerDeliveryMode::Foreground),
            EngineDelivery::Foreground
        );
        assert_eq!(EngineDelivery::Foreground.as_str(), "foreground");
    }

    #[test]
    fn an_action_result_without_metadata_is_not_asserted() {
        let result = EngineActionResult {
            asserted: false,
            unverified_reason: None,
            detail: None,
            cursor: None,
            tree_digest_after: None,
        };
        assert!(!result.asserted);
        assert!(result.unverified_reason.is_none());
        assert!(EngineActionResult::asserted().asserted);
    }
}
