//! IM chat channel host.
//!
//! The service owns channel configuration, pairing, session bindings, approval
//! actions, and the Telegram transport. It talks to the authoritative Agent
//! runtime through [`ImAgentPort`] so it can be tested without ACP processes.

mod adapter;
mod agent_port;
mod elicitation;
mod error;
mod i18n;
mod lag;
mod lark;
mod limits;
mod markdown;
mod outbox;
mod render;
mod service;
mod telegram;
mod types;

pub use adapter::ImAdapter;
pub use agent_port::{AdministrativeAgent, ImAgentPort};
pub use error::{ImError, ImResult};
pub use i18n::ImLocale;
pub use lark::LarkAdapter;
pub use markdown::to_telegram_html;
pub use render::{
    forge_ci_watch_notice, forge_issue_comment_approval_card, forge_pr_merge_approval_card,
};
pub use service::{ImChannelService, ImChannelServiceConfig};
pub use telegram::TelegramAdapter;
pub use types::{
    ImButton, ImCallback, ImChatType, ImCommandSpec, ImInboundEvent, ImSentMessage, ImTarget,
    ImThreadTarget,
};
