//! Authoritative Bot RPC seam supplied by `DesktopRuntime` to the remote
//! gateway. Transport authentication and authorization run before this trait;
//! caller identity is passed in as `sender_label`.

use async_trait::async_trait;
use vibex_core::{RemoteBotAction, VibexResult};

#[async_trait]
pub trait RemoteBotService: Send + Sync {
    async fn execute_bot_action(
        &self,
        action: RemoteBotAction,
        sender_label: String,
    ) -> VibexResult<serde_json::Value>;
}
