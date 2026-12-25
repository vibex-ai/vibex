//! Canonical 7 provider-neutral Live Cortex tool schemas, generation-based
//! scene-drift fencing (`SceneFence`), and anti-spoof confirmation gate (`ConfirmGate`).

use serde_json::json;
use vibex_core::{
    BotLiveConfirmRequest, BotLiveConfirmResolution, BotLiveConfirmSource,
    COMPUTER_APPROVAL_TTL_MS, ComputerRect, ComputerRiskClass,
};

use crate::backend::LiveToolDef;
use crate::error::{RealtimeError, RealtimeResult};

/// Returns the canonical 7 provider-neutral tool declarations exposed to the
/// Live Cortex across both Tier 1 Native Realtime and Tier 2 Composed backends.
pub fn live_copilot_tool_defs() -> Vec<LiveToolDef> {
    vec![
        LiveToolDef {
            name: "live_act".to_string(),
            description: "Execute a small ordered batch (<= 8) of desktop actions addressing AX element_ref first, or grounded coordinates when no element_ref exists. Refused in guide/demonstrate modes or when scene drifted.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "app_id": { "type": "string", "description": "Canonical app id from live_find or DeicticPointerContext." },
                    "window_id": { "type": "string" },
                    "foreground": { "type": "boolean", "description": "True when action requires foreground cursor/focus; false prefers background AX delivery." },
                    "steps": {
                        "type": "array",
                        "maxItems": 8,
                        "items": {
                            "type": "object",
                            "properties": {
                                "kind": { "type": "string", "enum": ["click", "double_click", "right_click", "type_text", "set_value", "press_key", "scroll", "drag", "launch_app", "wait"] },
                                "element_ref": { "type": "string" },
                                "x": { "type": "number" },
                                "y": { "type": "number" },
                                "to_x": { "type": "number" },
                                "to_y": { "type": "number" },
                                "text": { "type": "string" },
                                "key": { "type": "string" },
                                "modifiers": { "type": "array", "items": { "type": "string" } },
                                "delta_y": { "type": "number" },
                                "wait_ms": { "type": "integer" }
                            },
                            "required": ["kind"]
                        }
                    }
                },
                "required": ["steps"]
            }),
        },
        LiveToolDef {
            name: "live_find".to_string(),
            description: "Locate a UI element by description or near the owner's latest pointer anchor; returns short-lived element_ref and bounds.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "app_id": { "type": "string" },
                    "window_id": { "type": "string" },
                    "query": { "type": "string" },
                    "near_pointer": { "type": "boolean" }
                }
            }),
        },
        LiveToolDef {
            name: "live_draw".to_string(),
            description: "Render click-through Guide overlay annotations (box, arrow, step, label, or clear) without injecting desktop input.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "clear": { "type": "boolean" },
                    "shapes": {
                        "type": "array",
                        "items": { "type": "object" }
                    }
                }
            }),
        },
        LiveToolDef {
            name: "live_delegate_work".to_string(),
            description: "Hand off coding, debugging, test, or PR work to an isolated Worktree Worker without blocking live voice conversation.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "goal": { "type": "string" },
                    "project_id": { "type": "string" },
                    "include_pointer_context": { "type": "boolean" }
                },
                "required": ["title", "goal"]
            }),
        },
        LiveToolDef {
            name: "live_memory_save".to_string(),
            description: "Save an owner-confirmed durable preference or workflow note into Bot memory (never secrets).".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "topic": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["content"]
            }),
        },
        LiveToolDef {
            name: "live_check".to_string(),
            description: "Deterministically verify whether an expected UI element or window state is satisfied after acting.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "app_id": { "type": "string" },
                    "window_id": { "type": "string" },
                    "role": { "type": "string" },
                    "label_contains": { "type": "string" },
                    "exists": { "type": "boolean" },
                    "enabled": { "type": "boolean" },
                    "value_equals": { "type": "string" },
                    "timeout_ms": { "type": "integer" }
                },
                "required": ["app_id"]
            }),
        },
        LiveToolDef {
            name: "live_say".to_string(),
            description: "Display concise readable details (URLs, file paths, error codes) on the Companion drawer so the owner does not have to listen to raw strings.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string" }
                },
                "required": ["text"]
            }),
        },
    ]
}

/// Snapshot captured at tool-call arrival to detect scene drift before execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneFence {
    pub scene_generation: u64,
    pub active_window_id: Option<String>,
    pub frame_fingerprint: Option<u64>,
}

impl SceneFence {
    /// Verifies that the current runtime scene still matches what the model observed
    /// when it proposed the action batch.
    pub fn verify(&self, current: &SceneFence) -> RealtimeResult<()> {
        if self.scene_generation != current.scene_generation {
            return Err(RealtimeError::SceneDrifted(format!(
                "scene generation changed ({} -> {}); re-observe before acting",
                self.scene_generation, current.scene_generation
            )));
        }
        if self.active_window_id.is_some()
            && current.active_window_id.is_some()
            && self.active_window_id != current.active_window_id
        {
            return Err(RealtimeError::SceneDrifted(
                "active target window changed before action execution".to_string(),
            ));
        }
        Ok(())
    }
}

/// Single-use anti-spoof confirmation gate enforcing Spec §7.2.
#[derive(Debug, Default)]
pub struct ConfirmGate {
    pending: Option<PendingConfirm>,
}

#[derive(Debug, Clone)]
struct PendingConfirm {
    request: BotLiveConfirmRequest,
    hover_paused_since_ms: Option<i64>,
}

impl ConfirmGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending(&self) -> Option<&BotLiveConfirmRequest> {
        self.pending.as_ref().map(|p| &p.request)
    }

    /// Creates a new single-use pending confirmation request (replacing any prior expired one).
    pub fn open(
        &mut self,
        summary: impl Into<String>,
        target_app: impl Into<String>,
        target_bounds: Option<ComputerRect>,
        risk_class: ComputerRiskClass,
        scene_generation: u64,
        now_ms: i64,
    ) -> BotLiveConfirmRequest {
        let request = BotLiveConfirmRequest {
            request_id: format!("confirm_{}", uuid::Uuid::new_v4().simple()),
            summary: summary.into(),
            target_app: target_app.into(),
            target_bounds,
            risk_class,
            expires_at_ms: now_ms + COMPUTER_APPROVAL_TTL_MS,
            scene_generation,
        };
        self.pending = Some(PendingConfirm {
            request: request.clone(),
            hover_paused_since_ms: None,
        });
        request
    }

    /// Pauses/resumes the TTL clock while the owner's physical cursor hovers the Confirm Pill.
    pub fn set_hover_paused(&mut self, hovered: bool, now_ms: i64) {
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        if hovered {
            if pending.hover_paused_since_ms.is_none() {
                pending.hover_paused_since_ms = Some(now_ms);
            }
        } else if let Some(since) = pending.hover_paused_since_ms.take() {
            let paused_ms = now_ms.saturating_sub(since).max(0);
            pending.request.expires_at_ms = pending.request.expires_at_ms.saturating_add(paused_ms);
        }
    }

    /// Expires a pending confirmation if its TTL elapsed while not hovered.
    pub fn expire_if_due(&mut self, now_ms: i64) -> Option<BotLiveConfirmRequest> {
        let expired = self
            .pending
            .as_ref()
            .is_some_and(|p| p.hover_paused_since_ms.is_none() && now_ms > p.request.expires_at_ms);
        if expired {
            self.pending.take().map(|p| p.request)
        } else {
            None
        }
    }

    /// Clears any pending confirmation (e.g. on hard stop or session end).
    pub fn clear(&mut self) -> Option<BotLiveConfirmRequest> {
        self.pending.take().map(|p| p.request)
    }

    /// Resolves the active single-use confirmation strictly validating:
    /// 1. Exact single-use `request_id` match;
    /// 2. Not expired;
    /// 3. `is_synthetic == false` (synthetic OS events or model callers can NEVER confirm).
    pub fn resolve(
        &mut self,
        request_id: &str,
        approved: bool,
        source: BotLiveConfirmSource,
        is_synthetic: bool,
        now_ms: i64,
    ) -> RealtimeResult<BotLiveConfirmResolution> {
        if is_synthetic {
            return Err(RealtimeError::ConfirmInvalid(
                "synthetic input cannot resolve a Bot SayGo confirmation".to_string(),
            ));
        }
        let Some(pending) = self.pending.as_ref() else {
            return Err(RealtimeError::ConfirmInvalid(
                "no pending confirmation request".to_string(),
            ));
        };
        if pending.request.request_id != request_id {
            return Err(RealtimeError::ConfirmInvalid(
                "confirmation request_id mismatch or already consumed".to_string(),
            ));
        }
        if pending.hover_paused_since_ms.is_none() && now_ms > pending.request.expires_at_ms {
            self.pending = None;
            return Err(RealtimeError::ConfirmInvalid(
                "confirmation request expired".to_string(),
            ));
        }
        self.pending = None;
        Ok(BotLiveConfirmResolution {
            request_id: request_id.to_string(),
            approved,
            source,
            resolved_at_ms: now_ms,
        })
    }

    /// Matches a short owner voice utterance strictly against local confirmation grammar
    /// (`允许` / `批准` / `approve` vs `取消` / `拒绝` / `deny`) when a confirmation is pending.
    pub fn try_resolve_owner_voice(
        &mut self,
        utterance: &str,
        now_ms: i64,
    ) -> Option<BotLiveConfirmResolution> {
        let request_id = self.pending.as_ref()?.request.request_id.clone();
        let approved = parse_owner_confirm_phrase(utterance)?;
        self.resolve(
            &request_id,
            approved,
            BotLiveConfirmSource::OwnerVoice,
            false,
            now_ms,
        )
        .ok()
    }
}

/// Parses an explicit short owner voice confirmation phrase (`Some(true)` approve,
/// `Some(false)` deny, `None` not a confirmation phrase).
pub fn parse_owner_confirm_phrase(text: &str) -> Option<bool> {
    let normalized = text
        .trim()
        .trim_matches(|c: char| matches!(c, '.' | '!' | '。' | '！' | ',' | '，' | '?' | '？'))
        .to_ascii_lowercase();
    match normalized.as_str() {
        "允许" | "批准" | "同意" | "确认" | "approve" | "allow" | "confirm" => Some(true),
        "取消" | "拒绝" | "不同意" | "算了" | "cancel" | "deny" | "reject" => Some(false),
        _ => None,
    }
}

/// Unambiguous local high-frequency commands executed in `< 30 ms` without
/// waiting for cloud inference (Runtime Spec §4.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstantLocalCommand {
    HardStop,
    ClearOverlay,
    ScrollDown,
    ScrollUp,
}

/// Matches unambiguous spoken emergency stop phrases (Spec §5.2).
pub fn is_spoken_hard_stop_phrase(text: &str) -> bool {
    matches!(
        parse_instant_local_command(text),
        Some(InstantLocalCommand::HardStop)
    )
}

/// Parses an unambiguous short local command (`< 30 ms` fast-path).
///
/// Deliberately matches only exact short utterances (stripped of punctuation)
/// so longer natural sentences like `"please don't scroll down yet"` are never
/// intercepted locally.
pub fn parse_instant_local_command(text: &str) -> Option<InstantLocalCommand> {
    let normalized = text
        .trim()
        .trim_matches(|c: char| matches!(c, '.' | '!' | '。' | '！' | ',' | '，' | '?' | '？'))
        .to_ascii_lowercase();
    match normalized.as_str() {
        "停止" | "别动" | "停下" | "马上停" | "stop" | "hard stop" | "freeze" => {
            Some(InstantLocalCommand::HardStop)
        }
        "清掉标注" | "清除标注" | "清空标注" | "去掉标注" | "clear overlay"
        | "clear annotations" | "clear highlights" => Some(InstantLocalCommand::ClearOverlay),
        "往下滚" | "向下滚" | "往下翻" | "scroll down" | "page down" => {
            Some(InstantLocalCommand::ScrollDown)
        }
        "往上滚" | "向上滚" | "往上翻" | "scroll up" | "page up" => {
            Some(InstantLocalCommand::ScrollUp)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_fence_rejects_generation_or_window_drift() {
        let captured = SceneFence {
            scene_generation: 3,
            active_window_id: Some("win-1".to_string()),
            frame_fingerprint: Some(11),
        };
        assert!(captured.verify(&captured).is_ok());

        let drifted_gen = SceneFence {
            scene_generation: 4,
            ..captured.clone()
        };
        assert_eq!(
            captured.verify(&drifted_gen).unwrap_err().code(),
            vibex_core::bot_live_codes::SCENE_DRIFTED
        );

        let drifted_win = SceneFence {
            active_window_id: Some("win-2".to_string()),
            ..captured.clone()
        };
        assert_eq!(
            captured.verify(&drifted_win).unwrap_err().code(),
            vibex_core::bot_live_codes::SCENE_DRIFTED
        );
    }

    #[test]
    fn confirm_gate_enforces_single_use_anti_spoof_hover_pause_and_voice_phrase() {
        let mut gate = ConfirmGate::new();
        let req = gate.open(
            "Send email to Alice",
            "mail",
            None,
            ComputerRiskClass::DestructiveClick,
            2,
            1_000,
        );

        // Synthetic event is hard-rejected even with valid request_id.
        assert!(
            gate.resolve(
                &req.request_id,
                true,
                BotLiveConfirmSource::PhysicalClick,
                true,
                1_500
            )
            .is_err()
        );

        // Wrong request_id is rejected.
        assert!(
            gate.resolve(
                "confirm_wrong",
                true,
                BotLiveConfirmSource::PhysicalClick,
                false,
                1_500
            )
            .is_err()
        );

        // Hovering pauses TTL expiration.
        gate.set_hover_paused(true, 2_000);
        assert!(gate.expire_if_due(req.expires_at_ms + 50_000).is_none());
        gate.set_hover_paused(false, req.expires_at_ms + 50_000);

        // Explicit owner voice resolves single-use confirmation cleanly.
        let res = gate
            .try_resolve_owner_voice("批准！", req.expires_at_ms + 50_100)
            .expect("owner voice should resolve pending confirm");
        assert!(res.approved);
        assert_eq!(res.source, BotLiveConfirmSource::OwnerVoice);

        // Single-use: cannot be replayed.
        assert!(
            gate.resolve(
                &req.request_id,
                true,
                BotLiveConfirmSource::PhysicalKeyboard,
                false,
                req.expires_at_ms + 50_200
            )
            .is_err()
        );
    }

    #[test]
    fn tool_surface_exposes_exact_seven_provider_neutral_tools() {
        let tools = live_copilot_tool_defs();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "live_act",
                "live_find",
                "live_draw",
                "live_delegate_work",
                "live_memory_save",
                "live_check",
                "live_say",
            ]
        );
    }

    #[test]
    fn instant_local_command_matches_exact_short_commands_without_false_positives() {
        assert_eq!(
            parse_instant_local_command("别动！"),
            Some(InstantLocalCommand::HardStop)
        );
        assert_eq!(
            parse_instant_local_command("清掉标注。"),
            Some(InstantLocalCommand::ClearOverlay)
        );
        assert_eq!(
            parse_instant_local_command("Clear overlay"),
            Some(InstantLocalCommand::ClearOverlay)
        );
        assert_eq!(
            parse_instant_local_command("往下滚"),
            Some(InstantLocalCommand::ScrollDown)
        );
        assert_eq!(
            parse_instant_local_command("scroll up!"),
            Some(InstantLocalCommand::ScrollUp)
        );
        // Longer conversational sentences must pass through to the model.
        assert_eq!(parse_instant_local_command("等一下再往下滚看看"), None);
        assert_eq!(
            parse_instant_local_command("please don't clear overlay yet"),
            None
        );
    }
}
