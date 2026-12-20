//! Session-scoped ACP configuration contracts (plan §9/§10.2).
//!
//! This module deliberately contains no process or attachment side effects.
//! It normalizes option identity, chooses an operation candidate from already
//! negotiated evidence, and builds a provider-neutral model catalog.  The
//! runtime owns the actual wire request and fence/CAS sequencing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vibex_core::{
    AgentAuthContext, AgentAuthContextStatus, AgentAuthModelCatalogSnapshot,
    AgentAuthModelCatalogStatus, AgentConfigStatus, AgentId, AgentReasoningEffort,
    AgentRuntimeStatus, AgentSnapshotEntry, ProviderKind, ProviderModelReasoningEfforts,
    ProviderProfileId, ProviderProfileStatus, ProviderProfileSummary, ProviderSessionConfigOption,
    ProviderSessionConfigOptionKind, ProviderSessionConfigValue, RuntimeAgentSummary,
    RuntimeAuthSource, RuntimeAuthSourceAction, RuntimeAuthSourceAvailability,
    RuntimeAuthSourceKind, RuntimeAuthSourceSummary, RuntimeModelSelection,
    RuntimeOptionAvailability, SessionConfigValue, SessionRuntimeFeature,
    SessionRuntimeFeatureKind, SessionRuntimeOption, SessionRuntimeOptionCatalog,
    SessionRuntimeSelection,
};

use crate::protocol::{AcpOperation, AcpOperationStability, AcpWireEncoding, CapabilitySource};
use crate::registry::{CapabilitySupport, fallback_session_modes};

pub const CANONICAL_MODEL: &str = "model";
pub const CANONICAL_REASONING_EFFORT: &str = "reasoning_effort";
pub const CANONICAL_APPROVAL_MODE: &str = "approval_mode";
pub const CANONICAL_SANDBOX_MODE: &str = "sandbox_mode";
const MAX_CANONICAL_KEY_LEN: usize = 80;
const MAX_MODEL_ID_LEN: usize = 160;
const MAX_EFFORT_VALUE_LEN: usize = 64;
const MAX_MODE_VALUE_LEN: usize = 160;
const MAX_CATALOG_LABEL_LEN: usize = 160;
const RUNTIME_OPTION_CATALOG_DOMAIN: &[u8] = b"vibex/runtime-option-catalog/v2";
const REASONING_EFFORT_MODE_VALUES: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

/// A normalized semantic option key.  Raw provider ids are never used as
/// authority without passing through this boundary.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CanonicalSessionConfigKey(String);

impl fmt::Debug for CanonicalSessionConfigKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("CanonicalSessionConfigKey")
            .field(&self.0)
            .finish()
    }
}

impl fmt::Display for CanonicalSessionConfigKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl CanonicalSessionConfigKey {
    pub fn parse(value: &str) -> Result<Self, String> {
        let normalized = normalize_identifier(value);
        if normalized.is_empty() {
            return Err("session config key must not be empty".to_string());
        }
        if normalized.len() > MAX_CANONICAL_KEY_LEN {
            return Err("session config key is too long".to_string());
        }
        Ok(Self(normalized))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_reserved(&self) -> bool {
        matches!(
            self.as_str(),
            CANONICAL_MODEL
                | CANONICAL_REASONING_EFFORT
                | CANONICAL_APPROVAL_MODE
                | CANONICAL_SANDBOX_MODE
        )
    }
}

/// Normalizes identifiers without guessing semantic meaning.  A semantic
/// alias still has to be explicitly registered by the adapter compatibility
/// descriptor for the active version boundary.
pub fn normalize_identifier(value: &str) -> String {
    let mut output = String::new();
    let mut separator = false;
    for character in value.trim().chars() {
        if character.is_ascii_alphanumeric() {
            if separator && !output.is_empty() {
                output.push('_');
            }
            output.push(character.to_ascii_lowercase());
            separator = false;
        } else if matches!(character, '_' | '-' | ' ' | '\t' | '.') {
            separator = true;
        }
    }
    output.trim_matches('_').to_string()
}

/// Resolves an Agent option id using explicit version-compatible aliases.  The
/// four canonical spellings are safe on their own; alternate spellings need a
/// Registry alias and collisions fail closed.
pub fn resolve_canonical_option_key(
    raw_id: &str,
    aliases: &BTreeMap<String, Vec<String>>,
) -> Result<CanonicalSessionConfigKey, CanonicalKeyError> {
    let normalized = normalize_identifier(raw_id);
    if normalized.is_empty() {
        return Err(CanonicalKeyError::Invalid(raw_id.to_string()));
    }
    let direct = CanonicalSessionConfigKey::parse(&normalized)
        .map_err(|_| CanonicalKeyError::Invalid(raw_id.to_string()))?;
    let mut matches = BTreeSet::new();
    // The four reserved spellings are authoritative.  An adapter alias that
    // also claims one of those spellings is a conflict, rather than a reason
    // to silently reinterpret the reserved field.
    if direct.is_reserved() {
        matches.insert(direct.clone());
    }
    // `effort` is the one reasoning-effort spelling shared by every ACP
    // dialect, and the probe/catalog read path
    // (`extract_probe_reasoning_efforts`) already treats it as reasoning
    // effort. The planner must agree even for catalog-only agents that ship no
    // Registry descriptor and therefore no alias, or the UI offers an effort
    // that can never be applied. An explicit alias claiming `effort` for
    // another key still collides and fails closed below. Other spellings
    // (`thinking_level`, `thought_level`) stay alias-gated because some
    // dialects advertise them as standalone option ids.
    const REASONING_EFFORT_OPTION_IDS: [&str; 1] = ["effort"];
    if REASONING_EFFORT_OPTION_IDS.contains(&normalized.as_str()) {
        matches.insert(
            CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT)
                .map_err(|_| CanonicalKeyError::Invalid(raw_id.to_string()))?,
        );
    }
    for (canonical, values) in aliases {
        let canonical = CanonicalSessionConfigKey::parse(canonical)
            .map_err(|_| CanonicalKeyError::Invalid(canonical.clone()))?;
        if normalize_identifier(canonical.as_str()) == normalized
            || values
                .iter()
                .any(|alias| normalize_identifier(alias) == normalized)
        {
            matches.insert(canonical);
        }
    }
    if matches.len() > 1 {
        return Err(CanonicalKeyError::Ambiguous(
            matches.into_iter().map(|key| key.0).collect(),
        ));
    }
    if let Some(key) = matches.into_iter().next() {
        return Ok(key);
    }
    Ok(direct)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanonicalKeyError {
    Invalid(String),
    Ambiguous(Vec<String>),
}

impl CanonicalKeyError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "acp_session_config_key_invalid",
            Self::Ambiguous(_) => "acp_session_config_key_ambiguous",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SessionConfigFieldKind {
    Model,
    Mode,
    ReasoningEffort,
    Generic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfigFieldRequest {
    pub key: CanonicalSessionConfigKey,
    pub kind: SessionConfigFieldKind,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfigOperationEvidence {
    pub support: CapabilitySupport,
    pub source: CapabilitySource,
    pub encoding: AcpWireEncoding,
    pub stability: AcpOperationStability,
    pub compatibility_identity: String,
    pub activation_generation: i64,
}

impl SessionConfigOperationEvidence {
    pub fn supported_for(&self, identity: &str, generation: i64) -> bool {
        self.support == CapabilitySupport::Supported
            && self.compatibility_identity == identity
            && self.activation_generation == generation
    }

    pub fn unsupported_for(&self, identity: &str, generation: i64) -> bool {
        self.support == CapabilitySupport::Unsupported
            && self.compatibility_identity == identity
            && self.activation_generation == generation
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfigExtension {
    pub id: String,
    pub operation: AcpOperation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionConfigPlan {
    Live {
        operation: AcpOperation,
        encoding: AcpWireEncoding,
        source: CapabilitySource,
        option_id: Option<String>,
    },
    Extension {
        id: String,
        operation: AcpOperation,
    },
    RestartAndResume,
    Unavailable,
}

impl SessionConfigPlan {
    pub fn operation(&self) -> Option<&AcpOperation> {
        match self {
            Self::Live { operation, .. } | Self::Extension { operation, .. } => Some(operation),
            Self::RestartAndResume | Self::Unavailable => None,
        }
    }

    pub fn encoding_name(&self) -> Option<&'static str> {
        match self {
            Self::Live { encoding, .. } => Some(match encoding {
                AcpWireEncoding::Typed => "typed",
                AcpWireEncoding::VersionedRaw => "versioned_raw",
                AcpWireEncoding::ExtensionCodec => "extension",
            }),
            Self::Extension { .. } => Some("extension"),
            Self::RestartAndResume | Self::Unavailable => None,
        }
    }
}

/// Session discovery data consumed by the operation planner.  It intentionally
/// has no process/attachment ownership and can be reconstructed per generation.
#[derive(Clone)]
pub struct SessionConfigPlanner {
    compatibility_identity: String,
    activation_generation: i64,
    aliases: BTreeMap<String, Vec<String>>,
    operations: BTreeMap<AcpOperation, SessionConfigOperationEvidence>,
    operation_fallbacks: BTreeMap<AcpOperation, Vec<SessionConfigOperationEvidence>>,
    options: Vec<ProviderSessionConfigOption>,
    reasoning_effort_mode_bridge: bool,
    antigravity_reasoning_model_bridge: bool,
    antigravity_yolo_startup_mode_bridge: bool,
    antigravity_startup_yolo_active: bool,
    extensions: BTreeMap<String, SessionConfigExtension>,
    startup_projections: BTreeSet<String>,
}

impl fmt::Debug for SessionConfigPlanner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionConfigPlanner")
            .field("compatibility_identity", &self.compatibility_identity)
            .field("activation_generation", &self.activation_generation)
            .field("operation_count", &self.operations.len())
            .field("option_count", &self.options.len())
            .field("extension_count", &self.extensions.len())
            .finish()
    }
}

impl SessionConfigPlanner {
    pub fn new(
        compatibility_identity: impl Into<String>,
        activation_generation: i64,
        aliases: BTreeMap<String, Vec<String>>,
        operations: BTreeMap<AcpOperation, SessionConfigOperationEvidence>,
        options: Vec<ProviderSessionConfigOption>,
    ) -> Self {
        Self {
            compatibility_identity: compatibility_identity.into(),
            activation_generation,
            aliases,
            operations,
            operation_fallbacks: BTreeMap::new(),
            options,
            reasoning_effort_mode_bridge: false,
            antigravity_reasoning_model_bridge: false,
            antigravity_yolo_startup_mode_bridge: false,
            antigravity_startup_yolo_active: false,
            extensions: BTreeMap::new(),
            startup_projections: BTreeSet::new(),
        }
    }

    pub fn with_extension(
        mut self,
        key: impl Into<String>,
        extension: SessionConfigExtension,
    ) -> Self {
        self.extensions
            .insert(normalize_identifier(&key.into()), extension);
        self
    }

    pub fn with_startup_projection(mut self, key: impl Into<String>) -> Self {
        self.startup_projections
            .insert(normalize_identifier(&key.into()));
        self
    }

    /// Replaces the complete option set advertised for the current session.
    /// ACP `ConfigOptionUpdate` notifications carry a full snapshot, so the
    /// planner must not retain options that the Agent has withdrawn.
    pub fn with_options(&self, options: Vec<ProviderSessionConfigOption>) -> Self {
        let mut next = self.clone();
        next.options = options;
        next.add_reasoning_effort_mode_operation();
        next
    }

    /// Whether this Agent can express reasoning depth at all.
    ///
    /// A selection can carry a reasoning effort long before it reaches an Agent
    /// that has no such dimension — the composer keeps one value per Agent, and
    /// a switch can inherit one from a sibling. Asking an Agent without the
    /// dimension for a level is not a capability failure the user can fix: the
    /// control does not exist, so the field is dropped instead of failing the
    /// switch.
    pub fn advertises_reasoning_effort(&self) -> bool {
        if self.antigravity_reasoning_model_bridge || self.reasoning_effort_mode_bridge {
            return true;
        }
        let Ok(key) = CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT) else {
            return false;
        };
        self.option_for_key(&key).ok().flatten().is_some()
    }

    /// Enables the provider-specific bridge used by Grok's xAI session
    /// metadata, where each reasoning level is a separate `mode` option.
    pub fn with_reasoning_effort_mode_bridge(mut self) -> Self {
        self.reasoning_effort_mode_bridge = true;
        self.add_reasoning_effort_mode_operation();
        self
    }

    /// Enables Antigravity's synthetic reasoning control. Antigravity exposes
    /// thinking depth as a suffix on its model option rather than as a
    /// separate ACP config option.
    pub fn with_antigravity_reasoning_model_bridge(mut self) -> Self {
        self.antigravity_reasoning_model_bridge = true;
        self
    }

    /// Enables Antigravity 1.5.x's process-scoped YOLO bridge. The unified CLI
    /// ACP server (`antigravity acp` / `agy acp`) rejects `session/set_mode("yolo")`
    /// and instead requires `--dangerously-skip-permissions` at process spawn,
    /// so toggling `yolo` on or off must restart and resume the session.
    pub fn with_antigravity_yolo_startup_mode_bridge(mut self, startup_yolo_active: bool) -> Self {
        self.antigravity_yolo_startup_mode_bridge = true;
        self.antigravity_startup_yolo_active = startup_yolo_active;
        self
    }

    fn add_reasoning_effort_mode_operation(&mut self) {
        if !self.reasoning_effort_mode_bridge {
            return;
        }
        add_reasoning_effort_mode_operation(
            &mut self.operations,
            &self.compatibility_identity,
            self.activation_generation,
            &self.options,
        );
    }

    /// Grok exposes reasoning levels as individual xAI `mode` options rather
    /// than as one selectable `reasoning_effort` option. Those values still
    /// use ACP's typed `session/set_mode` request on the wire.
    pub fn reasoning_effort_value_is_advertised(&self, value: &str) -> bool {
        if self.antigravity_reasoning_model_bridge
            && matches!(
                value,
                "minimal" | "low" | "medium" | "high" | "xhigh" | "extra_high"
            )
        {
            return true;
        }
        if self.reasoning_effort_mode_bridge
            && reasoning_effort_mode_value_is_advertised(&self.options, value)
        {
            return true;
        }
        let Ok(key) = CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT) else {
            return false;
        };
        self.option_for_key(&key)
            .ok()
            .flatten()
            .is_some_and(|option| match option.kind {
                ProviderSessionConfigOptionKind::Boolean => matches!(value, "true" | "false"),
                ProviderSessionConfigOptionKind::Select => {
                    option.values.is_empty() || option.values.iter().any(|item| item.value == value)
                }
                ProviderSessionConfigOptionKind::String => {
                    !value.trim().is_empty() && value.len() <= 256
                }
            })
    }

    /// Adds a lower-priority encoding for an operation.  This is useful when a
    /// negotiated typed candidate has an explicitly versioned raw fallback;
    /// the map's primary entry remains the preferred candidate.
    pub fn with_operation_fallback(
        mut self,
        operation: AcpOperation,
        evidence: SessionConfigOperationEvidence,
    ) -> Self {
        self.operation_fallbacks
            .entry(operation)
            .or_default()
            .push(evidence);
        self
    }

    pub fn option_key(
        &self,
        option_id: &str,
    ) -> Result<CanonicalSessionConfigKey, CanonicalKeyError> {
        resolve_canonical_option_key(option_id, &self.aliases)
    }

    /// Resolves a complete advertised option. A registered semantic category
    /// may identify a future option id, while two conflicting semantic claims
    /// fail closed instead of silently preferring either field.
    pub fn option_key_for_option(
        &self,
        option: &ProviderSessionConfigOption,
    ) -> Result<CanonicalSessionConfigKey, CanonicalKeyError> {
        let id_key = self.option_key(&option.id)?;
        let Some(category) = option.category.as_deref() else {
            return Ok(id_key);
        };
        // A depth category names the reasoning dimension itself and does not
        // group unrelated controls the way `model` does. Kimi Code is the case
        // that forced this: it publishes `thinking` (`off`/`on`) in the
        // `thought_level` category and ships no Registry alias, so the planner
        // read the dimension as generic while the probe — which already treats
        // that category as reasoning effort — advertised `off`/`on` to the
        // composer. A level the catalogue offered could then never be applied:
        // the apply loop dropped the field, the durable selection kept it, and
        // every dispatch failed with
        // `message_submission_runtime_binding_mismatch`. A Boolean toggle
        // cannot carry a level, so it stays generic.
        let category_is_depth = option.kind != ProviderSessionConfigOptionKind::Boolean
            && matches!(
                normalize_identifier(category).as_str(),
                "thought_level" | "thinking_level" | "reasoning"
            );
        let category_key = if category_is_depth {
            CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT)
                .map_err(|_| CanonicalKeyError::Invalid(category.to_string()))?
        } else {
            self.option_key(category)?
        };
        let id_is_semantic = self.is_registered_semantic_key(&id_key);
        let category_is_semantic =
            category_is_depth || self.is_registered_semantic_key(&category_key);
        if id_is_semantic && category_is_semantic && id_key != category_key {
            return Err(CanonicalKeyError::Ambiguous(
                BTreeSet::from([id_key, category_key])
                    .into_iter()
                    .map(|key| key.to_string())
                    .collect(),
            ));
        }
        if category_is_semantic {
            // ACP categories may group several controls rather than identify
            // one control. Cline, for example, advertises both `provider` and
            // `model` in the `model` category. Prefer the explicitly named
            // semantic option and use the category only as a compatibility
            // fallback when no option id claims that semantic key.
            if !id_is_semantic && self.has_explicit_option_for_key(&category_key)? {
                return Ok(id_key);
            }
            return Ok(category_key);
        }
        Ok(id_key)
    }

    fn has_explicit_option_for_key(
        &self,
        key: &CanonicalSessionConfigKey,
    ) -> Result<bool, CanonicalKeyError> {
        for option in &self.options {
            let option_key = self.option_key(&option.id)?;
            if self.is_registered_semantic_key(&option_key) && option_key == *key {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn is_registered_semantic_key(&self, key: &CanonicalSessionConfigKey) -> bool {
        key.is_reserved()
            || key.as_str() == "mode"
            || self
                .aliases
                .keys()
                .any(|canonical| normalize_identifier(canonical) == key.as_str())
    }

    pub fn option_for_key(
        &self,
        key: &CanonicalSessionConfigKey,
    ) -> Result<Option<&ProviderSessionConfigOption>, CanonicalKeyError> {
        let mut found = None;
        for option in &self.options {
            if self.option_key_for_option(option)? == *key {
                if found.is_some() {
                    return Err(CanonicalKeyError::Ambiguous(vec![key.to_string()]));
                }
                found = Some(option);
            }
        }
        Ok(found)
    }

    pub fn plan(
        &self,
        field: &SessionConfigFieldRequest,
    ) -> Result<SessionConfigPlan, CanonicalKeyError> {
        let config_option = self.option_for_key(&field.key)?;
        let config_evidence = self
            .supported_operation_candidates(&AcpOperation::SessionSetConfigOption)
            .into_iter()
            .next();

        let plan = match field.kind {
            SessionConfigFieldKind::Model => {
                self.plan_model(&field.key, config_option, config_evidence)
            }
            SessionConfigFieldKind::Mode => self.plan_mode(&field.key, &field.value),
            SessionConfigFieldKind::ReasoningEffort
                if self.antigravity_reasoning_model_bridge
                    && matches!(
                        field.value.as_str(),
                        "minimal" | "low" | "medium" | "high" | "xhigh" | "extra_high"
                    ) =>
            {
                config_evidence
                    .map(|evidence| SessionConfigPlan::Live {
                        operation: AcpOperation::SessionSetConfigOption,
                        encoding: evidence.encoding,
                        source: evidence.source,
                        option_id: Some("model".to_string()),
                    })
                    .unwrap_or_else(|| self.restart_or_unavailable(&field.key))
            }
            SessionConfigFieldKind::ReasoningEffort
                if self.reasoning_effort_mode_bridge
                    && reasoning_effort_mode_value_is_advertised(&self.options, &field.value) =>
            {
                self.plan_reasoning_effort_via_mode()
            }
            SessionConfigFieldKind::ReasoningEffort | SessionConfigFieldKind::Generic => {
                config_evidence
                    .filter(|_| config_option.is_some())
                    .map(|evidence| SessionConfigPlan::Live {
                        operation: AcpOperation::SessionSetConfigOption,
                        encoding: evidence.encoding,
                        source: evidence.source,
                        option_id: config_option.map(|option| option.id.clone()),
                    })
                    .or_else(|| self.extension_for(&field.key))
                    .unwrap_or_else(|| self.restart_or_unavailable(&field.key))
            }
        };
        Ok(plan)
    }

    /// Re-plan after an observed method-not-found/unsupported response.  The
    /// negative is scoped to this planner's exact identity and generation;
    /// static registry evidence is therefore unable to re-enable the same
    /// operation during the current attachment.
    pub fn plan_after_capability_negative(
        &self,
        field: &SessionConfigFieldRequest,
    ) -> Result<SessionConfigPlan, CanonicalKeyError> {
        let operation = match field.kind {
            SessionConfigFieldKind::Model => Some(AcpOperation::SessionSetModel),
            SessionConfigFieldKind::Mode => Some(AcpOperation::SessionSetMode),
            SessionConfigFieldKind::ReasoningEffort
                if self.reasoning_effort_mode_bridge
                    && reasoning_effort_mode_value_is_advertised(&self.options, &field.value) =>
            {
                Some(AcpOperation::SessionSetMode)
            }
            SessionConfigFieldKind::ReasoningEffort | SessionConfigFieldKind::Generic => {
                Some(AcpOperation::SessionSetConfigOption)
            }
        };
        let next = operation
            .as_ref()
            .map(|operation| self.with_capability_negative(operation))
            .unwrap_or_else(|| self.clone());
        next.plan(field)
    }

    pub fn with_capability_negative(&self, operation: &AcpOperation) -> Self {
        let mut next = self.clone();
        if let Some(evidence) = next.operations.get_mut(operation) {
            evidence.support = CapabilitySupport::Unsupported;
            evidence.source = CapabilitySource::ObservedRuntime;
        }
        next.extensions
            .retain(|_, extension| &extension.operation != operation);
        next
    }

    fn plan_model(
        &self,
        key: &CanonicalSessionConfigKey,
        config_option: Option<&ProviderSessionConfigOption>,
        config_evidence: Option<&SessionConfigOperationEvidence>,
    ) -> SessionConfigPlan {
        // A startup projection is stronger than a live operation: the selected
        // Provider/model participates in process identity and must be applied
        // before session creation. Do not fall through to an Agent's
        // catalogue-gated live mutation merely because that method exists.
        if self.startup_projections.contains(key.as_str()) {
            return SessionConfigPlan::RestartAndResume;
        }
        for evidence in self.supported_operation_candidates(&AcpOperation::SessionSetModel) {
            if matches!(
                evidence.encoding,
                AcpWireEncoding::Typed | AcpWireEncoding::VersionedRaw
            ) {
                return SessionConfigPlan::Live {
                    operation: AcpOperation::SessionSetModel,
                    encoding: evidence.encoding,
                    source: evidence.source,
                    option_id: None,
                };
            }
        }
        config_evidence
            .filter(|_| config_option.is_some())
            .map(|evidence| SessionConfigPlan::Live {
                operation: AcpOperation::SessionSetConfigOption,
                encoding: evidence.encoding,
                source: evidence.source,
                option_id: config_option.map(|option| option.id.clone()),
            })
            .or_else(|| self.extension_for(key))
            .unwrap_or_else(|| self.restart_or_unavailable(key))
    }

    fn plan_mode(&self, key: &CanonicalSessionConfigKey, value: &str) -> SessionConfigPlan {
        if self.antigravity_yolo_startup_mode_bridge {
            let requesting_yolo = value == crate::antigravity::ANTIGRAVITY_YOLO_MODE_ID;
            if requesting_yolo != self.antigravity_startup_yolo_active {
                return SessionConfigPlan::RestartAndResume;
            }
        }
        for evidence in self.supported_operation_candidates(&AcpOperation::SessionSetMode) {
            if matches!(
                evidence.encoding,
                AcpWireEncoding::Typed | AcpWireEncoding::VersionedRaw
            ) {
                return SessionConfigPlan::Live {
                    operation: AcpOperation::SessionSetMode,
                    encoding: evidence.encoding,
                    source: evidence.source,
                    option_id: None,
                };
            }
        }
        self.extension_for(key)
            .unwrap_or_else(|| self.restart_or_unavailable(key))
    }

    fn plan_reasoning_effort_via_mode(&self) -> SessionConfigPlan {
        self.supported_operation_candidates(&AcpOperation::SessionSetMode)
            .into_iter()
            .find(|evidence| {
                matches!(
                    evidence.encoding,
                    AcpWireEncoding::Typed | AcpWireEncoding::VersionedRaw
                )
            })
            .map(|evidence| SessionConfigPlan::Live {
                operation: AcpOperation::SessionSetMode,
                encoding: evidence.encoding,
                source: evidence.source,
                option_id: None,
            })
            .unwrap_or(SessionConfigPlan::Unavailable)
    }

    fn extension_for(&self, key: &CanonicalSessionConfigKey) -> Option<SessionConfigPlan> {
        self.extensions
            .get(key.as_str())
            .map(|extension| SessionConfigPlan::Extension {
                id: extension.id.clone(),
                operation: extension.operation.clone(),
            })
    }

    fn restart_or_unavailable(&self, key: &CanonicalSessionConfigKey) -> SessionConfigPlan {
        if self.startup_projections.contains(key.as_str()) {
            SessionConfigPlan::RestartAndResume
        } else {
            SessionConfigPlan::Unavailable
        }
    }

    fn supported_operation_candidates(
        &self,
        operation: &AcpOperation,
    ) -> Vec<&SessionConfigOperationEvidence> {
        let mut candidates = Vec::new();
        if let Some(evidence) = self.operations.get(operation)
            && evidence.supported_for(&self.compatibility_identity, self.activation_generation)
        {
            candidates.push(evidence);
        }
        if let Some(fallbacks) = self.operation_fallbacks.get(operation) {
            let mut fallbacks = fallbacks
                .iter()
                .filter(|evidence| {
                    evidence.supported_for(&self.compatibility_identity, self.activation_generation)
                })
                .collect::<Vec<_>>();
            fallbacks.sort_by_key(|evidence| operation_candidate_rank(evidence));
            candidates.extend(fallbacks);
        }
        candidates.sort_by_key(|evidence| operation_candidate_rank(evidence));
        candidates
    }

    pub fn ordered_fields(
        fields: impl IntoIterator<Item = SessionConfigFieldRequest>,
    ) -> Vec<SessionConfigFieldRequest> {
        let mut fields = fields.into_iter().collect::<Vec<_>>();
        fields.sort_by(|left, right| {
            field_order(left.kind)
                .cmp(&field_order(right.kind))
                .then_with(|| left.key.cmp(&right.key))
        });
        fields
    }
}

fn reasoning_effort_mode_value_is_advertised(
    options: &[ProviderSessionConfigOption],
    value: &str,
) -> bool {
    let normalized = normalize_identifier(value);
    if !REASONING_EFFORT_MODE_VALUES.contains(&normalized.as_str()) {
        return false;
    }
    options.iter().any(|option| {
        normalize_identifier(option.category.as_deref().unwrap_or_default()) == "mode"
            && normalize_identifier(&option.id) == normalized
            && option.values.is_empty()
    }) && reasoning_effort_mode_option_set(options)
}

fn reasoning_effort_mode_option_set(options: &[ProviderSessionConfigOption]) -> bool {
    let mode_options = options
        .iter()
        .filter(|option| {
            normalize_identifier(option.category.as_deref().unwrap_or_default()) == "mode"
        })
        .collect::<Vec<_>>();
    mode_options.len() >= 2
        && mode_options.iter().all(|option| {
            option.values.is_empty()
                && REASONING_EFFORT_MODE_VALUES.contains(&normalize_identifier(&option.id).as_str())
        })
}

fn add_reasoning_effort_mode_operation(
    operations: &mut BTreeMap<AcpOperation, SessionConfigOperationEvidence>,
    compatibility_identity: &str,
    activation_generation: i64,
    options: &[ProviderSessionConfigOption],
) {
    if !reasoning_effort_mode_option_set(options) {
        return;
    }
    operations
        .entry(AcpOperation::SessionSetMode)
        .or_insert(SessionConfigOperationEvidence {
            support: CapabilitySupport::Supported,
            source: CapabilitySource::NegotiatedRuntime,
            encoding: AcpWireEncoding::Typed,
            stability: AcpOperationStability::CapabilityGated,
            compatibility_identity: compatibility_identity.to_string(),
            activation_generation,
        });
}

fn operation_candidate_rank(evidence: &SessionConfigOperationEvidence) -> (u8, u8) {
    let source = match evidence.source {
        CapabilitySource::NegotiatedRuntime => 0,
        CapabilitySource::ObservedRuntime => 1,
        CapabilitySource::VersionedRegistry => 2,
        CapabilitySource::DeclaredProfile => 3,
        CapabilitySource::FixedSchema => 4,
        CapabilitySource::ConservativeDefault => 5,
    };
    let encoding = match evidence.encoding {
        AcpWireEncoding::Typed => 0,
        AcpWireEncoding::VersionedRaw => 1,
        AcpWireEncoding::ExtensionCodec => 2,
    };
    (source, encoding)
}

fn field_order(kind: SessionConfigFieldKind) -> u8 {
    match kind {
        SessionConfigFieldKind::Model => 0,
        SessionConfigFieldKind::ReasoningEffort => 1,
        SessionConfigFieldKind::Mode => 2,
        SessionConfigFieldKind::Generic => 3,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionModelCatalogSource {
    Session,
    Probe,
    Profile,
    Extension,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModelCatalogEntry {
    pub model_id: String,
    pub reasoning_efforts: Vec<AgentReasoningEffort>,
    pub default_reasoning_effort: Option<String>,
    #[serde(default)]
    pub modes: Vec<ProviderSessionConfigValue>,
    #[serde(default)]
    pub options: Vec<ProviderSessionConfigOption>,
    #[serde(default)]
    pub runtime_options_complete: bool,
    pub source: SessionModelCatalogSource,
}

/// Capability evidence scoped to one Provider Profile. It contains only
/// product-safe values: callers keep adapter identity, raw payloads and native
/// ids outside the Runtime Option Catalog boundary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimeOptionCatalogProfileEvidence {
    pub models: Vec<SessionModelCatalogEntry>,
    pub modes: Vec<ProviderSessionConfigValue>,
    pub reasoning_efforts: Vec<AgentReasoningEffort>,
    pub options: Vec<ProviderSessionConfigOption>,
    pub temporarily_unavailable: bool,
}

/// Runtime option evidence owned by one Agent CLI. It intentionally contains
/// no Provider Profile or model identity; profiles only supply the model
/// choices that are rendered alongside this shared Agent capability set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimeOptionCatalogAgentEvidence {
    pub modes: Vec<ProviderSessionConfigValue>,
    pub reasoning_efforts: Vec<AgentReasoningEffort>,
    pub options: Vec<ProviderSessionConfigOption>,
    pub temporarily_unavailable: bool,
}

/// One member of a route, as the option catalog needs it.
///
/// A direct route names exactly one of these, and its option is built from the
/// same model-scoped evidence a plain configured model reads. Gateway groups do
/// not use this map: their option is built from the gateway Profile because the
/// Agent session is shared across every member.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeRouteMemberFacts {
    /// The Provider Profile that serves the member.
    pub provider_profile_id: ProviderProfileId,
    /// The upstream model id this member names.
    pub model_id: String,
    /// The reasoning levels the member declares for that model.
    ///
    /// This is the authored fallback when no probe has answered for the exact
    /// model yet. Probe evidence always outranks it.
    pub reasoning_efforts: Option<ProviderModelReasoningEfforts>,
}

/// What the catalog needs to know about a route.
///
/// A gateway Profile carries `group/<id>/<model>` entries, so the name a reader
/// picked and the number of sources behind it arrive beside the profile list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeRouteFacts {
    /// The route's display name, as its owner wrote it.
    pub display_name: String,
    /// The Agents this route is bound to. A route appears for the Agents that
    /// hold it and for no others.
    pub agent_ids: Vec<AgentId>,
    /// How many members can answer.
    pub member_count: usize,
    /// The models the route offers, in the order it lists them.
    ///
    /// A provider group's models are the intersection of its Providers'
    /// catalogues, so one entry here is one selectable model.
    pub models: Vec<String>,
    /// Whether the route reaches the gateway at all.
    pub via_gateway: bool,
    /// The route's kind, so the catalogue can name a group's models the way a
    /// request names them.
    pub kind: vibex_core::RouteKind,
    /// The launch Profile a direct route resolves to, per bound Agent.
    ///
    /// A direct route names one shared model Provider, but the ACP session
    /// still launches through the per-Agent Provider Profile the compatibility
    /// layer materialized. That row is what carries model-scoped evidence, so
    /// the option reads it by Agent. A gateway group has no per-Agent entry
    /// here: its option is built from the gateway Profile instead.
    pub direct_member_by_agent: BTreeMap<AgentId, RuntimeRouteMemberFacts>,
}

impl RuntimeRouteFacts {
    /// The model id a session selects for one of this route's models.
    ///
    /// A group publishes one model, and the model id carries it. A direct
    /// route never reaches the gateway, so it has no gateway id at all: the
    /// id it returns here only labels the option, and the launch path resolves
    /// it through the direct Provider instead.
    pub fn option_model_id(&self, route_id: &vibex_core::ModelRouteId, model: &str) -> String {
        format!(
            "{}{}/{}",
            vibex_core::ROUTE_GROUP_MODEL_PREFIX,
            route_id.as_str(),
            model
        )
    }
}

/// The three route lookups the option builder reads.
#[allow(clippy::type_complexity)]
fn route_fact_maps(
    routes: &BTreeMap<vibex_core::ModelRouteId, RuntimeRouteFacts>,
) -> (
    BTreeMap<String, String>,
    BTreeMap<String, usize>,
    BTreeMap<String, String>,
) {
    let labels = routes
        .iter()
        .map(|(id, facts)| (id.as_str().to_string(), facts.display_name.clone()))
        .collect::<BTreeMap<_, _>>();
    let counts = routes
        .iter()
        .map(|(id, facts)| (id.as_str().to_string(), facts.member_count))
        .collect::<BTreeMap<_, _>>();
    let models = routes
        .iter()
        .map(|(id, facts)| {
            let label = if facts.models.is_empty() {
                facts.display_name.clone()
            } else {
                facts.models.join(" \u{b7} ")
            };
            (id.as_str().to_string(), bounded_catalog_label(&label))
        })
        .collect::<BTreeMap<_, _>>();
    (labels, counts, models)
}

/// The route a `group/<id>/<model>` entry names.
///
/// Groups are the only gateway shape, so a model id either names one or is a
/// Provider model; there is no other gateway prefix to recognise.
fn route_model_ids(model_id: &str) -> Option<(vibex_core::ModelRouteId, Option<&str>)> {
    let parsed = vibex_core::route_group_model_ref(model_id)?;
    let id = vibex_core::ModelRouteId::parse(parsed.group_id).ok()?;
    Some((id, Some(parsed.model_id)))
}

/// The route a model id names, when it names one.
#[cfg(test)]
fn route_source_for_model(model_id: &str) -> Option<String> {
    route_model_ids(model_id).map(|(id, _)| id.as_str().to_string())
}

/// One auth source per route, for the Agents it is bound to.
fn route_auth_source_summaries(
    agents: &[AgentSnapshotEntry],
    routes: &BTreeMap<vibex_core::ModelRouteId, RuntimeRouteFacts>,
) -> Vec<RuntimeAuthSourceSummary> {
    let agents_by_id = agents
        .iter()
        .filter(|agent| agent.added && agent.enabled)
        .map(|agent| (agent.id.clone(), agent))
        .collect::<BTreeMap<_, _>>();
    let mut summaries = Vec::new();
    for (route_id, facts) in routes {
        for agent_id in &facts.agent_ids {
            let Some(agent) = agents_by_id.get(agent_id) else {
                continue;
            };
            let availability = if matches!(
                agent.config_status,
                AgentConfigStatus::NeedsConfiguration | AgentConfigStatus::Unknown
            ) {
                RuntimeAuthSourceAvailability::RequiresConfiguration
            } else {
                RuntimeAuthSourceAvailability::Available
            };
            summaries.push(RuntimeAuthSourceSummary {
                source: RuntimeAuthSource::model_route(route_id.clone()),
                auth_source_revision: 0,
                agent_id: agent.id.clone(),
                label: bounded_catalog_label(&facts.display_name),
                kind: RuntimeAuthSourceKind::ModelRoute,
                availability,
                account_hint: None,
                model_catalog_status: AgentAuthModelCatalogStatus::Unknown,
                supported_actions: Vec::new(),
            });
        }
    }
    summaries
}

pub fn build_runtime_option_catalog_for_agents(
    agents: &[AgentSnapshotEntry],
    profiles: &[ProviderProfileSummary],
    evidence_by_agent: &BTreeMap<AgentId, RuntimeOptionCatalogAgentEvidence>,
    routes: &BTreeMap<vibex_core::ModelRouteId, RuntimeRouteFacts>,
) -> SessionRuntimeOptionCatalog {
    let (route_labels, route_member_counts, route_model_labels) = route_fact_maps(routes);
    let agents_by_id = agents
        .iter()
        .filter(|agent| agent.added && agent.enabled)
        .map(|agent| (agent.id.clone(), agent))
        .collect::<BTreeMap<_, _>>();
    let mut enabled_profiles = profiles
        .iter()
        .filter(|profile| {
            profile.kind == ProviderKind::Acp && profile.status == ProviderProfileStatus::Enabled
        })
        .filter_map(|profile| {
            agents_by_id
                .get(&profile.agent_id)
                .map(|agent| (*agent, profile))
        })
        .collect::<Vec<_>>();
    enabled_profiles.sort_by(|(left_agent, left_profile), (right_agent, right_profile)| {
        left_agent
            .order_index
            .cmp(&right_agent.order_index)
            .then_with(|| left_agent.id.cmp(&right_agent.id))
            .then_with(|| left_profile.display_name.cmp(&right_profile.display_name))
            .then_with(|| left_profile.id.cmp(&right_profile.id))
    });

    let mut options = Vec::new();
    for (agent, profile) in enabled_profiles {
        let evidence = evidence_by_agent.get(&agent.id);
        let profile_evidence = evidence.map(|entry| RuntimeOptionCatalogProfileEvidence {
            models: Vec::new(),
            modes: entry.modes.clone(),
            reasoning_efforts: entry.reasoning_efforts.clone(),
            options: entry.options.clone(),
            temporarily_unavailable: entry.temporarily_unavailable,
        });
        let reasoning_efforts = evidence
            .map(|entry| entry.reasoning_efforts.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|effort| {
                let value = validate_effort_value(&effort.value).ok()?;
                Some(SessionConfigValue {
                    value,
                    label: effort.description.as_deref().map(bounded_catalog_label),
                })
            })
            .collect::<Vec<_>>();
        let modes = catalog_modes_from_values(
            evidence
                .map(|entry| entry.modes.clone())
                .unwrap_or_default(),
            &agent.id,
        );
        let features = catalog_features(profile_evidence.as_ref());
        let feature_config_values = features
            .iter()
            .filter_map(|feature| {
                feature
                    .current_value
                    .as_ref()
                    .or(feature.default_value.as_ref())
                    .map(|value| (feature.id.clone(), value.value.clone()))
            })
            .collect::<BTreeMap<_, _>>();

        let mut model_ids = profile
            .configured_models
            .iter()
            .filter(|model| model.enabled)
            .filter_map(|model| {
                let id = validate_model_value(&model.id).ok()?;
                let label = bounded_catalog_label(model.display_name.as_deref().unwrap_or(&id));
                Some((id, label))
            })
            .collect::<BTreeMap<_, _>>();
        if model_ids.is_empty()
            && let Some(model) = profile
                .default_model
                .as_deref()
                .and_then(|model| validate_model_value(model).ok())
        {
            model_ids.insert(model.clone(), model);
        }
        let availability = catalog_availability(
            agent,
            profile_evidence.as_ref(),
            !profile.configured_models.is_empty()
                || profile
                    .default_model
                    .as_deref()
                    .is_some_and(|model| !model.trim().is_empty()),
        );
        for (model_id, model_label) in model_ids {
            // A gateway Profile carries one `group/<id>/<model>` entry per
            // group model. Each becomes its own group, because a group is what
            // the reader picked: filing them under the gateway's name would
            // show one group of unrelated compositions.
            let route_entry = route_model_ids(&model_id);
            let route_source = route_entry.as_ref().map(|(id, _)| id.as_str().to_string());
            // A group entry names one model, and that model is what the option
            // must select: a group's route id alone is not a model.
            let mut selection = match route_entry.as_ref() {
                Some((route_id, Some(group_model))) => {
                    let mut selection =
                        SessionRuntimeSelection::model_route(agent.id.clone(), route_id.clone());
                    selection.model = RuntimeModelSelection::explicit(format!(
                        "{}{}/{}",
                        vibex_core::ROUTE_GROUP_MODEL_PREFIX,
                        route_id.as_str(),
                        group_model
                    ));
                    selection
                }
                Some((route_id, None)) => {
                    SessionRuntimeSelection::model_route(agent.id.clone(), route_id.clone())
                }
                None => SessionRuntimeSelection::provider(
                    agent.id.clone(),
                    profile.id.clone(),
                    model_id.clone(),
                ),
            };
            selection.config_values = feature_config_values.clone();
            let auth_source_label = match route_source.as_ref() {
                Some(route_id) => route_labels
                    .get(route_id)
                    .cloned()
                    .unwrap_or_else(|| bounded_catalog_label(route_id)),
                None => bounded_catalog_label(&profile.display_name),
            };
            let member_count = route_source
                .as_ref()
                .and_then(|route_id| route_member_counts.get(route_id).copied())
                .unwrap_or(1);
            options.push(SessionRuntimeOption {
                selection,
                agent_label: bounded_catalog_label(&agent.label),
                auth_source_label,
                // Inside a route group only the model name is shown: the
                // Provider is the route's business. A group entry already names
                // one model, so it keeps that name rather than the whole
                // catalogue joined into one label.
                model_label: match route_entry.as_ref() {
                    Some((_, Some(group_model))) => bounded_catalog_label(group_model),
                    Some((_, None)) => route_source
                        .as_ref()
                        .and_then(|route_id| route_model_labels.get(route_id))
                        .cloned()
                        .unwrap_or(model_label),
                    None => model_label,
                },
                reasoning_efforts: reasoning_efforts.clone(),
                modes: modes.clone(),
                features: features.clone(),
                availability,
                member_count,
                auto_routes: member_count > 1,
            });
        }
    }

    let mut catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: catalog_agent_summaries(agents),
        auth_sources: {
            let mut sources = provider_auth_source_summaries(agents, profiles);
            sources.extend(route_auth_source_summaries(agents, routes));
            sources
        },
        options,
    };
    refresh_runtime_option_catalog_revision(&mut catalog, std::iter::empty::<&[u8]>());
    catalog
}

/// Builds the redacted, deterministic Runtime Option Catalog consumed by
/// ordinary session selectors.
pub fn build_runtime_option_catalog(
    agents: &[AgentSnapshotEntry],
    profiles: &[ProviderProfileSummary],
    evidence_by_profile: &BTreeMap<
        vibex_core::ProviderProfileId,
        RuntimeOptionCatalogProfileEvidence,
    >,
    routes: &BTreeMap<vibex_core::ModelRouteId, RuntimeRouteFacts>,
) -> SessionRuntimeOptionCatalog {
    // The names a reader sees for a route: its own label, and how many sources
    // back it. Resolved once for the whole catalogue.
    let (route_labels, route_member_counts, _) = route_fact_maps(routes);
    let agents_by_id = agents
        .iter()
        .filter(|agent| agent.added && agent.enabled)
        .map(|agent| (agent.id.clone(), agent))
        .collect::<BTreeMap<_, _>>();
    let mut enabled_profiles = profiles
        .iter()
        .filter(|profile| {
            profile.kind == ProviderKind::Acp && profile.status == ProviderProfileStatus::Enabled
        })
        .filter_map(|profile| {
            agents_by_id
                .get(&profile.agent_id)
                .map(|agent| (*agent, profile))
        })
        .collect::<Vec<_>>();
    enabled_profiles.sort_by(|(left_agent, left_profile), (right_agent, right_profile)| {
        left_agent
            .order_index
            .cmp(&right_agent.order_index)
            .then_with(|| left_agent.id.cmp(&right_agent.id))
            .then_with(|| left_profile.display_name.cmp(&right_profile.display_name))
            .then_with(|| left_profile.id.cmp(&right_profile.id))
    });

    let mut options = Vec::new();
    for (agent, profile) in enabled_profiles {
        let evidence = evidence_by_profile.get(&profile.id);
        let evidence_models = evidence
            .map(|entry| {
                entry
                    .models
                    .iter()
                    .map(|model| (model.model_id.trim().to_string(), model))
                    .filter(|(model_id, _)| {
                        !model_id.is_empty() && model_id.len() <= MAX_MODEL_ID_LEN
                    })
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        let mut configured_models = profile
            .configured_models
            .iter()
            .filter(|model| model.enabled)
            .filter_map(|model| {
                let id = validate_model_value(&model.id).ok()?;
                let label = bounded_catalog_label(model.display_name.as_deref().unwrap_or(&id));
                Some((id, label))
            })
            .collect::<BTreeMap<_, _>>();
        let has_explicit_model_configuration = !profile.configured_models.is_empty()
            || profile
                .default_model
                .as_deref()
                .is_some_and(|model| !model.trim().is_empty());
        if configured_models.is_empty()
            && let Some(model_id) = profile
                .default_model
                .as_deref()
                .and_then(|model| validate_model_value(model).ok())
        {
            configured_models.insert(model_id.clone(), model_id);
        }
        if configured_models.is_empty() && !has_explicit_model_configuration {
            configured_models.extend(
                evidence_models
                    .keys()
                    .map(|model_id| (model_id.clone(), model_id.clone())),
            );
        }

        let availability = catalog_availability(agent, evidence, has_explicit_model_configuration);
        let fallback_modes = catalog_modes(evidence);
        let fallback_features = catalog_features(evidence);
        for (model_id, model_label) in configured_models {
            let model_evidence = evidence_models.get(&model_id).copied();
            // A gateway route publishes a synthetic model id. The Agent cannot
            // answer for that model the way it answers for a real Provider
            // model, so the Profile's session-wide controls stay available even
            // though the model is explicitly configured. Resolve the route
            // identity before choosing either set.
            let route_entry = route_model_ids(&model_id);
            let route_source = route_entry.as_ref().map(|(id, _)| id.as_str().to_string());
            let is_gateway_route = route_entry.is_some();
            let allow_profile_runtime_options = !has_explicit_model_configuration;
            let allow_profile_modes_and_features = allow_profile_runtime_options
                || model_evidence.is_some_and(|model| {
                    model.source == SessionModelCatalogSource::Session
                        && !model.runtime_options_complete
                });
            let model_modes = model_evidence
                .filter(|model| !model.modes.is_empty())
                .map(|model| catalog_mode_values(model.modes.iter()));
            let mut modes = if is_gateway_route {
                // A complete but empty probe for a synthetic model is not
                // evidence that the Agent lost its modes. A non-empty answer
                // for the model still wins.
                model_modes.unwrap_or_else(|| fallback_modes.clone())
            } else {
                model_evidence
                    .filter(|model| model.runtime_options_complete || !model.modes.is_empty())
                    .map(|model| catalog_mode_values(model.modes.iter()))
                    .unwrap_or_else(|| {
                        if allow_profile_modes_and_features {
                            fallback_modes.clone()
                        } else {
                            Default::default()
                        }
                    })
            };
            augment_catalog_modes_for_agent(&agent.id, &mut modes);
            let model_features = model_evidence
                .filter(|model| !model.options.is_empty())
                .map(|model| runtime_features_from_options(&model.options));
            let features = if is_gateway_route {
                model_features.unwrap_or_else(|| fallback_features.clone())
            } else {
                model_evidence
                    .filter(|model| model.runtime_options_complete || !model.options.is_empty())
                    .map(|model| runtime_features_from_options(&model.options))
                    .unwrap_or_else(|| {
                        if allow_profile_modes_and_features {
                            fallback_features.clone()
                        } else {
                            Default::default()
                        }
                    })
            };
            let feature_config_values = default_feature_values(&features);
            let declared_reasoning_efforts = if is_gateway_route {
                profile
                    .configured_models
                    .iter()
                    .find(|model| model.id.trim() == model_id)
                    .and_then(|model| model.capabilities.reasoning_efforts.as_ref())
                    .map(declared_reasoning_effort_values)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            // This builder is the one the runtime publishes, and it used to name
            // a gateway model by its raw id. A group's id is
            // `group/<route>/<model>`, so the picker would show that whole
            // storage string. Resolve it here the same way
            // `build_runtime_option_catalog_for_agents` does, so the reader sees
            // the group's name and the model.
            let plain_provider = SessionRuntimeSelection::provider(
                agent.id.clone(),
                profile.id.clone(),
                model_id.clone(),
            );
            let mut selection = match route_entry.as_ref() {
                Some((route_id, Some(group_model))) => {
                    let mut selection =
                        SessionRuntimeSelection::model_route(agent.id.clone(), route_id.clone());
                    selection.model = RuntimeModelSelection::explicit(format!(
                        "{}{}/{}",
                        vibex_core::ROUTE_GROUP_MODEL_PREFIX,
                        route_id.as_str(),
                        group_model
                    ));
                    selection
                }
                Some((route_id, None)) => {
                    SessionRuntimeSelection::model_route(agent.id.clone(), route_id.clone())
                }
                None => plain_provider,
            };
            selection.config_values = feature_config_values;
            let auth_source_label = match route_source.as_ref() {
                Some(route_id) => route_labels
                    .get(route_id)
                    .cloned()
                    .unwrap_or_else(|| bounded_catalog_label(route_id)),
                None => bounded_catalog_label(&profile.display_name),
            };
            // A group entry names one model, so the label is that model. A plain
            // route is one selectable model too, and its label is the route's own
            // name — the same rule `build_runtime_option_catalog_for_agents`
            // applies when it reads the route's model list.
            let model_label = match route_entry.as_ref() {
                Some((_, Some(group_model))) => bounded_catalog_label(group_model),
                Some((_, None)) => route_source
                    .as_ref()
                    .and_then(|route_id| route_labels.get(route_id))
                    .cloned()
                    .unwrap_or(model_label),
                None => model_label,
            };
            let member_count = route_source
                .as_ref()
                .and_then(|route_id| route_member_counts.get(route_id).copied())
                .unwrap_or(1);
            let reasoning_efforts = if is_gateway_route {
                // An empty answer for a synthetic model is not a capability
                // answer. The authored table is the model-scoped fallback; a
                // non-empty model answer still wins.
                model_evidence
                    .filter(|model| !model.reasoning_efforts.is_empty())
                    .map(catalog_reasoning_efforts)
                    .unwrap_or(declared_reasoning_efforts)
            } else {
                model_evidence
                    .filter(|model| {
                        model.runtime_options_complete || !model.reasoning_efforts.is_empty()
                    })
                    .map(catalog_reasoning_efforts)
                    .unwrap_or_else(|| {
                        if allow_profile_runtime_options {
                            catalog_reasoning_effort_values(
                                evidence
                                    .map(|evidence| evidence.reasoning_efforts.as_slice())
                                    .unwrap_or_default(),
                            )
                        } else {
                            Default::default()
                        }
                    })
            };
            options.push(SessionRuntimeOption {
                selection,
                agent_label: bounded_catalog_label(&agent.label),
                auth_source_label,
                model_label,
                reasoning_efforts,
                modes,
                features,
                availability,
                // A route knows how many sources back it, so the picker can say
                // whether it fails over. A gateway model entry that names no
                // route is a single upstream.
                member_count,
                auto_routes: member_count > 1,
            });
        }
    }

    let mut catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: catalog_agent_summaries(agents),
        auth_sources: {
            let mut sources = provider_auth_source_summaries(agents, profiles);
            sources.extend(route_auth_source_summaries(agents, routes));
            sources
        },
        options,
    };
    refresh_runtime_option_catalog_revision(&mut catalog, std::iter::empty::<&[u8]>());
    catalog
}

/// Adds one option per Agent-bound route that the gateway does not serve.
///
/// A gateway route already reaches the catalogue as its `group/<id>/<model>`
/// entries in the gateway Profile's model list, because the Agent calls the
/// gateway for it. A direct route does not: its whole point is bypassing the
/// gateway, so it has no gateway model id to travel under, and it is appended
/// here instead.
///
/// Without this a direct route would be visible in the route graph and selectable
/// nowhere — the Agent could be given one but never choose it.
///
/// Its controls come from the launch Profile the route resolves to, read per
/// bound Agent, because a direct route names one real Provider model and the
/// Agent answers for that model the way it answers for a configured one.
pub fn append_direct_route_runtime_options(
    catalog: &mut SessionRuntimeOptionCatalog,
    agents: &[AgentSnapshotEntry],
    routes: &BTreeMap<vibex_core::ModelRouteId, RuntimeRouteFacts>,
    evidence_by_profile: &BTreeMap<ProviderProfileId, RuntimeOptionCatalogProfileEvidence>,
) {
    let agents_by_id = agents
        .iter()
        .filter(|agent| agent.added && agent.enabled)
        .map(|agent| (agent.id.clone(), agent))
        .collect::<BTreeMap<_, _>>();
    for (route_id, facts) in routes {
        if facts.via_gateway {
            continue;
        }
        for agent_id in &facts.agent_ids {
            let Some(agent) = agents_by_id.get(agent_id) else {
                continue;
            };
            // A direct route names one real Provider model, so its option reads
            // the same evidence a plain configured model does. The member's
            // authored table is the fallback before a probe answers.
            let member = facts.direct_member_by_agent.get(agent_id);
            let model_evidence = member.and_then(|member| {
                evidence_by_profile
                    .get(&member.provider_profile_id)
                    .and_then(|evidence| {
                        evidence
                            .models
                            .iter()
                            .find(|model| model.model_id == member.model_id)
                    })
            });
            let declared_efforts = member
                .and_then(|member| member.reasoning_efforts.as_ref())
                .map(declared_reasoning_effort_values)
                .unwrap_or_default();
            let reasoning_efforts = match model_evidence {
                Some(model)
                    if model.runtime_options_complete || !model.reasoning_efforts.is_empty() =>
                {
                    catalog_reasoning_efforts(model)
                }
                _ if !declared_efforts.is_empty() => declared_efforts,
                _ => Vec::new(),
            };
            let mut modes = model_evidence
                .filter(|model| model.runtime_options_complete || !model.modes.is_empty())
                .map(|model| catalog_mode_values(model.modes.iter()))
                .unwrap_or_default();
            augment_catalog_modes_for_agent(&agent.id, &mut modes);
            let features = model_evidence
                .filter(|model| model.runtime_options_complete || !model.options.is_empty())
                .map(|model| runtime_features_from_options(&model.options))
                .unwrap_or_default();
            let config_values = default_feature_values(&features);
            // A route that skips the gateway is one selectable model, so it
            // contributes exactly one option, named the way a request names it.
            let mut selection =
                SessionRuntimeSelection::model_route(agent.id.clone(), route_id.clone());
            selection.config_values = config_values;
            catalog.options.push(SessionRuntimeOption {
                selection,
                agent_label: bounded_catalog_label(&agent.label),
                auth_source_label: bounded_catalog_label(&facts.display_name),
                model_label: if facts.models.is_empty() {
                    bounded_catalog_label(&facts.display_name)
                } else {
                    bounded_catalog_label(&facts.models.join(" \u{b7} "))
                },
                reasoning_efforts,
                modes,
                features,
                availability: RuntimeOptionAvailability::Available,
                member_count: facts.member_count,
                auto_routes: facts.member_count > 1,
            });
        }
    }
}

pub fn append_agent_account_runtime_options(
    catalog: &mut SessionRuntimeOptionCatalog,
    agent: &AgentSnapshotEntry,
    context: &AgentAuthContext,
    snapshot: Option<&AgentAuthModelCatalogSnapshot>,
    supports_logout: bool,
) {
    let model_catalog_status = snapshot
        .map(|snapshot| snapshot.status)
        .unwrap_or(AgentAuthModelCatalogStatus::Unknown);
    let availability = agent_account_availability(agent, context, model_catalog_status);
    let mut supported_actions = Vec::new();
    if context.status != AgentAuthContextStatus::Verifying {
        supported_actions.push(RuntimeAuthSourceAction::Authenticate);
        supported_actions.push(RuntimeAuthSourceAction::Verify);
    }
    if context.status == AgentAuthContextStatus::Authenticated {
        supported_actions.push(RuntimeAuthSourceAction::RefreshModels);
        if supports_logout {
            supported_actions.push(RuntimeAuthSourceAction::Logout);
        }
    }
    let source = RuntimeAuthSource::agent_account(context.id.clone());
    catalog.auth_sources.push(RuntimeAuthSourceSummary {
        source: source.clone(),
        auth_source_revision: context.revision,
        agent_id: agent.id.clone(),
        label: vibex_core::AGENT_ACCOUNT_LABEL.to_string(),
        kind: RuntimeAuthSourceKind::AgentAccount,
        availability,
        account_hint: context
            .display_account_summary()
            .as_deref()
            .map(bounded_catalog_label),
        model_catalog_status,
        supported_actions,
    });
    if availability != RuntimeAuthSourceAvailability::Available {
        return;
    }

    match snapshot.map(|snapshot| snapshot.status) {
        Some(AgentAuthModelCatalogStatus::Available) => {
            for model in snapshot
                .into_iter()
                .flat_map(|snapshot| snapshot.models.iter())
            {
                let Ok(model_id) = validate_model_value(&model.model_id) else {
                    continue;
                };
                let reasoning_efforts = model.reasoning_efforts.clone();
                let mut modes = model.modes.clone();
                augment_catalog_modes_for_agent(&agent.id, &mut modes);
                let features = model.features.clone();
                let mut selection =
                    SessionRuntimeSelection::agent_default(agent.id.clone(), context.id.clone());
                selection.model = RuntimeModelSelection::explicit(model_id);
                selection.config_values = default_feature_values(&features);
                catalog.options.push(SessionRuntimeOption {
                    selection,
                    agent_label: bounded_catalog_label(&agent.label),
                    auth_source_label: vibex_core::AGENT_ACCOUNT_LABEL.to_string(),
                    model_label: bounded_catalog_label(&model.label),
                    reasoning_efforts,
                    modes,
                    features,
                    availability: RuntimeOptionAvailability::Available,
                    member_count: 1,
                    auto_routes: false,
                });
            }
        }
        Some(AgentAuthModelCatalogStatus::AgentDefaultOnly) => {
            let snapshot = snapshot.expect("Agent-default status requires a snapshot");
            let mut selection =
                SessionRuntimeSelection::agent_default(agent.id.clone(), context.id.clone());
            selection.config_values = default_feature_values(&snapshot.default_features);
            let mut default_modes = snapshot.default_modes.clone();
            augment_catalog_modes_for_agent(&agent.id, &mut default_modes);
            catalog.options.push(SessionRuntimeOption {
                selection,
                agent_label: bounded_catalog_label(&agent.label),
                auth_source_label: vibex_core::AGENT_ACCOUNT_LABEL.to_string(),
                model_label: "Selected automatically by Agent".to_string(),
                reasoning_efforts: snapshot.default_reasoning_efforts.clone(),
                modes: default_modes,
                features: snapshot.default_features.clone(),
                availability: RuntimeOptionAvailability::Available,
                member_count: 1,
                auto_routes: false,
            });
        }
        _ => {}
    }
}

fn default_feature_values(features: &[SessionRuntimeFeature]) -> BTreeMap<String, String> {
    features
        .iter()
        .filter_map(|feature| {
            feature
                .current_value
                .as_ref()
                .or(feature.default_value.as_ref())
                .map(|value| (feature.id.clone(), value.value.clone()))
        })
        .collect()
}

fn agent_account_availability(
    agent: &AgentSnapshotEntry,
    context: &AgentAuthContext,
    model_catalog_status: AgentAuthModelCatalogStatus,
) -> RuntimeAuthSourceAvailability {
    if !agent.installed {
        return RuntimeAuthSourceAvailability::Unsupported;
    }
    if matches!(
        agent.runtime_status,
        AgentRuntimeStatus::Unavailable | AgentRuntimeStatus::ProbeFailed
    ) {
        return RuntimeAuthSourceAvailability::TemporarilyUnavailable;
    }
    match context.status {
        AgentAuthContextStatus::Unverified | AgentAuthContextStatus::AuthenticationRequired => {
            RuntimeAuthSourceAvailability::RequiresAuthentication
        }
        AgentAuthContextStatus::Verifying => RuntimeAuthSourceAvailability::Verifying,
        AgentAuthContextStatus::Unavailable => {
            RuntimeAuthSourceAvailability::TemporarilyUnavailable
        }
        AgentAuthContextStatus::Authenticated => match model_catalog_status {
            AgentAuthModelCatalogStatus::Available
            | AgentAuthModelCatalogStatus::AgentDefaultOnly => {
                RuntimeAuthSourceAvailability::Available
            }
            AgentAuthModelCatalogStatus::AuthenticationRequired => {
                RuntimeAuthSourceAvailability::RequiresAuthentication
            }
            AgentAuthModelCatalogStatus::Unavailable => {
                RuntimeAuthSourceAvailability::TemporarilyUnavailable
            }
            AgentAuthModelCatalogStatus::Unknown | AgentAuthModelCatalogStatus::Discovering => {
                RuntimeAuthSourceAvailability::DiscoveringModels
            }
        },
    }
}

fn catalog_agent_summaries(agents: &[AgentSnapshotEntry]) -> Vec<RuntimeAgentSummary> {
    let mut enabled = agents
        .iter()
        .filter(|agent| agent.added && agent.enabled)
        .collect::<Vec<_>>();
    enabled.sort_by(|left, right| {
        left.order_index
            .cmp(&right.order_index)
            .then_with(|| left.id.cmp(&right.id))
    });
    enabled
        .into_iter()
        .map(|agent| RuntimeAgentSummary {
            agent_id: agent.id.clone(),
            label: bounded_catalog_label(&agent.label),
        })
        .collect()
}

fn provider_auth_source_summaries(
    agents: &[AgentSnapshotEntry],
    profiles: &[ProviderProfileSummary],
) -> Vec<RuntimeAuthSourceSummary> {
    let agents_by_id = agents
        .iter()
        .filter(|agent| agent.added && agent.enabled)
        .map(|agent| (agent.id.clone(), agent))
        .collect::<BTreeMap<_, _>>();
    let mut summaries = profiles
        .iter()
        .filter(|profile| {
            profile.kind == ProviderKind::Acp && profile.status == ProviderProfileStatus::Enabled
        })
        .filter_map(|profile| {
            let agent = agents_by_id.get(&profile.agent_id)?;
            Some((
                agent.order_index,
                RuntimeAuthSourceSummary {
                    source: RuntimeAuthSource::provider_profile(profile.id.clone()),
                    auth_source_revision: profile.launch_revision,
                    agent_id: profile.agent_id.clone(),
                    label: bounded_catalog_label(&profile.display_name),
                    kind: RuntimeAuthSourceKind::ProviderProfile,
                    availability: if matches!(
                        agent.config_status,
                        AgentConfigStatus::NeedsConfiguration | AgentConfigStatus::Unknown
                    ) {
                        RuntimeAuthSourceAvailability::RequiresConfiguration
                    } else {
                        RuntimeAuthSourceAvailability::Available
                    },
                    account_hint: None,
                    model_catalog_status: if profile.configured_models.is_empty()
                        && profile
                            .default_model
                            .as_deref()
                            .is_none_or(|model| model.trim().is_empty())
                    {
                        AgentAuthModelCatalogStatus::Unknown
                    } else {
                        AgentAuthModelCatalogStatus::Available
                    },
                    supported_actions: vec![RuntimeAuthSourceAction::ConfigureProvider],
                },
            ))
        })
        .collect::<Vec<_>>();
    summaries.sort_by(|(left_order, left), (right_order, right)| {
        left_order
            .cmp(right_order)
            .then_with(|| left.agent_id.cmp(&right.agent_id))
            .then_with(|| left.label.cmp(&right.label))
            .then_with(|| left.source.id().cmp(right.source.id()))
    });
    summaries.into_iter().map(|(_, summary)| summary).collect()
}

fn catalog_availability(
    agent: &AgentSnapshotEntry,
    evidence: Option<&RuntimeOptionCatalogProfileEvidence>,
    has_explicit_model_configuration: bool,
) -> RuntimeOptionAvailability {
    if matches!(
        agent.config_status,
        AgentConfigStatus::NeedsConfiguration | AgentConfigStatus::Unknown
    ) {
        RuntimeOptionAvailability::RequiresConfiguration
    } else if (!has_explicit_model_configuration
        && evidence.is_some_and(|value| value.temporarily_unavailable))
        || matches!(
            agent.runtime_status,
            AgentRuntimeStatus::Unavailable | AgentRuntimeStatus::ProbeFailed
        )
    {
        RuntimeOptionAvailability::TemporarilyUnavailable
    } else {
        RuntimeOptionAvailability::Available
    }
}

fn augment_catalog_modes_for_agent(agent_id: &AgentId, modes: &mut Vec<SessionConfigValue>) {
    if agent_id.as_str() != crate::antigravity::ANTIGRAVITY_AGENT_ID || modes.is_empty() {
        return;
    }
    if !modes
        .iter()
        .any(|mode| mode.value == crate::antigravity::ANTIGRAVITY_YOLO_MODE_ID)
    {
        modes.push(SessionConfigValue {
            value: crate::antigravity::ANTIGRAVITY_YOLO_MODE_ID.to_string(),
            label: Some(crate::antigravity::ANTIGRAVITY_YOLO_MODE_LABEL.to_string()),
        });
    }
}

fn catalog_modes(
    evidence: Option<&RuntimeOptionCatalogProfileEvidence>,
) -> Vec<SessionConfigValue> {
    catalog_mode_values(evidence.into_iter().flat_map(|entry| entry.modes.iter()))
}

fn catalog_mode_values<'a>(
    modes: impl IntoIterator<Item = &'a ProviderSessionConfigValue>,
) -> Vec<SessionConfigValue> {
    let mut modes = modes
        .into_iter()
        .filter_map(|mode| {
            let value = validate_mode_value(&mode.value).ok()?;
            Some(SessionConfigValue {
                value,
                label: mode.label.as_deref().map(bounded_catalog_label),
            })
        })
        .collect::<Vec<_>>();
    modes.sort_by(|left, right| left.value.cmp(&right.value));
    modes.dedup_by(|left, right| left.value == right.value);
    modes
}

fn catalog_modes_from_values(
    values: Vec<ProviderSessionConfigValue>,
    agent_id: &AgentId,
) -> Vec<SessionConfigValue> {
    let mut modes = values
        .into_iter()
        .filter_map(|mode| {
            let value = validate_mode_value(&mode.value).ok()?;
            Some(SessionConfigValue {
                value,
                label: mode.label.as_deref().map(bounded_catalog_label),
            })
        })
        .collect::<Vec<_>>();
    if modes.is_empty() {
        modes = fallback_session_modes(agent_id)
            .into_iter()
            .filter_map(|mode| {
                let value = validate_mode_value(&mode.value).ok()?;
                Some(SessionConfigValue {
                    value,
                    label: mode.label.as_deref().map(bounded_catalog_label),
                })
            })
            .collect();
    }
    modes.sort_by(|left, right| left.value.cmp(&right.value));
    modes.dedup_by(|left, right| left.value == right.value);
    modes
}

fn catalog_reasoning_efforts(model: &SessionModelCatalogEntry) -> Vec<SessionConfigValue> {
    catalog_reasoning_effort_values(&model.reasoning_efforts)
}

/// The authored levels a route Model declares when no probe has answered.
///
/// The declaration is the same one the Provider Model editor writes and the
/// harness projections consume. A route group's virtual model has no native
/// vocabulary, so this table is the only model-scoped answer available before a
/// probe succeeds.
fn declared_reasoning_effort_values(
    efforts: &ProviderModelReasoningEfforts,
) -> Vec<SessionConfigValue> {
    let mut values = efforts
        .declared_levels()
        .filter_map(|(level, _)| {
            let value = validate_effort_value(level.as_str()).ok()?;
            Some(SessionConfigValue { value, label: None })
        })
        .collect::<Vec<_>>();
    values.dedup_by(|left, right| left.value == right.value);
    values
}

fn catalog_reasoning_effort_values(
    reasoning_efforts: &[AgentReasoningEffort],
) -> Vec<SessionConfigValue> {
    let mut efforts = reasoning_efforts
        .iter()
        .filter_map(|effort| {
            let value = validate_effort_value(&effort.value).ok()?;
            Some(SessionConfigValue {
                value,
                label: effort.description.as_deref().map(bounded_catalog_label),
            })
        })
        .collect::<Vec<_>>();
    efforts.sort_by(|left, right| left.value.cmp(&right.value));
    efforts.dedup_by(|left, right| left.value == right.value);
    efforts
}

fn catalog_features(
    evidence: Option<&RuntimeOptionCatalogProfileEvidence>,
) -> Vec<SessionRuntimeFeature> {
    evidence
        .into_iter()
        .flat_map(|entry| catalog_features_from_options(&entry.options))
        .collect()
}

fn catalog_features_from_options(
    options: &[ProviderSessionConfigOption],
) -> Vec<SessionRuntimeFeature> {
    let mut features = options
        .iter()
        .filter_map(|option| {
            let id = normalize_identifier(&option.id);
            if id.is_empty()
                || id.len() > MAX_CANONICAL_KEY_LEN
                || is_structural_catalog_option(option, &id)
            {
                return None;
            }
            let kind = match &option.kind {
                ProviderSessionConfigOptionKind::Boolean => SessionRuntimeFeatureKind::Toggle,
                ProviderSessionConfigOptionKind::Select => SessionRuntimeFeatureKind::Select,
                ProviderSessionConfigOptionKind::String => SessionRuntimeFeatureKind::String,
            };
            let mut values = option
                .values
                .iter()
                .filter_map(catalog_feature_value)
                .collect::<Vec<_>>();
            values.sort_by(|left, right| left.value.cmp(&right.value));
            values.dedup_by(|left, right| left.value == right.value);
            let current_value = option
                .current_value
                .as_ref()
                .and_then(catalog_feature_value)
                .map(|value| enrich_feature_value_label(value, &values));
            let default_value = option
                .default_value
                .as_ref()
                .and_then(catalog_feature_value)
                .map(|value| enrich_feature_value_label(value, &values));
            Some(SessionRuntimeFeature {
                id,
                label: bounded_catalog_label(&option.label),
                description: option.description.as_deref().map(bounded_catalog_label),
                kind,
                current_value,
                default_value,
                values,
            })
        })
        .collect::<Vec<_>>();
    features.sort_by(|left, right| left.id.cmp(&right.id));
    features.dedup_by(|left, right| left.id == right.id);
    features
}

pub(crate) fn runtime_features_from_options(
    options: &[ProviderSessionConfigOption],
) -> Vec<SessionRuntimeFeature> {
    catalog_features_from_options(options)
}

/// Category cursor-agent gives every model parameter that is not reasoning
/// depth.
const CURSOR_MODEL_PARAMETER_CATEGORY: &str = "model_config";

/// Parameter ids cursor-agent can use for the reasoning-depth scale, in
/// preference order. `thinking` is last because it is normally a boolean
/// toggle; the value-vocabulary check keeps it out of the scale unless the
/// model really exposes levels.
const CURSOR_REASONING_PARAMETER_IDS: &[&str] = &[
    "effort",
    "reasoning",
    CANONICAL_REASONING_EFFORT,
    "thinking_level",
    "thought_level",
    "thinking",
];

/// The `thought_level` parameters cursor-agent publishes once the client
/// advertises `_meta.parameterizedModelPicker`.
fn is_thought_level_parameter(option: &ProviderSessionConfigOption) -> bool {
    let category = option
        .category
        .as_deref()
        .map(normalize_identifier)
        .unwrap_or_default();
    if category == "thought_level" {
        return true;
    }
    matches!(
        normalize_identifier(&option.id).as_str(),
        "thinking"
            | "reasoning"
            | "effort"
            | "thinking_level"
            | "thought_level"
            | CANONICAL_REASONING_EFFORT
    )
}

/// Whether the option advertises real depth levels rather than a boolean
/// on/off switch (`thinking`) or an unrelated parameter that merely shares a
/// thought-level id.
fn is_reasoning_effort_scale(option: &ProviderSessionConfigOption) -> bool {
    option.values.iter().any(|value| {
        REASONING_EFFORT_MODE_VALUES.contains(&normalize_identifier(&value.value).as_str())
    })
}

/// Adapts cursor-agent's parameterized model picker to Vibex's canonical
/// session config shape.
///
/// With `_meta.parameterizedModelPicker` the CLI stops freezing every
/// parameter combination into one model id and instead publishes one config
/// option per model parameter: reasoning parameters (`effort`, `reasoning`,
/// `thinking`) in the `thought_level` category and everything else (`fast`,
/// `context`, ...) in `model_config`. Vibex models reasoning depth as exactly
/// one dimension, so this function:
///
/// - promotes the depth scale to the canonical `reasoning_effort` category so
///   the planner can set it live (the raw option id still goes on the wire);
/// - demotes every other thought-level parameter to a plain Session option,
///   where a boolean `thinking` toggle belongs, instead of letting the
///   structural filter swallow it.
///
/// The rewrite is a no-op for the legacy "variants" shape and for every other
/// agent, so an older CLI that ignores the capability keeps working.
pub(crate) fn normalize_parameterized_model_options(
    agent_id: &AgentId,
    options: &mut [ProviderSessionConfigOption],
) {
    if !crate::dialect::agent_supports_parameterized_model_picker(agent_id.as_str()) {
        return;
    }
    let primary = CURSOR_REASONING_PARAMETER_IDS.iter().find_map(|id| {
        options.iter().position(|option| {
            normalize_identifier(&option.id) == *id
                && is_thought_level_parameter(option)
                && is_reasoning_effort_scale(option)
        })
    });
    for (index, option) in options.iter_mut().enumerate() {
        if !is_thought_level_parameter(option) {
            continue;
        }
        option.category = Some(if Some(index) == primary {
            CANONICAL_REASONING_EFFORT.to_string()
        } else {
            CURSOR_MODEL_PARAMETER_CATEGORY.to_string()
        });
    }
}

/// Model name behind a legacy cursor variant id.
///
/// Before the parameterized picker, cursor-agent identified a model by its
/// frozen parameter combination (`claude-opus-5[thinking=true,context=300k]`).
/// A binding persisted under that shape still pins the bracketed form, which
/// the parameterized picker rejects, so the runtime collapses it to the model
/// it named.
pub(crate) fn legacy_variant_model_name(model_id: &str) -> Option<&str> {
    let (name, parameters) = model_id.split_once('[')?;
    let name = name.trim();
    (!name.is_empty() && parameters.ends_with(']')).then_some(name)
}

fn is_structural_catalog_option(option: &ProviderSessionConfigOption, id: &str) -> bool {
    const STRUCTURAL_KEYS: [&str; 6] = [
        CANONICAL_MODEL,
        "mode",
        CANONICAL_REASONING_EFFORT,
        "effort",
        "thinking_level",
        "thought_level",
    ];
    STRUCTURAL_KEYS.contains(&id)
        || option
            .category
            .as_deref()
            .map(normalize_identifier)
            .is_some_and(|category| STRUCTURAL_KEYS.contains(&category.as_str()))
}

fn catalog_feature_value(value: &ProviderSessionConfigValue) -> Option<SessionConfigValue> {
    let normalized = value.value.trim();
    if normalized.is_empty() || normalized.len() > 256 {
        return None;
    }
    Some(SessionConfigValue {
        value: normalized.to_string(),
        label: value.label.as_deref().map(bounded_catalog_label),
    })
}

fn enrich_feature_value_label(
    mut value: SessionConfigValue,
    candidates: &[SessionConfigValue],
) -> SessionConfigValue {
    if value.label.is_none() {
        value.label = candidates
            .iter()
            .find(|candidate| candidate.value == value.value)
            .and_then(|candidate| candidate.label.clone());
    }
    value
}

/// One catalog label, trimmed and bounded.
///
/// Shared with the ACP probe so a name the Agent publishes for its Model is
/// bounded before it reaches a snapshot, not only when a client renders it.
pub(crate) fn bounded_catalog_label(value: &str) -> String {
    let value = value.trim();
    if value.len() <= MAX_CATALOG_LABEL_LEN {
        return value.to_string();
    }
    let mut end = MAX_CATALOG_LABEL_LEN;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}

/// Recomputes the deterministic stale-selection revision after callers merge
/// additional authentication sources into the catalog. Extra components are
/// reserved for safe internal identities such as a model-catalog fingerprint.
pub fn refresh_runtime_option_catalog_revision<'a>(
    catalog: &mut SessionRuntimeOptionCatalog,
    extra_components: impl IntoIterator<Item = &'a [u8]>,
) {
    let mut hasher = Sha256::new();
    write_catalog_component(&mut hasher, RUNTIME_OPTION_CATALOG_DOMAIN);
    for agent in &catalog.agents {
        write_catalog_component(&mut hasher, b"agent");
        write_catalog_component(&mut hasher, agent.agent_id.as_str().as_bytes());
        write_catalog_component(&mut hasher, agent.label.as_bytes());
    }
    for source in &catalog.auth_sources {
        write_catalog_component(&mut hasher, b"auth_source");
        write_catalog_component(&mut hasher, source.agent_id.as_str().as_bytes());
        write_catalog_component(
            &mut hasher,
            match source.kind {
                RuntimeAuthSourceKind::ProviderProfile => b"provider_profile",
                RuntimeAuthSourceKind::AgentAccount => b"agent_account",
                RuntimeAuthSourceKind::ModelRoute => b"model_route",
            },
        );
        write_catalog_component(&mut hasher, source.source.id().as_bytes());
        write_catalog_component(&mut hasher, &source.auth_source_revision.to_be_bytes());
        write_catalog_component(&mut hasher, source.label.as_bytes());
        write_catalog_component(
            &mut hasher,
            source
                .account_hint
                .as_deref()
                .unwrap_or_default()
                .as_bytes(),
        );
        write_catalog_component(&mut hasher, format!("{:?}", source.availability).as_bytes());
        write_catalog_component(
            &mut hasher,
            format!("{:?}", source.model_catalog_status).as_bytes(),
        );
        for action in &source.supported_actions {
            write_catalog_component(&mut hasher, format!("{action:?}").as_bytes());
        }
    }
    for option in &catalog.options {
        write_catalog_component(&mut hasher, option.selection.agent_id.as_str().as_bytes());
        write_catalog_component(
            &mut hasher,
            match option.selection.auth_source.kind() {
                RuntimeAuthSourceKind::ProviderProfile => b"provider_profile",
                RuntimeAuthSourceKind::AgentAccount => b"agent_account",
                // Distinct, so a route cannot hash the same as the Profile it
                // happens to resolve to this time.
                RuntimeAuthSourceKind::ModelRoute => b"model_route",
            },
        );
        write_catalog_component(&mut hasher, option.selection.auth_source.id().as_bytes());
        write_catalog_component(
            &mut hasher,
            option.selection.model_id().unwrap_or_default().as_bytes(),
        );
        write_catalog_component(&mut hasher, option.agent_label.as_bytes());
        write_catalog_component(&mut hasher, option.auth_source_label.as_bytes());
        write_catalog_component(&mut hasher, option.model_label.as_bytes());
        write_catalog_component(
            &mut hasher,
            match option.availability {
                RuntimeOptionAvailability::Available => b"available",
                RuntimeOptionAvailability::TemporarilyUnavailable => b"temporarily_unavailable",
                RuntimeOptionAvailability::RequiresConfiguration => b"requires_configuration",
            },
        );
        for effort in &option.reasoning_efforts {
            write_catalog_component(&mut hasher, b"effort");
            write_catalog_component(&mut hasher, effort.value.as_bytes());
            write_catalog_component(
                &mut hasher,
                effort.label.as_deref().unwrap_or_default().as_bytes(),
            );
        }
        for mode in &option.modes {
            write_catalog_component(&mut hasher, b"mode");
            write_catalog_component(&mut hasher, mode.value.as_bytes());
            write_catalog_component(
                &mut hasher,
                mode.label.as_deref().unwrap_or_default().as_bytes(),
            );
        }
        for feature in &option.features {
            write_catalog_component(&mut hasher, b"feature");
            write_catalog_component(&mut hasher, feature.id.as_bytes());
            write_catalog_component(&mut hasher, feature.label.as_bytes());
            write_catalog_component(
                &mut hasher,
                feature
                    .description
                    .as_deref()
                    .unwrap_or_default()
                    .as_bytes(),
            );
            write_catalog_component(
                &mut hasher,
                match feature.kind {
                    SessionRuntimeFeatureKind::Toggle => b"toggle",
                    SessionRuntimeFeatureKind::Select => b"select",
                    SessionRuntimeFeatureKind::String => b"string",
                },
            );
            for (name, value) in [
                (b"current".as_slice(), feature.current_value.as_ref()),
                (b"default".as_slice(), feature.default_value.as_ref()),
            ] {
                write_catalog_component(&mut hasher, name);
                if let Some(value) = value {
                    write_catalog_component(&mut hasher, value.value.as_bytes());
                    write_catalog_component(
                        &mut hasher,
                        value.label.as_deref().unwrap_or_default().as_bytes(),
                    );
                }
            }
            for value in &feature.values {
                write_catalog_component(&mut hasher, b"value");
                write_catalog_component(&mut hasher, value.value.as_bytes());
                write_catalog_component(
                    &mut hasher,
                    value.label.as_deref().unwrap_or_default().as_bytes(),
                );
            }
        }
    }
    for component in extra_components {
        write_catalog_component(&mut hasher, b"extra");
        write_catalog_component(&mut hasher, component);
    }
    let digest = hasher.finalize();
    let mut revision = [0_u8; 8];
    revision.copy_from_slice(&digest[..8]);
    let revision = i64::from_be_bytes(revision) & i64::MAX;
    catalog.revision = if revision == 0 { 1 } else { revision };
}

fn write_catalog_component(hasher: &mut Sha256, value: &[u8]) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value);
}

/// Merges model evidence by source priority. Runtime values are attached only
/// when the caller supplies evidence explicitly associated with that model.
pub fn merge_model_catalog(
    session: impl IntoIterator<Item = SessionModelCatalogEntry>,
    probe: impl IntoIterator<Item = SessionModelCatalogEntry>,
    profile_models: impl IntoIterator<Item = String>,
    extensions: impl IntoIterator<Item = SessionModelCatalogEntry>,
) -> Vec<SessionModelCatalogEntry> {
    let mut merged = BTreeMap::<String, SessionModelCatalogEntry>::new();
    for (_source, entries) in [
        (
            SessionModelCatalogSource::Session,
            session.into_iter().collect::<Vec<_>>(),
        ),
        (
            SessionModelCatalogSource::Probe,
            probe.into_iter().collect::<Vec<_>>(),
        ),
        (
            SessionModelCatalogSource::Profile,
            profile_models
                .into_iter()
                .map(|model_id| SessionModelCatalogEntry {
                    model_id,
                    reasoning_efforts: Vec::new(),
                    default_reasoning_effort: None,
                    modes: Vec::new(),
                    options: Vec::new(),
                    runtime_options_complete: false,
                    source: SessionModelCatalogSource::Profile,
                })
                .collect(),
        ),
        (
            SessionModelCatalogSource::Extension,
            extensions.into_iter().collect(),
        ),
    ] {
        for mut entry in entries {
            let model_id = entry.model_id.trim();
            if model_id.is_empty() || model_id.len() > MAX_MODEL_ID_LEN {
                continue;
            }
            entry.model_id = model_id.to_string();
            entry
                .reasoning_efforts
                .sort_by(|left, right| left.value.cmp(&right.value));
            entry
                .reasoning_efforts
                .dedup_by(|left, right| left.value == right.value);
            match merged.get(&entry.model_id) {
                None => {
                    merged.insert(entry.model_id.clone(), entry);
                }
                Some(_) => {
                    let existing = merged
                        .get_mut(&entry.model_id)
                        .expect("catalog entry existence checked above");
                    if !existing.runtime_options_complete {
                        if existing.reasoning_efforts.is_empty()
                            && !entry.reasoning_efforts.is_empty()
                        {
                            existing.reasoning_efforts = entry.reasoning_efforts;
                            existing.default_reasoning_effort = entry.default_reasoning_effort;
                        }
                        if existing.modes.is_empty() && !entry.modes.is_empty() {
                            existing.modes = entry.modes;
                        }
                        if existing.options.is_empty() && !entry.options.is_empty() {
                            existing.options = entry.options;
                        }
                        existing.runtime_options_complete = entry.runtime_options_complete;
                    }
                }
            }
        }
    }
    merged.into_values().collect()
}

pub fn validate_model_value(value: &str) -> Result<String, &'static str> {
    let value = value.trim();
    if value.is_empty() {
        return Err("acp_session_config_model_empty");
    }
    if value.len() > MAX_MODEL_ID_LEN {
        return Err("acp_session_config_model_too_long");
    }
    Ok(value.to_string())
}

/// The ACP specification defines a small set of *standard* session-mode
/// identifiers that are spelled as fragment URIs under
/// `https://agentclientprotocol.com/protocol/session-modes#<slug>`. Copilot CLI
/// advertises exactly those, so the bare-identifier shape
/// [`validate_effort_value`] accepts is not sufficient for modes.
const ACP_STANDARD_SESSION_MODE_PREFIX: &str =
    "https://agentclientprotocol.com/protocol/session-modes#";

fn is_bare_option_identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

/// Session-mode ids accept both shapes an ACP Agent may advertise: a bare
/// identifier (`plan`, `agent-full-access`) and the specification's standard
/// mode URI. The URI form keeps its slug under the same charset, so a mode id
/// can never smuggle arbitrary text into the wire or into a canonical key.
pub fn validate_mode_value(value: &str) -> Result<String, &'static str> {
    let value = value.trim();
    if value.is_empty() {
        return Err("acp_session_config_mode_empty");
    }
    if value.len() > MAX_MODE_VALUE_LEN {
        return Err("acp_session_config_mode_invalid");
    }
    if is_bare_option_identifier(value) {
        return Ok(value.to_string());
    }
    if value
        .strip_prefix(ACP_STANDARD_SESSION_MODE_PREFIX)
        .is_some_and(is_bare_option_identifier)
    {
        return Ok(value.to_string());
    }
    Err("acp_session_config_mode_invalid")
}

pub fn validate_effort_value(value: &str) -> Result<String, &'static str> {
    let value = value.trim();
    if value.is_empty() {
        return Err("acp_session_config_effort_empty");
    }
    if value.len() > MAX_EFFORT_VALUE_LEN || !is_bare_option_identifier(value) {
        return Err("acp_session_config_effort_invalid");
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentAuthContextId, AgentModelDiscoverySource, ProviderConfiguredModel, ProviderKind,
        ProviderProfileStatus, ProviderSecretSetupState, ProviderSessionConfigOptionKind,
        ProviderSessionConfigValue, builtin_agent_definitions,
    };

    fn evidence(
        operation: AcpOperation,
        encoding: AcpWireEncoding,
        generation: i64,
    ) -> (AcpOperation, SessionConfigOperationEvidence) {
        (
            operation,
            SessionConfigOperationEvidence {
                support: CapabilitySupport::Supported,
                source: CapabilitySource::NegotiatedRuntime,
                encoding,
                stability: AcpOperationStability::CapabilityGated,
                compatibility_identity: "adapter=test@1".to_string(),
                activation_generation: generation,
            },
        )
    }

    fn option(id: &str, current: &str) -> ProviderSessionConfigOption {
        ProviderSessionConfigOption {
            id: id.to_string(),
            label: id.to_string(),
            category: None,
            description: None,
            kind: ProviderSessionConfigOptionKind::Select,
            current_value: Some(ProviderSessionConfigValue {
                value: current.to_string(),
                label: None,
            }),
            default_value: None,
            values: Vec::new(),
        }
    }

    fn catalog_option(
        id: &str,
        category: Option<&str>,
        kind: ProviderSessionConfigOptionKind,
        current: &str,
        values: &[(&str, &str)],
    ) -> ProviderSessionConfigOption {
        ProviderSessionConfigOption {
            id: id.to_string(),
            label: id.replace(['-', '_'], " "),
            category: category.map(ToString::to_string),
            description: Some(format!("Configure {id}")),
            kind,
            current_value: Some(ProviderSessionConfigValue {
                value: current.to_string(),
                label: None,
            }),
            default_value: None,
            values: values
                .iter()
                .map(|(value, label)| ProviderSessionConfigValue {
                    value: (*value).to_string(),
                    label: Some((*label).to_string()),
                })
                .collect(),
        }
    }

    fn parameterized_cursor_options() -> Vec<ProviderSessionConfigOption> {
        vec![
            catalog_option(
                "model",
                Some("model"),
                ProviderSessionConfigOptionKind::Select,
                "claude-opus-5",
                &[("claude-opus-5", "claude-opus-5")],
            ),
            catalog_option(
                "mode",
                Some("mode"),
                ProviderSessionConfigOptionKind::Select,
                "agent",
                &[("agent", "Agent"), ("plan", "Plan")],
            ),
            catalog_option(
                "thinking",
                Some("thought_level"),
                ProviderSessionConfigOptionKind::Select,
                "true",
                &[("false", "Off"), ("true", "On")],
            ),
            catalog_option(
                "effort",
                Some("thought_level"),
                ProviderSessionConfigOptionKind::Select,
                "high",
                &[
                    ("low", "Low"),
                    ("medium", "Medium"),
                    ("high", "High"),
                    ("xhigh", "XHigh"),
                ],
            ),
            catalog_option(
                "context",
                Some("model_config"),
                ProviderSessionConfigOptionKind::Select,
                "300k",
                &[("200k", "200k"), ("300k", "300k")],
            ),
            catalog_option(
                "fast",
                Some("model_config"),
                ProviderSessionConfigOptionKind::Select,
                "false",
                &[("false", "Off"), ("true", "On")],
            ),
        ]
    }

    fn cursor() -> AgentId {
        AgentId::parse("cursor").unwrap()
    }

    #[test]
    fn parameterized_cursor_options_promote_the_depth_scale_and_keep_the_rest() {
        let mut options = parameterized_cursor_options();
        normalize_parameterized_model_options(&cursor(), &mut options);

        let by_id = |id: &str| options.iter().find(|option| option.id == id).unwrap();
        assert_eq!(
            by_id("effort").category.as_deref(),
            Some(CANONICAL_REASONING_EFFORT)
        );
        for id in ["thinking", "context", "fast"] {
            assert_eq!(
                by_id(id).category.as_deref(),
                Some(CURSOR_MODEL_PARAMETER_CATEGORY),
                "{id} must stay a Session option"
            );
        }
        assert_eq!(by_id("model").category.as_deref(), Some("model"));

        let planner = SessionConfigPlanner::new(
            "adapter=cursor@1",
            1,
            BTreeMap::new(),
            BTreeMap::new(),
            options.clone(),
        );
        let reasoning_key = CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT).unwrap();
        let depth = planner.option_for_key(&reasoning_key).unwrap().unwrap();
        assert_eq!(depth.id, "effort");
        assert_eq!(
            planner
                .option_for_key(&CanonicalSessionConfigKey::parse("thinking").unwrap())
                .unwrap()
                .unwrap()
                .id,
            "thinking"
        );

        let features = runtime_features_from_options(&options);
        let feature_ids = features
            .iter()
            .map(|feature| feature.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(feature_ids, vec!["context", "fast", "thinking"]);

        let efforts = crate::runtime::extract_probe_reasoning_efforts(
            &serde_json::json!({ "configOptions": options }),
        );
        assert_eq!(
            efforts
                .iter()
                .map(|effort| effort.value.as_str())
                .collect::<Vec<_>>(),
            vec!["low", "medium", "high", "xhigh"],
            "the boolean thinking toggle must not leak into the depth scale"
        );
    }

    #[test]
    fn parameterized_cursor_reasoning_parameter_becomes_the_depth_scale() {
        let mut options = vec![
            catalog_option(
                "model",
                Some("model"),
                ProviderSessionConfigOptionKind::Select,
                "gpt-5.6-sol",
                &[("gpt-5.6-sol", "gpt-5.6-sol")],
            ),
            catalog_option(
                "reasoning",
                Some("thought_level"),
                ProviderSessionConfigOptionKind::Select,
                "medium",
                &[("low", "Low"), ("medium", "Medium"), ("high", "High")],
            ),
            catalog_option(
                "fast",
                Some("model_config"),
                ProviderSessionConfigOptionKind::Select,
                "false",
                &[("false", "Off"), ("true", "On")],
            ),
        ];
        normalize_parameterized_model_options(&cursor(), &mut options);

        let planner = SessionConfigPlanner::new(
            "adapter=cursor@1",
            1,
            BTreeMap::new(),
            BTreeMap::new(),
            options,
        );
        let reasoning_key = CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT).unwrap();
        assert_eq!(
            planner.option_for_key(&reasoning_key).unwrap().unwrap().id,
            "reasoning"
        );
    }

    #[test]
    fn parameterized_cursor_boolean_thinking_stays_a_session_option() {
        let mut options = vec![catalog_option(
            "thinking",
            Some("thought_level"),
            ProviderSessionConfigOptionKind::Select,
            "true",
            &[("false", "Off"), ("true", "On")],
        )];
        normalize_parameterized_model_options(&cursor(), &mut options);
        assert_eq!(
            options[0].category.as_deref(),
            Some(CURSOR_MODEL_PARAMETER_CATEGORY)
        );

        let planner = SessionConfigPlanner::new(
            "adapter=cursor@1",
            1,
            BTreeMap::new(),
            BTreeMap::new(),
            options.clone(),
        );
        let reasoning_key = CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT).unwrap();
        assert!(planner.option_for_key(&reasoning_key).unwrap().is_none());
        assert_eq!(
            runtime_features_from_options(&options)
                .iter()
                .map(|feature| feature.id.as_str())
                .collect::<Vec<_>>(),
            vec!["thinking"]
        );
    }

    #[test]
    fn parameterized_option_normalization_leaves_other_agents_untouched() {
        let original = parameterized_cursor_options();
        let mut options = original.clone();
        normalize_parameterized_model_options(&AgentId::parse("grok").unwrap(), &mut options);
        assert_eq!(options, original);
    }

    #[test]
    fn legacy_variant_model_names_collapse_to_the_bare_model() {
        assert_eq!(
            legacy_variant_model_name("claude-opus-5[thinking=true,context=300k]"),
            Some("claude-opus-5")
        );
        assert_eq!(legacy_variant_model_name("default[]"), Some("default"));
        assert_eq!(legacy_variant_model_name("claude-opus-5"), None);
        assert_eq!(legacy_variant_model_name("[]"), None);
        assert_eq!(legacy_variant_model_name("claude-opus-5[broken"), None);
    }

    #[test]
    fn agent_account_catalog_exposes_one_source_and_real_agent_default_selection() {
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id.as_str() == "codex")
            .unwrap();
        let mut agent = AgentSnapshotEntry::from_definition(&definition, None, None);
        agent.added = true;
        agent.enabled = true;
        agent.installed = true;
        agent.configured = true;
        agent.config_status = AgentConfigStatus::Configured;
        agent.runtime_status = AgentRuntimeStatus::Ready;
        let context = AgentAuthContext {
            id: AgentAuthContextId::new(),
            agent_id: agent.id.clone(),
            status: AgentAuthContextStatus::Authenticated,
            account_hint: Some("work account".to_string()),
            authenticated_via_method: Some("browser".to_string()),
            revision: 4,
            last_verified_at_ms: Some(10),
            created_at_ms: 1,
            updated_at_ms: 10,
            account_kind: None,
            plan_label: None,
            plan_tier: None,
            account_email: None,
            sign_in_expires_at_ms: None,
            verification_source: None,
        };
        let snapshot = AgentAuthModelCatalogSnapshot {
            auth_context_id: context.id.clone(),
            auth_context_revision: context.revision,
            runtime_fingerprint: "codex-runtime-v1".to_string(),
            discovery_source: AgentModelDiscoverySource::AgentDefault,
            status: AgentAuthModelCatalogStatus::AgentDefaultOnly,
            models: Vec::new(),
            runtime_options_complete: true,
            model_names_complete: true,
            default_reasoning_efforts: vec![SessionConfigValue {
                value: "high".to_string(),
                label: Some("High".to_string()),
            }],
            default_modes: vec![SessionConfigValue {
                value: "build".to_string(),
                label: Some("Build".to_string()),
            }],
            default_features: vec![SessionRuntimeFeature {
                id: "auto_apply".to_string(),
                label: "Auto apply".to_string(),
                description: None,
                kind: SessionRuntimeFeatureKind::Toggle,
                current_value: Some(SessionConfigValue {
                    value: "true".to_string(),
                    label: None,
                }),
                default_value: Some(SessionConfigValue {
                    value: "false".to_string(),
                    label: None,
                }),
                values: Vec::new(),
            }],
            last_success_at_ms: Some(10),
            last_attempt_at_ms: 10,
            last_error_code: None,
        };
        let mut catalog =
            build_runtime_option_catalog(&[agent.clone()], &[], &BTreeMap::new(), &BTreeMap::new());

        append_agent_account_runtime_options(&mut catalog, &agent, &context, Some(&snapshot), true);

        assert_eq!(catalog.auth_sources.len(), 1);
        let source = &catalog.auth_sources[0];
        assert_eq!(
            source.source,
            RuntimeAuthSource::agent_account(context.id.clone())
        );
        assert_eq!(source.auth_source_revision, context.revision);
        assert_eq!(
            source.availability,
            RuntimeAuthSourceAvailability::Available
        );
        assert_eq!(source.account_hint.as_deref(), Some("work account"));
        // The runtime writes one name for every client, and writes it in
        // English; a client that renders a locale names the account itself from
        // the kind, and the hint it was told here.
        assert_eq!(source.label, vibex_core::AGENT_ACCOUNT_LABEL);
        assert_eq!(
            catalog.options[0].auth_source_label,
            vibex_core::AGENT_ACCOUNT_LABEL
        );
        assert!(
            source
                .supported_actions
                .contains(&RuntimeAuthSourceAction::Logout)
        );
        assert_eq!(catalog.options.len(), 1);
        assert_eq!(catalog.options[0].selection.auth_source, source.source);
        assert_eq!(
            catalog.options[0].selection.model,
            RuntimeModelSelection::AgentDefault
        );
        assert_eq!(
            catalog.options[0].model_label,
            "Selected automatically by Agent"
        );
        assert_eq!(catalog.options[0].reasoning_efforts[0].value, "high");
        assert_eq!(catalog.options[0].modes[0].value, "build");
        assert_eq!(catalog.options[0].features[0].id, "auto_apply");
        assert_eq!(
            catalog.options[0]
                .selection
                .config_values
                .get("auto_apply")
                .map(String::as_str),
            Some("true")
        );

        let mut signed_out = context;
        signed_out.status = AgentAuthContextStatus::AuthenticationRequired;
        let mut signed_out_catalog =
            build_runtime_option_catalog(&[agent.clone()], &[], &BTreeMap::new(), &BTreeMap::new());
        append_agent_account_runtime_options(
            &mut signed_out_catalog,
            &agent,
            &signed_out,
            None,
            true,
        );
        assert_eq!(signed_out_catalog.auth_sources.len(), 1);
        assert_eq!(
            signed_out_catalog.auth_sources[0].availability,
            RuntimeAuthSourceAvailability::RequiresAuthentication
        );
        assert!(signed_out_catalog.options.is_empty());
    }

    #[test]
    fn aliases_are_exact_and_ambiguous_aliases_fail_closed() {
        let aliases = BTreeMap::from([(
            CANONICAL_REASONING_EFFORT.to_string(),
            vec!["effort".to_string(), "thinking-level".to_string()],
        )]);
        assert_eq!(
            resolve_canonical_option_key("thinking_level", &aliases)
                .unwrap()
                .as_str(),
            CANONICAL_REASONING_EFFORT
        );
        let ambiguous = BTreeMap::from([
            (CANONICAL_MODEL.to_string(), vec!["choice".to_string()]),
            (
                CANONICAL_REASONING_EFFORT.to_string(),
                vec!["choice".to_string()],
            ),
        ]);
        assert!(matches!(
            resolve_canonical_option_key("choice", &ambiguous),
            Err(CanonicalKeyError::Ambiguous(_))
        ));
        let reserved_collision = BTreeMap::from([(
            CANONICAL_REASONING_EFFORT.to_string(),
            vec![CANONICAL_MODEL.to_string()],
        )]);
        assert!(matches!(
            resolve_canonical_option_key(CANONICAL_MODEL, &reserved_collision),
            Err(CanonicalKeyError::Ambiguous(_))
        ));
    }

    /// Kimi Code's `thinking` select is a depth control, not a generic toggle.
    ///
    /// It publishes `thinking` (`off`/`on`) in the `thought_level` category and
    /// ships no Registry alias. The probe already read that category as
    /// reasoning effort and offered both levels to the composer, while the
    /// planner read the option as generic — so a level the catalogue offered
    /// could never be applied. The apply loop dropped the field, the durable
    /// selection kept it, and every dispatch was refused with
    /// `message_submission_runtime_binding_mismatch`.
    #[test]
    fn a_depth_category_is_the_reasoning_dimension() {
        let planner = SessionConfigPlanner::new(
            "adapter=kimi@2.2.0",
            1,
            BTreeMap::new(),
            BTreeMap::new(),
            vec![catalog_option(
                "thinking",
                Some("thought_level"),
                ProviderSessionConfigOptionKind::Select,
                "on",
                &[("off", "Thinking Off"), ("on", "Thinking On")],
            )],
        );
        let reasoning_key = CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT).unwrap();
        let option = planner.option_for_key(&reasoning_key).unwrap().unwrap();
        assert_eq!(option.id, "thinking");
        assert!(planner.advertises_reasoning_effort());
        assert!(planner.reasoning_effort_value_is_advertised("on"));

        // A Boolean switch cannot carry a level, so it stays generic: a
        // `thinking` toggle must not become a depth dimension.
        let toggle = catalog_option(
            "thinking",
            Some("thought_level"),
            ProviderSessionConfigOptionKind::Boolean,
            "true",
            &[],
        );
        let planner = SessionConfigPlanner::new(
            "adapter=kimi@2.2.0",
            1,
            BTreeMap::new(),
            BTreeMap::new(),
            vec![toggle],
        );
        assert!(
            planner.option_for_key(&reasoning_key).unwrap().is_none(),
            "a Boolean toggle is not a reasoning depth"
        );
        assert!(!planner.advertises_reasoning_effort());
    }

    #[test]
    fn registered_category_maps_future_option_ids_and_conflicts_fail_closed() {
        let aliases = BTreeMap::from([
            (CANONICAL_MODEL.to_string(), vec!["model".to_string()]),
            (
                CANONICAL_REASONING_EFFORT.to_string(),
                vec!["effort".to_string(), "thought_level".to_string()],
            ),
        ]);
        let mut future_effort = option("adaptive_effort_v2", "high");
        future_effort.category = Some("thought_level".to_string());
        let planner = SessionConfigPlanner::new(
            "adapter=test@2",
            1,
            aliases.clone(),
            BTreeMap::new(),
            vec![future_effort],
        );
        let reasoning_key = CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT).unwrap();
        assert_eq!(
            planner.option_for_key(&reasoning_key).unwrap().unwrap().id,
            "adaptive_effort_v2"
        );

        let mut conflicting = option(CANONICAL_MODEL, "model-1");
        conflicting.category = Some("thought_level".to_string());
        let planner = SessionConfigPlanner::new(
            "adapter=test@2",
            1,
            aliases,
            BTreeMap::new(),
            vec![conflicting],
        );
        assert!(matches!(
            planner.option_for_key(&reasoning_key),
            Err(CanonicalKeyError::Ambiguous(_))
        ));
    }

    #[test]
    fn grok_mode_efforts_use_session_set_mode() {
        let options = ["xhigh", "high", "medium", "low"]
            .into_iter()
            .map(|id| {
                let mut option = option(id, id);
                option.category = Some("mode".to_string());
                option.label = id.to_string();
                option
            })
            .collect();
        let planner = SessionConfigPlanner::new(
            "adapter=test@1",
            1,
            BTreeMap::new(),
            BTreeMap::new(),
            options,
        )
        .with_reasoning_effort_mode_bridge();
        let request = SessionConfigFieldRequest {
            key: CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT).unwrap(),
            kind: SessionConfigFieldKind::ReasoningEffort,
            value: "low".to_string(),
        };

        assert!(planner.reasoning_effort_value_is_advertised("low"));
        assert!(matches!(
            planner.plan(&request).unwrap(),
            SessionConfigPlan::Live {
                operation: AcpOperation::SessionSetMode,
                encoding: AcpWireEncoding::Typed,
                ..
            }
        ));
    }

    #[test]
    fn unaliased_effort_option_id_is_plannable_for_catalog_agents() {
        // Catalog-only agents such as deepseek-harness advertise the
        // reasoning-effort control as `effort` but ship no Registry descriptor,
        // so no alias exists. The probe/catalog read path already treats
        // `effort` as reasoning effort; the planner must resolve it the same
        // way or the UI offers an effort that can never be applied.
        let options = vec![option("effort", "high")];
        let operations = BTreeMap::from([evidence(
            AcpOperation::SessionSetConfigOption,
            AcpWireEncoding::VersionedRaw,
            1,
        )]);
        let planner =
            SessionConfigPlanner::new("adapter=test@1", 1, BTreeMap::new(), operations, options);
        let reasoning_key = CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT).unwrap();
        assert_eq!(
            planner.option_for_key(&reasoning_key).unwrap().unwrap().id,
            "effort"
        );
        let request = SessionConfigFieldRequest {
            key: reasoning_key,
            kind: SessionConfigFieldKind::ReasoningEffort,
            value: "low".to_string(),
        };
        match planner.plan(&request).unwrap() {
            SessionConfigPlan::Live {
                operation,
                option_id,
                ..
            } => {
                assert_eq!(operation, AcpOperation::SessionSetConfigOption);
                assert_eq!(option_id.as_deref(), Some("effort"));
            }
            _ => panic!("expected a live reasoning-effort plan for the `effort` option"),
        }
    }

    #[test]
    fn explicit_model_option_wins_over_other_controls_in_the_model_category() {
        let aliases = BTreeMap::from([(CANONICAL_MODEL.to_string(), vec!["model".to_string()])]);
        let provider = catalog_option(
            "provider",
            Some(CANONICAL_MODEL),
            ProviderSessionConfigOptionKind::Select,
            "cline",
            &[("cline", "Cline"), ("cline-pass", "ClinePass")],
        );
        let model = catalog_option(
            CANONICAL_MODEL,
            Some(CANONICAL_MODEL),
            ProviderSessionConfigOptionKind::Select,
            "anthropic/claude-sonnet-4",
            &[("anthropic/claude-sonnet-4", "Sonnet")],
        );
        let planner = SessionConfigPlanner::new(
            "adapter=cline@3.0.53",
            1,
            aliases,
            BTreeMap::new(),
            vec![provider, model],
        );
        let model_key = CanonicalSessionConfigKey::parse(CANONICAL_MODEL).unwrap();
        let provider_key = CanonicalSessionConfigKey::parse("provider").unwrap();

        assert_eq!(
            planner.option_for_key(&model_key).unwrap().unwrap().id,
            CANONICAL_MODEL
        );
        assert_eq!(
            planner.option_for_key(&provider_key).unwrap().unwrap().id,
            "provider"
        );
    }

    #[test]
    fn planner_uses_typed_then_raw_then_model_option() {
        let aliases = BTreeMap::from([(CANONICAL_MODEL.to_string(), vec!["model".to_string()])]);
        let operations = BTreeMap::from([evidence(
            AcpOperation::SessionSetModel,
            AcpWireEncoding::VersionedRaw,
            3,
        )]);
        let planner = SessionConfigPlanner::new(
            "adapter=test@1",
            3,
            aliases,
            operations,
            vec![option("model", "m1")],
        );
        let key = CanonicalSessionConfigKey::parse(CANONICAL_MODEL).unwrap();
        let plan = planner
            .plan(&SessionConfigFieldRequest {
                key,
                kind: SessionConfigFieldKind::Model,
                value: "m2".to_string(),
            })
            .unwrap();
        assert!(matches!(
            plan,
            SessionConfigPlan::Live {
                operation: AcpOperation::SessionSetModel,
                encoding: AcpWireEncoding::VersionedRaw,
                ..
            }
        ));
    }

    #[test]
    fn capability_negative_downgrades_only_to_explicit_raw_candidate() {
        let typed = evidence(AcpOperation::SessionSetModel, AcpWireEncoding::Typed, 3);
        let raw = evidence(
            AcpOperation::SessionSetModel,
            AcpWireEncoding::VersionedRaw,
            3,
        );
        let planner = SessionConfigPlanner::new(
            "adapter=test@1",
            3,
            BTreeMap::new(),
            BTreeMap::from([typed]),
            Vec::new(),
        )
        .with_operation_fallback(raw.0, raw.1);
        let request = SessionConfigFieldRequest {
            key: CanonicalSessionConfigKey::parse(CANONICAL_MODEL).unwrap(),
            kind: SessionConfigFieldKind::Model,
            value: "m2".to_string(),
        };
        assert!(matches!(
            planner.plan(&request).unwrap(),
            SessionConfigPlan::Live {
                encoding: AcpWireEncoding::Typed,
                ..
            }
        ));
        assert!(matches!(
            planner.plan_after_capability_negative(&request).unwrap(),
            SessionConfigPlan::Live {
                encoding: AcpWireEncoding::VersionedRaw,
                ..
            }
        ));
    }

    #[test]
    fn config_option_capability_negative_uses_versioned_raw_fallback() {
        let typed = evidence(
            AcpOperation::SessionSetConfigOption,
            AcpWireEncoding::Typed,
            3,
        );
        let raw = evidence(
            AcpOperation::SessionSetConfigOption,
            AcpWireEncoding::VersionedRaw,
            3,
        );
        let planner = SessionConfigPlanner::new(
            "adapter=test@1",
            3,
            BTreeMap::new(),
            BTreeMap::from([typed]),
            vec![option("approval_mode", "ask")],
        )
        .with_operation_fallback(raw.0, raw.1);
        let request = SessionConfigFieldRequest {
            key: CanonicalSessionConfigKey::parse(CANONICAL_APPROVAL_MODE).unwrap(),
            kind: SessionConfigFieldKind::Generic,
            value: "always".to_string(),
        };
        assert!(matches!(
            planner.plan_after_capability_negative(&request).unwrap(),
            SessionConfigPlan::Live {
                encoding: AcpWireEncoding::VersionedRaw,
                ..
            }
        ));
    }

    #[test]
    fn startup_projection_wins_over_advertised_live_model_operation() {
        let planner = SessionConfigPlanner::new(
            "adapter=test@1",
            3,
            BTreeMap::new(),
            BTreeMap::from([evidence(
                AcpOperation::SessionSetModel,
                AcpWireEncoding::VersionedRaw,
                3,
            )]),
            Vec::new(),
        )
        .with_startup_projection(CANONICAL_MODEL);
        let request = SessionConfigFieldRequest {
            key: CanonicalSessionConfigKey::parse(CANONICAL_MODEL).unwrap(),
            kind: SessionConfigFieldKind::Model,
            value: "provider-model-outside-catalog".to_string(),
        };

        assert_eq!(
            planner.plan(&request).unwrap(),
            SessionConfigPlan::RestartAndResume
        );
    }

    #[test]
    fn extension_capability_negative_does_not_retry_same_extension() {
        let planner = SessionConfigPlanner::new(
            "adapter=test@1",
            3,
            BTreeMap::new(),
            BTreeMap::new(),
            Vec::new(),
        )
        .with_extension(
            CANONICAL_MODEL,
            SessionConfigExtension {
                id: "vendor-model".to_string(),
                operation: AcpOperation::SessionSetModel,
            },
        )
        .with_startup_projection(CANONICAL_MODEL);
        let request = SessionConfigFieldRequest {
            key: CanonicalSessionConfigKey::parse(CANONICAL_MODEL).unwrap(),
            kind: SessionConfigFieldKind::Model,
            value: "model-b".to_string(),
        };
        assert!(matches!(
            planner.plan_after_capability_negative(&request).unwrap(),
            SessionConfigPlan::RestartAndResume
        ));
    }

    #[test]
    fn planner_does_not_use_stale_generation_evidence() {
        let operations = BTreeMap::from([evidence(
            AcpOperation::SessionSetMode,
            AcpWireEncoding::Typed,
            1,
        )]);
        let planner =
            SessionConfigPlanner::new("adapter=test@1", 2, BTreeMap::new(), operations, Vec::new());
        let key = CanonicalSessionConfigKey::parse("mode").unwrap();
        assert_eq!(
            planner
                .plan(&SessionConfigFieldRequest {
                    key,
                    kind: SessionConfigFieldKind::Mode,
                    value: "build".to_string(),
                })
                .unwrap(),
            SessionConfigPlan::Unavailable
        );
    }

    #[test]
    fn field_order_puts_model_before_effort_and_generic_keys_are_sorted() {
        let model = |key: &str, kind| SessionConfigFieldRequest {
            key: CanonicalSessionConfigKey::parse(key).unwrap(),
            kind,
            value: "v".to_string(),
        };
        let ordered = SessionConfigPlanner::ordered_fields([
            model(CANONICAL_SANDBOX_MODE, SessionConfigFieldKind::Generic),
            model(
                CANONICAL_REASONING_EFFORT,
                SessionConfigFieldKind::ReasoningEffort,
            ),
            model(CANONICAL_MODEL, SessionConfigFieldKind::Model),
            model("approval_mode", SessionConfigFieldKind::Generic),
        ]);
        assert_eq!(ordered[0].kind, SessionConfigFieldKind::Model);
        assert_eq!(ordered[1].kind, SessionConfigFieldKind::ReasoningEffort);
        assert_eq!(ordered[2].key.as_str(), CANONICAL_APPROVAL_MODE);
        assert_eq!(ordered[3].key.as_str(), CANONICAL_SANDBOX_MODE);
    }

    #[test]
    fn catalog_never_fabricates_effort_for_profile_models() {
        let catalog = merge_model_catalog(
            Vec::new(),
            Vec::new(),
            vec!["model-a".to_string(), "model-a".to_string()],
            Vec::new(),
        );
        assert_eq!(catalog.len(), 1);
        assert!(catalog[0].reasoning_efforts.is_empty());
        assert_eq!(catalog[0].default_reasoning_effort, None);
    }

    #[test]
    fn catalog_keeps_higher_priority_source_when_lower_source_adds_effort() {
        let catalog = merge_model_catalog(
            vec![SessionModelCatalogEntry {
                model_id: "model-a".to_string(),
                reasoning_efforts: Vec::new(),
                default_reasoning_effort: None,
                modes: Vec::new(),
                options: Vec::new(),
                runtime_options_complete: false,
                source: SessionModelCatalogSource::Session,
            }],
            Vec::new(),
            Vec::new(),
            vec![SessionModelCatalogEntry {
                model_id: "model-a".to_string(),
                reasoning_efforts: vec![AgentReasoningEffort {
                    value: "high".to_string(),
                    description: None,
                }],
                default_reasoning_effort: Some("high".to_string()),
                modes: Vec::new(),
                options: Vec::new(),
                runtime_options_complete: false,
                source: SessionModelCatalogSource::Extension,
            }],
        );
        assert_eq!(catalog[0].source, SessionModelCatalogSource::Session);
        assert_eq!(catalog[0].reasoning_efforts[0].value, "high");
    }

    #[test]
    fn complete_model_evidence_keeps_empty_runtime_options() {
        let catalog = merge_model_catalog(
            vec![SessionModelCatalogEntry {
                model_id: "model-a".to_string(),
                reasoning_efforts: Vec::new(),
                default_reasoning_effort: None,
                modes: Vec::new(),
                options: Vec::new(),
                runtime_options_complete: true,
                source: SessionModelCatalogSource::Session,
            }],
            Vec::new(),
            Vec::new(),
            vec![SessionModelCatalogEntry {
                model_id: "model-a".to_string(),
                reasoning_efforts: vec![AgentReasoningEffort {
                    value: "high".to_string(),
                    description: None,
                }],
                default_reasoning_effort: Some("high".to_string()),
                modes: Vec::new(),
                options: Vec::new(),
                runtime_options_complete: false,
                source: SessionModelCatalogSource::Extension,
            }],
        );

        assert!(catalog[0].reasoning_efforts.is_empty());
        assert!(catalog[0].runtime_options_complete);
    }

    #[test]
    fn agent_level_runtime_catalog_takes_models_only_from_provider_profiles() {
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id.as_str() == "claude")
            .unwrap();
        let mut agent = AgentSnapshotEntry::from_definition(&definition, None, None);
        agent.added = true;
        agent.enabled = true;
        agent.config_status = AgentConfigStatus::Configured;
        agent.runtime_status = AgentRuntimeStatus::Ready;
        agent.models = vec!["discovered-agent-model".to_string()];
        let profile = ProviderProfileSummary {
            id: vibex_core::ProviderProfileId::new(),
            agent_id: agent.id.clone(),
            kind: ProviderKind::Acp,
            display_name: "Claude".to_string(),
            status: ProviderProfileStatus::Enabled,
            account_alias: None,
            default_model: None,
            configured_models: Vec::new(),
            secret_setup_state: ProviderSecretSetupState::Available,
            updated_at_ms: 1,
            launch_revision: 1,
        };

        let catalog = build_runtime_option_catalog_for_agents(
            &[agent],
            &[profile],
            &BTreeMap::new(),
            &BTreeMap::new(),
        );

        assert!(catalog.options.is_empty());
    }

    #[test]
    fn runtime_option_catalog_is_enabled_redacted_and_deterministic() {
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id.as_str() == "codex")
            .unwrap();
        let mut agent = AgentSnapshotEntry::from_definition(&definition, None, None);
        agent.added = true;
        agent.enabled = true;
        agent.configured = true;
        agent.config_status = AgentConfigStatus::Configured;
        agent.runtime_status = AgentRuntimeStatus::Ready;
        let profile_id = vibex_core::ProviderProfileId::new();
        let profile = ProviderProfileSummary {
            id: profile_id.clone(),
            agent_id: agent.id.clone(),
            kind: ProviderKind::Acp,
            display_name: "Work profile".to_string(),
            status: ProviderProfileStatus::Enabled,
            account_alias: Some("work".to_string()),
            default_model: Some("gpt-5".to_string()),
            configured_models: vec![
                ProviderConfiguredModel {
                    id: "gpt-5".to_string(),
                    display_name: Some("GPT-5".to_string()),
                    enabled: true,
                    wire_api: None,
                    capabilities: Default::default(),
                },
                ProviderConfiguredModel {
                    id: "disabled".to_string(),
                    display_name: None,
                    enabled: false,
                    wire_api: None,
                    capabilities: Default::default(),
                },
            ],
            secret_setup_state: ProviderSecretSetupState::Available,
            updated_at_ms: 123,
            launch_revision: 123,
        };
        let evidence = BTreeMap::from([(
            profile_id,
            RuntimeOptionCatalogProfileEvidence {
                models: vec![SessionModelCatalogEntry {
                    model_id: "gpt-5".to_string(),
                    reasoning_efforts: vec![AgentReasoningEffort {
                        value: "high".to_string(),
                        description: Some("High".to_string()),
                    }],
                    default_reasoning_effort: Some("high".to_string()),
                    modes: Vec::new(),
                    options: Vec::new(),
                    runtime_options_complete: false,
                    source: SessionModelCatalogSource::Session,
                }],
                modes: vec![ProviderSessionConfigValue {
                    value: "build".to_string(),
                    label: Some("Build".to_string()),
                }],
                reasoning_efforts: Vec::new(),
                options: vec![
                    catalog_option(
                        "model",
                        Some("model"),
                        ProviderSessionConfigOptionKind::Select,
                        "gpt-5",
                        &[("gpt-5", "GPT-5")],
                    ),
                    catalog_option(
                        "thinking-level",
                        Some("thought_level"),
                        ProviderSessionConfigOptionKind::Select,
                        "high",
                        &[("high", "High")],
                    ),
                    catalog_option(
                        "auto-apply",
                        None,
                        ProviderSessionConfigOptionKind::Boolean,
                        "true",
                        &[],
                    ),
                    catalog_option(
                        CANONICAL_APPROVAL_MODE,
                        None,
                        ProviderSessionConfigOptionKind::Select,
                        "ask",
                        &[("ask", "Ask"), ("auto", "Automatic")],
                    ),
                ],
                // A failed Agent-level probe must not hide an explicitly
                // configured Provider Profile model.
                temporarily_unavailable: true,
            },
        )]);

        let first = build_runtime_option_catalog(
            std::slice::from_ref(&agent),
            std::slice::from_ref(&profile),
            &evidence,
            &BTreeMap::new(),
        );
        let second = build_runtime_option_catalog(
            std::slice::from_ref(&agent),
            std::slice::from_ref(&profile),
            &evidence,
            &BTreeMap::new(),
        );
        assert_eq!(first, second);
        assert_eq!(first.options.len(), 1);
        assert_eq!(first.options[0].selection.model_id(), Some("gpt-5"));
        assert_eq!(
            first.options[0].availability,
            RuntimeOptionAvailability::Available
        );
        assert_eq!(first.options[0].reasoning_efforts[0].value, "high");
        assert_eq!(first.options[0].modes[0].value, "build");
        assert_eq!(first.options[0].features.len(), 2);
        assert!(
            first.options[0]
                .features
                .iter()
                .any(|feature| feature.id == "auto_apply"
                    && feature.kind == SessionRuntimeFeatureKind::Toggle)
        );
        assert!(
            first.options[0]
                .features
                .iter()
                .any(|feature| feature.id == CANONICAL_APPROVAL_MODE
                    && feature.kind == SessionRuntimeFeatureKind::Select)
        );
        assert_eq!(
            first.options[0]
                .selection
                .config_values
                .get("auto_apply")
                .map(String::as_str),
            Some("true")
        );
        assert!(
            first.options[0]
                .features
                .iter()
                .all(|feature| feature.id != "model" && feature.id != "thinking_level")
        );
        let mut changed_evidence = evidence.clone();
        changed_evidence
            .values_mut()
            .next()
            .unwrap()
            .options
            .iter_mut()
            .find(|option| option.id == "auto-apply")
            .unwrap()
            .current_value = Some(ProviderSessionConfigValue {
            value: "false".to_string(),
            label: None,
        });
        let changed =
            build_runtime_option_catalog(&[agent], &[profile], &changed_evidence, &BTreeMap::new());
        assert_ne!(first.revision, changed.revision);
        let json = serde_json::to_string(&first).unwrap();
        for forbidden in ["adapter", "nativeSession", "accountAlias", "secret"] {
            assert!(!json.contains(forbidden), "catalog leaked {forbidden}");
        }
    }

    #[test]
    fn runtime_option_catalog_does_not_fabricate_effort_or_include_disabled_rows() {
        let definitions = builtin_agent_definitions();
        let definition = definitions
            .iter()
            .find(|definition| definition.id.as_str() == "claude")
            .unwrap();
        let mut agent = AgentSnapshotEntry::from_definition(definition, None, None);
        agent.added = true;
        agent.enabled = true;
        agent.config_status = AgentConfigStatus::Configured;
        agent.runtime_status = AgentRuntimeStatus::Ready;
        let profile = ProviderProfileSummary {
            id: vibex_core::ProviderProfileId::new(),
            agent_id: agent.id.clone(),
            kind: ProviderKind::Acp,
            display_name: "Claude".to_string(),
            status: ProviderProfileStatus::Enabled,
            account_alias: None,
            default_model: None,
            configured_models: vec![ProviderConfiguredModel {
                id: "sonnet".to_string(),
                display_name: None,
                enabled: true,
                wire_api: None,
                capabilities: Default::default(),
            }],
            secret_setup_state: ProviderSecretSetupState::Available,
            updated_at_ms: 1,
            launch_revision: 1,
        };
        let catalog = build_runtime_option_catalog(
            &[agent.clone()],
            std::slice::from_ref(&profile),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert_eq!(catalog.options.len(), 1);
        assert!(catalog.options[0].reasoning_efforts.is_empty());
        assert!(catalog.options[0].modes.is_empty());

        let mut native_config_profile = profile.clone();
        native_config_profile.id = vibex_core::ProviderProfileId::new();
        native_config_profile.kind = ProviderKind::Claude;
        let catalog = build_runtime_option_catalog(
            &[agent.clone()],
            &[profile.clone(), native_config_profile],
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert_eq!(catalog.options.len(), 1);

        agent.enabled = false;
        assert!(
            build_runtime_option_catalog(&[agent], &[profile], &BTreeMap::new(), &BTreeMap::new())
                .options
                .is_empty()
        );
    }

    #[test]
    fn configured_model_does_not_inherit_session_global_runtime_options() {
        let definitions = builtin_agent_definitions();
        let definition = definitions
            .iter()
            .find(|definition| definition.id.as_str() == "grok")
            .unwrap();
        let mut agent = AgentSnapshotEntry::from_definition(definition, None, None);
        agent.added = true;
        agent.enabled = true;
        agent.config_status = AgentConfigStatus::Configured;
        agent.runtime_status = AgentRuntimeStatus::Ready;
        let profile = ProviderProfileSummary {
            id: vibex_core::ProviderProfileId::new(),
            agent_id: agent.id.clone(),
            kind: ProviderKind::Acp,
            display_name: "Grok Provider".to_string(),
            status: ProviderProfileStatus::Enabled,
            account_alias: None,
            default_model: Some("gpt-5.6-sol".to_string()),
            configured_models: vec![ProviderConfiguredModel {
                id: "gpt-5.6-sol".to_string(),
                display_name: None,
                enabled: true,
                wire_api: None,
                capabilities: Default::default(),
            }],
            secret_setup_state: ProviderSecretSetupState::Available,
            updated_at_ms: 1,
            launch_revision: 1,
        };
        let evidence = BTreeMap::from([(
            profile.id.clone(),
            RuntimeOptionCatalogProfileEvidence {
                reasoning_efforts: vec![AgentReasoningEffort {
                    value: "low".to_string(),
                    description: None,
                }],
                modes: vec![ProviderSessionConfigValue {
                    value: "plan".to_string(),
                    label: Some("Plan".to_string()),
                }],
                options: vec![catalog_option(
                    "permission-mode",
                    None,
                    ProviderSessionConfigOptionKind::Select,
                    "ask",
                    &[("ask", "Ask"), ("auto", "Automatic")],
                )],
                ..Default::default()
            },
        )]);

        let catalog =
            build_runtime_option_catalog(&[agent], &[profile], &evidence, &BTreeMap::new());

        assert_eq!(catalog.options.len(), 1);
        assert!(catalog.options[0].reasoning_efforts.is_empty());
        assert!(catalog.options[0].modes.is_empty());
        assert!(catalog.options[0].features.is_empty());
        assert!(catalog.options[0].selection.config_values.is_empty());
    }

    #[test]
    fn runtime_option_catalog_uses_probe_models_only_without_explicit_configuration() {
        let definitions = builtin_agent_definitions();
        let definition = definitions
            .iter()
            .find(|definition| definition.id.as_str() == "claude")
            .unwrap();
        let mut agent = AgentSnapshotEntry::from_definition(definition, None, None);
        agent.added = true;
        agent.enabled = true;
        agent.config_status = AgentConfigStatus::Configured;
        agent.runtime_status = AgentRuntimeStatus::Ready;
        let profile = ProviderProfileSummary {
            id: vibex_core::ProviderProfileId::new(),
            agent_id: agent.id.clone(),
            kind: ProviderKind::Acp,
            display_name: "Claude".to_string(),
            status: ProviderProfileStatus::Enabled,
            account_alias: None,
            default_model: None,
            configured_models: Vec::new(),
            secret_setup_state: ProviderSecretSetupState::Available,
            updated_at_ms: 1,
            launch_revision: 1,
        };
        let evidence = BTreeMap::from([(
            profile.id.clone(),
            RuntimeOptionCatalogProfileEvidence {
                models: vec![SessionModelCatalogEntry {
                    model_id: "sonnet".to_string(),
                    reasoning_efforts: vec![AgentReasoningEffort {
                        value: "high".to_string(),
                        description: Some("High".to_string()),
                    }],
                    default_reasoning_effort: Some("high".to_string()),
                    modes: Vec::new(),
                    options: Vec::new(),
                    runtime_options_complete: false,
                    source: SessionModelCatalogSource::Probe,
                }],
                modes: vec![ProviderSessionConfigValue {
                    value: "plan".to_string(),
                    label: Some("Plan".to_string()),
                }],
                reasoning_efforts: Vec::new(),
                options: vec![catalog_option(
                    "fast-mode",
                    Some("model_config"),
                    ProviderSessionConfigOptionKind::Select,
                    "off",
                    &[("off", "Off"), ("on", "On")],
                )],
                temporarily_unavailable: false,
            },
        )]);

        let catalog = build_runtime_option_catalog(
            std::slice::from_ref(&agent),
            std::slice::from_ref(&profile),
            &evidence,
            &BTreeMap::new(),
        );
        assert_eq!(catalog.options.len(), 1);
        assert_eq!(catalog.options[0].selection.model_id(), Some("sonnet"));
        assert_eq!(catalog.options[0].reasoning_efforts[0].value, "high");
        assert_eq!(catalog.options[0].modes[0].value, "plan");
        assert_eq!(catalog.options[0].features[0].id, "fast_mode");

        let mut explicitly_disabled = profile;
        explicitly_disabled.configured_models = vec![ProviderConfiguredModel {
            id: "sonnet".to_string(),
            display_name: None,
            enabled: false,
            wire_api: None,
            capabilities: Default::default(),
        }];
        assert!(
            build_runtime_option_catalog(
                &[agent],
                &[explicitly_disabled],
                &evidence,
                &BTreeMap::new(),
            )
            .options
            .is_empty()
        );
    }

    /// Copilot CLI advertises the ACP specification's standard session-mode
    /// URIs. The bare-identifier charset that guards reasoning-effort values
    /// rejects them, so modes need their own acceptance shape — otherwise the
    /// mode never reaches the wire and session creation fails outright.
    #[test]
    fn mode_values_accept_standard_acp_mode_uris_but_not_arbitrary_text() {
        for value in [
            "plan",
            "agent-full-access",
            "https://agentclientprotocol.com/protocol/session-modes#agent",
            "https://agentclientprotocol.com/protocol/session-modes#autopilot",
        ] {
            assert_eq!(validate_mode_value(value).as_deref(), Ok(value));
        }
        for value in [
            "",
            "   ",
            "https://example.com/session-modes#agent",
            "https://agentclientprotocol.com/protocol/session-modes#a/b",
            "https://agentclientprotocol.com/protocol/session-modes#",
            "mode with spaces",
        ] {
            assert!(
                validate_mode_value(value).is_err(),
                "{value:?} must not pass mode validation"
            );
        }
        // Reasoning effort keeps the stricter bare-identifier shape.
        assert!(
            validate_effort_value("https://agentclientprotocol.com/protocol/session-modes#agent")
                .is_err()
        );
    }

    /// The runtime option catalog is what the mode picker renders. Dropping the
    /// URI form here would leave Copilot sessions with an empty mode list.
    #[test]
    fn catalog_modes_keep_standard_acp_mode_uris() {
        let modes = catalog_modes_from_values(
            vec![
                ProviderSessionConfigValue {
                    value: "https://agentclientprotocol.com/protocol/session-modes#agent"
                        .to_string(),
                    label: Some("Agent".to_string()),
                },
                ProviderSessionConfigValue {
                    value: "not a mode".to_string(),
                    label: None,
                },
            ],
            &AgentId::parse("copilot").unwrap(),
        );
        assert_eq!(
            modes
                .iter()
                .map(|mode| mode.value.as_str())
                .collect::<Vec<_>>(),
            vec!["https://agentclientprotocol.com/protocol/session-modes#agent"]
        );
    }
}

#[cfg(test)]
mod route_catalog_tests {
    use super::*;
    use vibex_core::{
        ProviderConfiguredModel, ProviderModelCapabilities, ProviderModelReasoningEfforts,
        ProviderReasoningEffortLevel, builtin_agent_definitions,
    };

    fn agent(id: &str) -> AgentSnapshotEntry {
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id.as_str() == id)
            .unwrap();
        let mut agent = AgentSnapshotEntry::from_definition(&definition, None, None);
        agent.added = true;
        agent.enabled = true;
        agent.installed = true;
        agent.configured = true;
        agent.config_status = AgentConfigStatus::Configured;
        agent.runtime_status = AgentRuntimeStatus::Ready;
        agent
    }

    fn gateway_profile(
        agent_id: &str,
        configured_models: Vec<ProviderConfiguredModel>,
    ) -> ProviderProfileSummary {
        ProviderProfileSummary {
            id: ProviderProfileId::new(),
            agent_id: AgentId::parse(agent_id).unwrap(),
            kind: ProviderKind::Acp,
            display_name: "Vibex Gateway".to_string(),
            status: ProviderProfileStatus::Enabled,
            account_alias: None,
            default_model: configured_models.first().map(|model| model.id.clone()),
            configured_models,
            secret_setup_state: vibex_core::ProviderSecretSetupState::Available,
            launch_revision: 1,
            updated_at_ms: 1,
        }
    }

    fn effort_table(levels: &[ProviderReasoningEffortLevel]) -> ProviderModelReasoningEfforts {
        let mut table = ProviderModelReasoningEfforts::new();
        for level in levels {
            table.insert(*level, Some(level.as_str().to_string()));
        }
        table
    }

    fn route_model(id: &str, levels: &[ProviderReasoningEffortLevel]) -> ProviderConfiguredModel {
        ProviderConfiguredModel {
            id: id.to_string(),
            display_name: None,
            enabled: true,
            wire_api: None,
            capabilities: ProviderModelCapabilities {
                reasoning_efforts: Some(effort_table(levels)),
                ..Default::default()
            },
        }
    }

    fn mode(value: &str) -> ProviderSessionConfigValue {
        ProviderSessionConfigValue {
            value: value.to_string(),
            label: None,
        }
    }

    fn auto_approve() -> ProviderSessionConfigOption {
        let enabled = ProviderSessionConfigValue {
            value: "true".to_string(),
            label: None,
        };
        ProviderSessionConfigOption {
            id: "auto_approve".to_string(),
            label: "Auto approve".to_string(),
            category: Some("features".to_string()),
            description: None,
            kind: ProviderSessionConfigOptionKind::Boolean,
            current_value: Some(enabled.clone()),
            default_value: Some(enabled),
            values: Vec::new(),
        }
    }

    fn effort_values(values: &[SessionConfigValue]) -> Vec<&str> {
        values.iter().map(|value| value.value.as_str()).collect()
    }

    fn route_option<'a>(
        catalog: &'a SessionRuntimeOptionCatalog,
        route_id: &vibex_core::ModelRouteId,
    ) -> &'a SessionRuntimeOption {
        catalog
            .options
            .iter()
            .find(|option| option.selection.auth_source.model_route_id() == Some(route_id))
            .expect("the route must produce a selectable option")
    }

    fn route_facts(agent_id: &str, name: &str, count: usize) -> RuntimeRouteFacts {
        RuntimeRouteFacts {
            kind: vibex_core::RouteKind::ModelGroup,
            display_name: name.to_string(),
            agent_ids: vec![AgentId::parse(agent_id).unwrap()],
            member_count: count,
            models: vec!["m".to_string()],
            via_gateway: true,
            direct_member_by_agent: BTreeMap::new(),
        }
    }

    /// A route is its own group, named by the route rather than the gateway.
    #[test]
    fn a_route_becomes_its_own_auth_source() {
        let routes = [(
            vibex_core::ModelRouteId::new(),
            route_facts("codex", "Standard", 3),
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let catalog =
            build_runtime_option_catalog(&[agent("codex")], &[], &BTreeMap::new(), &routes);
        let route_sources = catalog
            .auth_sources
            .iter()
            .filter(|source| source.kind == RuntimeAuthSourceKind::ModelRoute)
            .collect::<Vec<_>>();
        assert_eq!(route_sources.len(), 1);
        assert_eq!(route_sources[0].label, "Standard");
        assert_eq!(route_sources[0].agent_id.as_str(), "codex");
    }

    /// A route appears only for the Agents that hold it.
    #[test]
    fn a_route_is_offered_only_to_the_agents_bound_to_it() {
        let routes = [(
            vibex_core::ModelRouteId::new(),
            route_facts("codex", "Standard", 1),
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let catalog = build_runtime_option_catalog(
            &[agent("codex"), agent("claude")],
            &[],
            &BTreeMap::new(),
            &routes,
        );
        let agents = catalog
            .auth_sources
            .iter()
            .filter(|source| source.kind == RuntimeAuthSourceKind::ModelRoute)
            .map(|source| source.agent_id.as_str().to_string())
            .collect::<Vec<_>>();
        assert_eq!(agents, vec!["codex"], "claude is not bound to it");
    }

    /// A `group/<id>/<model>` model is recognised as a route and nothing else
    /// is. The retired `route/<id>` prefix must not resolve.
    #[test]
    fn only_the_group_prefix_marks_a_route_model() {
        assert!(route_source_for_model("group/model_route_abc/deepseek-chat").is_some());
        assert!(route_source_for_model("route/model_route_abc").is_none());
        assert!(route_source_for_model("deepseek/deepseek-chat").is_none());
        assert!(route_source_for_model("deepseek-chat").is_none());
        assert!(route_source_for_model("group/").is_none());
        assert!(route_source_for_model("group/id").is_none());
    }

    /// A route selection carries the group's prefix as its model.
    ///
    /// A failover must not look like a new selection, so the model a route
    /// selection names is the group, never the Provider that answered.
    #[test]
    fn a_route_selection_names_the_group() {
        let route_id = vibex_core::ModelRouteId::new();
        let selection = SessionRuntimeSelection::model_route(
            AgentId::parse("codex").unwrap(),
            route_id.clone(),
        );
        assert_eq!(
            selection.model_id(),
            Some(format!("group/{}/", route_id.as_str()).as_str())
        );
        assert_eq!(selection.auth_source.model_route_id(), Some(&route_id));
        assert!(selection.auth_source.provider_profile_id().is_none());
    }

    /// One source cannot fail over to another.
    #[test]
    fn a_single_source_route_does_not_promise_automatic_switching() {
        let facts = route_facts("codex", "Only one", 1);
        assert_eq!(facts.member_count, 1);
        assert!(facts.member_count <= 1);
    }

    /// A gateway route's synthetic model has no native vocabulary, so the
    /// levels its members declare are the model-scoped answer before a probe
    /// exists. Without this the option carried an empty selector even though
    /// the route already knew the supported depths.
    #[test]
    fn a_gateway_route_uses_declared_efforts_before_a_probe() {
        let route_id = vibex_core::ModelRouteId::new();
        let model_id = format!("group/{}/deepseek-chat", route_id.as_str());
        let profile = gateway_profile(
            "codex",
            vec![route_model(
                &model_id,
                &[
                    ProviderReasoningEffortLevel::Off,
                    ProviderReasoningEffortLevel::High,
                    ProviderReasoningEffortLevel::Max,
                ],
            )],
        );
        let routes = [(route_id.clone(), route_facts("codex", "Team", 1))]
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut evidence = BTreeMap::new();
        evidence.insert(
            profile.id.clone(),
            RuntimeOptionCatalogProfileEvidence {
                models: vec![SessionModelCatalogEntry {
                    model_id: model_id.clone(),
                    reasoning_efforts: Vec::new(),
                    default_reasoning_effort: None,
                    modes: Vec::new(),
                    options: Vec::new(),
                    runtime_options_complete: true,
                    source: SessionModelCatalogSource::Probe,
                }],
                modes: Vec::new(),
                reasoning_efforts: Vec::new(),
                options: Vec::new(),
                temporarily_unavailable: false,
            },
        );

        let catalog =
            build_runtime_option_catalog(&[agent("codex")], &[profile], &evidence, &routes);
        let option = route_option(&catalog, &route_id);

        assert_eq!(
            effort_values(&option.reasoning_efforts),
            ["off", "high", "max"]
        );
    }

    /// Modes and Features are Agent session controls, not upstream model
    /// parameters. A gateway route keeps the Profile's set even though the
    /// synthetic model is explicitly configured and its probe is empty.
    #[test]
    fn a_gateway_route_keeps_the_profiles_session_modes_and_features() {
        let route_id = vibex_core::ModelRouteId::new();
        let model_id = format!("group/{}/deepseek-chat", route_id.as_str());
        let profile = gateway_profile(
            "codex",
            vec![route_model(
                &model_id,
                &[ProviderReasoningEffortLevel::High],
            )],
        );
        let routes = [(route_id.clone(), route_facts("codex", "Team", 1))]
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut evidence = BTreeMap::new();
        evidence.insert(
            profile.id.clone(),
            RuntimeOptionCatalogProfileEvidence {
                models: Vec::new(),
                modes: vec![mode("plan")],
                reasoning_efforts: Vec::new(),
                options: vec![auto_approve()],
                temporarily_unavailable: false,
            },
        );

        let catalog =
            build_runtime_option_catalog(&[agent("codex")], &[profile], &evidence, &routes);
        let option = route_option(&catalog, &route_id);

        assert_eq!(
            option
                .modes
                .iter()
                .map(|mode| mode.value.as_str())
                .collect::<Vec<_>>(),
            ["plan"]
        );
        assert_eq!(
            option
                .features
                .iter()
                .map(|feature| feature.id.as_str())
                .collect::<Vec<_>>(),
            ["auto_approve"]
        );
        assert_eq!(
            option.selection.config_values.get("auto_approve"),
            Some(&"true".to_string()),
            "the feature's default must reach the selection"
        );
    }

    /// A route model answer that names controls still wins over the Profile's
    /// session-wide set. The Profile is a fallback for the synthetic model,
    /// not a replacement for evidence about it.
    #[test]
    fn a_gateway_route_model_answer_outranks_the_profile_controls() {
        let route_id = vibex_core::ModelRouteId::new();
        let model_id = format!("group/{}/deepseek-chat", route_id.as_str());
        let profile = gateway_profile(
            "codex",
            vec![route_model(
                &model_id,
                &[ProviderReasoningEffortLevel::High],
            )],
        );
        let routes = [(route_id.clone(), route_facts("codex", "Team", 1))]
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut evidence = BTreeMap::new();
        evidence.insert(
            profile.id.clone(),
            RuntimeOptionCatalogProfileEvidence {
                models: vec![SessionModelCatalogEntry {
                    model_id: model_id.clone(),
                    reasoning_efforts: Vec::new(),
                    default_reasoning_effort: None,
                    modes: vec![mode("accept_edits")],
                    options: Vec::new(),
                    runtime_options_complete: true,
                    source: SessionModelCatalogSource::Probe,
                }],
                modes: vec![mode("plan")],
                reasoning_efforts: Vec::new(),
                options: vec![auto_approve()],
                temporarily_unavailable: false,
            },
        );

        let catalog =
            build_runtime_option_catalog(&[agent("codex")], &[profile], &evidence, &routes);
        let option = route_option(&catalog, &route_id);

        assert_eq!(
            option
                .modes
                .iter()
                .map(|mode| mode.value.as_str())
                .collect::<Vec<_>>(),
            ["accept_edits"],
            "the model's own answer must win"
        );
        assert!(
            option
                .features
                .iter()
                .any(|feature| feature.id == "auto_approve"),
            "an empty model feature set keeps the Profile's session-wide features"
        );
    }
}

#[cfg(test)]
mod selector_route_priority_tests {
    use super::*;
    use vibex_core::{ProviderConfiguredModel, builtin_agent_definitions};

    fn agent(id: &str) -> AgentSnapshotEntry {
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id.as_str() == id)
            .unwrap();
        let mut agent = AgentSnapshotEntry::from_definition(&definition, None, None);
        agent.added = true;
        agent.enabled = true;
        agent.installed = true;
        agent.configured = true;
        agent.config_status = AgentConfigStatus::Configured;
        agent.runtime_status = AgentRuntimeStatus::Ready;
        agent
    }

    fn acp_profile(agent_id: &str, models: &[&str]) -> ProviderProfileSummary {
        ProviderProfileSummary {
            id: vibex_core::ProviderProfileId::new(),
            agent_id: AgentId::parse(agent_id).unwrap(),
            kind: ProviderKind::Acp,
            display_name: "Configured".to_string(),
            status: ProviderProfileStatus::Enabled,
            account_alias: None,
            default_model: models.first().map(|model| (*model).to_string()),
            configured_models: models
                .iter()
                .map(|model| ProviderConfiguredModel {
                    id: (*model).to_string(),
                    display_name: None,
                    enabled: true,
                    wire_api: None,
                    capabilities: Default::default(),
                })
                .collect(),
            secret_setup_state: vibex_core::ProviderSecretSetupState::Available,
            launch_revision: 1,
            updated_at_ms: 1,
        }
    }

    /// A `group/<id>/<model>` entry becomes a route selection, not a Provider
    /// one.
    ///
    /// This is the priority rule: when a model id names a route, the session
    /// selects the route. Selecting the gateway Profile instead would record a
    /// source the reader never chose.
    #[test]
    fn a_route_model_id_selects_the_route() {
        let route_id = vibex_core::ModelRouteId::new();
        let mut profile = acp_profile("codex", &[]);
        profile.configured_models = vec![ProviderConfiguredModel {
            id: format!("group/{}/deepseek-chat", route_id.as_str()),
            display_name: None,
            enabled: true,
            wire_api: None,
            capabilities: Default::default(),
        }];
        let routes = [(
            route_id.clone(),
            RuntimeRouteFacts {
                display_name: "Standard".to_string(),
                agent_ids: vec![AgentId::parse("codex").unwrap()],
                member_count: 2,
                models: vec!["m".to_string()],
                via_gateway: true,
                direct_member_by_agent: BTreeMap::new(),
                kind: vibex_core::RouteKind::ModelGroup,
            },
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();

        // The per-Agent builder owns the option loop; the single-Agent variant
        // only assembles summaries.
        let catalog = build_runtime_option_catalog_for_agents(
            &[agent("codex")],
            &[profile],
            &BTreeMap::new(),
            &routes,
        );
        let option = catalog
            .options
            .first()
            .expect("the route entry must produce an option");
        assert_eq!(
            option.selection.auth_source.model_route_id(),
            Some(&route_id),
            "a route model id must select the route"
        );
        assert!(option.selection.auth_source.provider_profile_id().is_none());
        assert_eq!(option.auth_source_label, "Standard");
    }

    /// A provider group publishes one option per shared model, and each option
    /// names the model in its id.
    ///
    /// A model group publishes one selectable option, named by its model.
    #[test]
    fn a_model_group_publishes_one_option_for_its_model() {
        let group_id = vibex_core::ModelRouteId::new();
        let mut profile = acp_profile("codex", &[]);
        profile.configured_models = vec![ProviderConfiguredModel {
            id: format!("group/{}/deepseek-chat", group_id.as_str()),
            display_name: None,
            enabled: true,
            wire_api: None,
            capabilities: Default::default(),
        }];
        let routes = [(
            group_id.clone(),
            RuntimeRouteFacts {
                display_name: "Team".to_string(),
                agent_ids: vec![AgentId::parse("codex").unwrap()],
                member_count: 2,
                models: vec!["deepseek-chat".to_string()],
                via_gateway: true,
                direct_member_by_agent: BTreeMap::new(),
                kind: vibex_core::RouteKind::ModelGroup,
            },
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let catalog = build_runtime_option_catalog_for_agents(
            &[agent("codex")],
            &[profile],
            &BTreeMap::new(),
            &routes,
        );
        let options = catalog
            .options
            .iter()
            .filter(|option| option.selection.auth_source.model_route_id() == Some(&group_id))
            .collect::<Vec<_>>();
        assert_eq!(options.len(), 1, "a group publishes one model");
        assert_eq!(
            options[0].selection.model_id(),
            Some(format!("group/{}/deepseek-chat", group_id.as_str()).as_str())
        );
        assert_eq!(options[0].model_label, "deepseek-chat");
        assert_eq!(
            options[0].auth_source_label, "Team",
            "the group's own name files the option"
        );
    }

    /// The published builder names a group's models, and files them under it.
    ///
    /// `build_runtime_option_catalog` is the one the runtime publishes, and it
    /// used to name every gateway entry by its raw id: a group read as
    /// `group/<route>/<model>` in the picker, and its option stayed filed under
    /// the gateway Profile rather than the group. That produced both the long
    /// label and a duplicated group — the Profile group plus an empty route
    /// group beside it.
    #[test]
    fn the_published_catalog_names_a_group_by_its_name_and_model() {
        let group_id = vibex_core::ModelRouteId::new();
        let mut profile = acp_profile("codex", &[]);
        profile.display_name = "Vibex Gateway".to_string();
        profile.configured_models = vec![ProviderConfiguredModel {
            id: format!("group/{}/deepseek-chat", group_id.as_str()),
            display_name: None,
            enabled: true,
            wire_api: None,
            capabilities: Default::default(),
        }];
        let routes = [(
            group_id.clone(),
            RuntimeRouteFacts {
                display_name: "Team".to_string(),
                agent_ids: vec![AgentId::parse("codex").unwrap()],
                member_count: 2,
                models: vec!["deepseek-chat".to_string()],
                via_gateway: true,
                direct_member_by_agent: BTreeMap::new(),
                kind: vibex_core::RouteKind::ModelGroup,
            },
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let catalog =
            build_runtime_option_catalog(&[agent("codex")], &[profile], &BTreeMap::new(), &routes);

        let option = catalog
            .options
            .iter()
            .find(|option| option.selection.auth_source.model_route_id() == Some(&group_id))
            .expect("the group model produces an option filed under the group");
        assert_eq!(
            option.model_label, "deepseek-chat",
            "the label is the model, not the storage id"
        );
        assert_eq!(
            option.auth_source_label, "Team",
            "the option belongs to the group, so a group of its own is not empty"
        );
        assert_eq!(option.member_count, 2, "the group reports its sources");
        assert!(
            option.selection.provider_profile_id().is_none(),
            "a group model must not also select the gateway Profile, or it appears twice"
        );
        assert!(
            catalog.options.iter().all(|option| {
                option.selection.provider_profile_id().is_none()
                    || !option
                        .selection
                        .model_id()
                        .unwrap_or_default()
                        .starts_with("group/")
            }),
            "no gateway-Profile option may name a group model"
        );
    }

    /// An ordinary ACP Profile keeps a Provider selection.
    ///
    /// This is the compatibility fallback: a Profile with no route — one with no
    /// address, or written before routes existed — must stay selectable, or its
    /// owner loses the configuration they can still launch.
    #[test]
    fn a_plain_acp_profile_keeps_a_provider_selection() {
        let profile = acp_profile("codex", &["deepseek-chat"]);
        let catalog = build_runtime_option_catalog_for_agents(
            &[agent("codex")],
            &[profile],
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        let option = catalog
            .options
            .first()
            .expect("a plain Profile must still produce an option");
        assert!(
            option.selection.auth_source.provider_profile_id().is_some(),
            "a Profile with no route must not lose its selection"
        );
        assert!(option.selection.auth_source.model_route_id().is_none());
    }
}

#[cfg(test)]
mod direct_route_option_tests {
    use super::*;
    use vibex_core::{ProviderReasoningEffortLevel, builtin_agent_definitions};

    fn agent(id: &str) -> AgentSnapshotEntry {
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id.as_str() == id)
            .unwrap();
        let mut agent = AgentSnapshotEntry::from_definition(&definition, None, None);
        agent.added = true;
        agent.enabled = true;
        agent.installed = true;
        agent.configured = true;
        agent.config_status = AgentConfigStatus::Configured;
        agent.runtime_status = AgentRuntimeStatus::Ready;
        agent
    }

    fn effort_table(levels: &[ProviderReasoningEffortLevel]) -> ProviderModelReasoningEfforts {
        let mut table = ProviderModelReasoningEfforts::new();
        for level in levels {
            table.insert(*level, Some(level.as_str().to_string()));
        }
        table
    }

    fn mode(value: &str) -> ProviderSessionConfigValue {
        ProviderSessionConfigValue {
            value: value.to_string(),
            label: None,
        }
    }

    fn auto_approve() -> ProviderSessionConfigOption {
        let enabled = ProviderSessionConfigValue {
            value: "true".to_string(),
            label: None,
        };
        ProviderSessionConfigOption {
            id: "auto_approve".to_string(),
            label: "Auto approve".to_string(),
            category: Some("features".to_string()),
            description: None,
            kind: ProviderSessionConfigOptionKind::Boolean,
            current_value: Some(enabled.clone()),
            default_value: Some(enabled),
            values: Vec::new(),
        }
    }

    fn direct_facts(agent_id: &str, member: RuntimeRouteMemberFacts) -> RuntimeRouteFacts {
        RuntimeRouteFacts {
            kind: vibex_core::RouteKind::Direct,
            display_name: "Direct".to_string(),
            agent_ids: vec![AgentId::parse(agent_id).unwrap()],
            member_count: 1,
            models: vec![member.model_id.clone()],
            via_gateway: false,
            direct_member_by_agent: [(AgentId::parse(agent_id).unwrap(), member)]
                .into_iter()
                .collect(),
        }
    }

    fn member(
        provider_profile_id: ProviderProfileId,
        model_id: &str,
        reasoning_efforts: Option<ProviderModelReasoningEfforts>,
    ) -> RuntimeRouteMemberFacts {
        RuntimeRouteMemberFacts {
            provider_profile_id,
            model_id: model_id.to_string(),
            reasoning_efforts,
        }
    }

    fn append_direct(
        catalog: &mut SessionRuntimeOptionCatalog,
        routes: &BTreeMap<vibex_core::ModelRouteId, RuntimeRouteFacts>,
        evidence: &BTreeMap<ProviderProfileId, RuntimeOptionCatalogProfileEvidence>,
    ) {
        append_direct_route_runtime_options(catalog, &[agent("codex")], routes, evidence);
    }

    fn facts(agent_id: &str, name: &str, via_gateway: bool) -> RuntimeRouteFacts {
        RuntimeRouteFacts {
            kind: if via_gateway {
                vibex_core::RouteKind::ModelGroup
            } else {
                vibex_core::RouteKind::Direct
            },
            display_name: name.to_string(),
            agent_ids: vec![AgentId::parse(agent_id).unwrap()],
            member_count: 1,
            models: vec!["m".to_string()],
            via_gateway,
            direct_member_by_agent: BTreeMap::new(),
        }
    }

    /// A direct route becomes a selectable option.
    ///
    /// It has no gateway model id to travel under, so without an explicit
    /// append it would be drawn in the route graph and selectable nowhere.
    #[test]
    fn a_direct_route_is_selectable() {
        let routes = [(
            vibex_core::ModelRouteId::new(),
            facts("codex", "Direct", false),
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let mut catalog =
            build_runtime_option_catalog(&[agent("codex")], &[], &BTreeMap::new(), &routes);
        append_direct_route_runtime_options(
            &mut catalog,
            &[agent("codex")],
            &routes,
            &BTreeMap::new(),
        );

        let selected = catalog
            .options
            .iter()
            .find(|option| option.selection.auth_source.model_route_id().is_some())
            .expect("a direct route must be selectable");
        assert_eq!(selected.selection.agent_id.as_str(), "codex");
        assert_eq!(selected.model_label, "m");
        assert!(
            !selected.auto_routes,
            "one source cannot fail over, and the subtitle must not claim it does"
        );
    }

    /// A gateway route is not appended twice.
    ///
    /// It already arrives as its `group/<id>/<model>` entries in the gateway
    /// Profile's model list; appending it again would show the same route as
    /// two options.
    #[test]
    fn a_gateway_route_is_not_duplicated() {
        let routes = [(
            vibex_core::ModelRouteId::new(),
            facts("codex", "Standard", true),
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let mut catalog =
            build_runtime_option_catalog(&[agent("codex")], &[], &BTreeMap::new(), &routes);
        append_direct_route_runtime_options(
            &mut catalog,
            &[agent("codex")],
            &routes,
            &BTreeMap::new(),
        );
        assert!(
            catalog.options.is_empty(),
            "a gateway route belongs to the gateway catalogue, not here"
        );
    }

    /// A route is only offered to the Agents bound to it.
    #[test]
    fn a_direct_route_is_offered_only_to_its_agents() {
        let routes = [(
            vibex_core::ModelRouteId::new(),
            facts("codex", "Direct", false),
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let agents = vec![agent("codex"), agent("claude")];
        let mut catalog = build_runtime_option_catalog(&agents, &[], &BTreeMap::new(), &routes);
        append_direct_route_runtime_options(&mut catalog, &agents, &routes, &BTreeMap::new());
        let agents_with_options = catalog
            .options
            .iter()
            .map(|option| option.selection.agent_id.as_str().to_string())
            .collect::<Vec<_>>();
        assert_eq!(agents_with_options, vec!["codex"]);
    }

    fn effort_values(values: &[SessionConfigValue]) -> Vec<&str> {
        values.iter().map(|value| value.value.as_str()).collect()
    }

    /// A direct route names one real Provider model, so its option must read
    /// that model's own probe evidence instead of an empty hard-coded set.
    #[test]
    fn a_direct_route_reads_its_member_models_runtime_options() {
        let route_id = vibex_core::ModelRouteId::new();
        let profile_id = ProviderProfileId::new();
        let routes = [(
            route_id.clone(),
            direct_facts("codex", member(profile_id.clone(), "m", None)),
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let mut evidence = BTreeMap::new();
        evidence.insert(
            profile_id,
            RuntimeOptionCatalogProfileEvidence {
                models: vec![SessionModelCatalogEntry {
                    model_id: "m".to_string(),
                    reasoning_efforts: vec![AgentReasoningEffort {
                        value: "high".to_string(),
                        description: None,
                    }],
                    default_reasoning_effort: None,
                    modes: vec![mode("plan")],
                    options: vec![auto_approve()],
                    runtime_options_complete: true,
                    source: SessionModelCatalogSource::Probe,
                }],
                modes: Vec::new(),
                reasoning_efforts: Vec::new(),
                options: Vec::new(),
                temporarily_unavailable: false,
            },
        );

        let mut catalog =
            build_runtime_option_catalog(&[agent("codex")], &[], &BTreeMap::new(), &routes);
        append_direct(&mut catalog, &routes, &evidence);
        let option = catalog
            .options
            .last()
            .expect("the direct route must produce an option");

        assert_eq!(effort_values(&option.reasoning_efforts), ["high"]);
        assert_eq!(
            option
                .modes
                .iter()
                .map(|mode| mode.value.as_str())
                .collect::<Vec<_>>(),
            ["plan"]
        );
        assert_eq!(
            option
                .features
                .iter()
                .map(|feature| feature.id.as_str())
                .collect::<Vec<_>>(),
            ["auto_approve"]
        );
        assert_eq!(
            option.selection.config_values.get("auto_approve"),
            Some(&"true".to_string())
        );
    }

    /// Before a probe answers, a direct route uses the member model's authored
    /// levels. Modes and Features have no authored source, so they stay empty
    /// rather than borrowing another model's answer.
    #[test]
    fn a_direct_route_uses_declared_efforts_before_a_probe() {
        let route_id = vibex_core::ModelRouteId::new();
        let profile_id = ProviderProfileId::new();
        let routes = [(
            route_id,
            direct_facts(
                "codex",
                member(
                    profile_id,
                    "m",
                    Some(effort_table(&[
                        ProviderReasoningEffortLevel::Off,
                        ProviderReasoningEffortLevel::High,
                    ])),
                ),
            ),
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();

        let mut catalog =
            build_runtime_option_catalog(&[agent("codex")], &[], &BTreeMap::new(), &routes);
        append_direct(&mut catalog, &routes, &BTreeMap::new());
        let option = catalog
            .options
            .last()
            .expect("the direct route must produce an option");

        assert_eq!(effort_values(&option.reasoning_efforts), ["off", "high"]);
        assert!(option.modes.is_empty());
        assert!(option.features.is_empty());
    }

    #[test]
    fn antigravity_reasoning_model_bridge_accepts_extra_high_and_minimal() {
        let mut operations = BTreeMap::new();
        operations.insert(
            AcpOperation::SessionSetConfigOption,
            SessionConfigOperationEvidence {
                support: CapabilitySupport::Supported,
                source: CapabilitySource::NegotiatedRuntime,
                encoding: AcpWireEncoding::Typed,
                stability: AcpOperationStability::CapabilityGated,
                compatibility_identity: "antigravity".to_string(),
                activation_generation: 1,
            },
        );
        let planner =
            SessionConfigPlanner::new("antigravity", 1, BTreeMap::new(), operations, Vec::new())
                .with_antigravity_reasoning_model_bridge();

        for level in ["minimal", "low", "medium", "high", "xhigh", "extra_high"] {
            assert!(
                planner.reasoning_effort_value_is_advertised(level),
                "{level} must be advertised by the Antigravity reasoning bridge"
            );
            let field = SessionConfigFieldRequest {
                key: CanonicalSessionConfigKey::parse(CANONICAL_REASONING_EFFORT).unwrap(),
                kind: SessionConfigFieldKind::ReasoningEffort,
                value: level.to_string(),
            };
            assert!(matches!(
                planner.plan(&field).unwrap(),
                SessionConfigPlan::Live {
                    operation: AcpOperation::SessionSetConfigOption,
                    option_id: Some(ref option_id),
                    ..
                } if option_id == "model"
            ));
        }
        assert!(!planner.reasoning_effort_value_is_advertised("unsupported"));
    }

    #[test]
    fn antigravity_yolo_startup_mode_bridge_requires_restart_when_toggling_yolo() {
        let mut operations = BTreeMap::new();
        operations.insert(
            AcpOperation::SessionSetMode,
            SessionConfigOperationEvidence {
                support: CapabilitySupport::Supported,
                source: CapabilitySource::NegotiatedRuntime,
                encoding: AcpWireEncoding::Typed,
                stability: AcpOperationStability::CapabilityGated,
                compatibility_identity: "antigravity".to_string(),
                activation_generation: 1,
            },
        );
        let non_yolo_planner = SessionConfigPlanner::new(
            "antigravity",
            1,
            BTreeMap::new(),
            operations.clone(),
            Vec::new(),
        )
        .with_antigravity_yolo_startup_mode_bridge(false);
        let yolo_planner =
            SessionConfigPlanner::new("antigravity", 1, BTreeMap::new(), operations, Vec::new())
                .with_antigravity_yolo_startup_mode_bridge(true);

        let mode_request = |value: &str| SessionConfigFieldRequest {
            key: CanonicalSessionConfigKey::parse("mode").unwrap(),
            kind: SessionConfigFieldKind::Mode,
            value: value.to_string(),
        };

        assert!(matches!(
            non_yolo_planner
                .plan(&mode_request("accept-edits"))
                .unwrap(),
            SessionConfigPlan::Live {
                operation: AcpOperation::SessionSetMode,
                ..
            }
        ));
        assert_eq!(
            non_yolo_planner.plan(&mode_request("yolo")).unwrap(),
            SessionConfigPlan::RestartAndResume
        );
        assert_eq!(
            yolo_planner.plan(&mode_request("default")).unwrap(),
            SessionConfigPlan::RestartAndResume
        );
        assert_eq!(
            yolo_planner.plan(&mode_request("")).unwrap(),
            SessionConfigPlan::RestartAndResume
        );

        let antigravity = AgentId::parse("antigravity").unwrap();
        let mut cached_modes = vec![
            SessionConfigValue {
                value: "default".to_string(),
                label: Some("Default".to_string()),
            },
            SessionConfigValue {
                value: "accept-edits".to_string(),
                label: Some("Accept edits".to_string()),
            },
        ];
        augment_catalog_modes_for_agent(&antigravity, &mut cached_modes);
        assert!(
            cached_modes
                .iter()
                .any(|mode| mode.value == "yolo" && mode.label.as_deref() == Some("YOLO"))
        );
        // Does not duplicate when already present.
        let count_before = cached_modes.len();
        augment_catalog_modes_for_agent(&antigravity, &mut cached_modes);
        assert_eq!(cached_modes.len(), count_before);
    }
}
