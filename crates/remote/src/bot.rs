//! Authoritative Bot RPC seam supplied by `DesktopRuntime` to the remote
//! gateway. Transport authentication and authorization run before this trait;
//! caller identity is passed in as `sender_label`.

use async_trait::async_trait;
use vibex_core::{
    RemoteBotAction, SteerAgentMessageRequest, SteerAgentMessageResult, VibexResult, VibexSessionId,
};

#[async_trait]
pub trait RemoteBotService: Send + Sync {
    async fn execute_bot_action(
        &self,
        action: RemoteBotAction,
        sender_label: String,
    ) -> VibexResult<serde_json::Value>;

    /// Returns `true` when `session_id` belongs to a Bot session so remote
    /// `SteerMessage` requests route through Bot authority checks instead of
    /// bypassing `BotService::steer_bot_message`.
    fn is_bot_session(&self, _session_id: &VibexSessionId) -> VibexResult<bool> {
        Ok(false)
    }

    async fn steer_bot_message(
        &self,
        _request: SteerAgentMessageRequest,
        _sender_label: String,
    ) -> VibexResult<SteerAgentMessageResult> {
        Err(vibex_core::VibexError::capability(
            "bot_service_unavailable",
            "Bot steering is unavailable on this remote host",
        ))
    }
}
