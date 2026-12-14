//! Authoritative Forge & Repository Hub RPC seam supplied by `DesktopRuntime`
//! to the remote gateway. Transport authentication and authorization run before
//! this trait; caller identity is passed in as `sender_label`.

use async_trait::async_trait;
use vibex_core::{RemoteForgeAction, VibexResult};

#[async_trait]
pub trait RemoteForgeService: Send + Sync {
    async fn execute_forge_action(
        &self,
        action: RemoteForgeAction,
        sender_label: String,
    ) -> VibexResult<serde_json::Value>;
}
