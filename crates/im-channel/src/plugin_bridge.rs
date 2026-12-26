//! Plugin-driven IM chat channel adapter (`ImChannelKind::Plugin`, P2-2).
//!
//! Allows connector plugins (Slack, Discord, WeCom, DingTalk, etc.) declaring
//! `contributes.imChannels` to plug directly into [`crate::ImChannelService`]
//! without adding new hardcoded `ImChannelKind` variants to `vibex-core`.
//!
//! Inbound messages arrive via the plugin's verified webhook or scheduled
//! poller and feed into `ImChannelService`'s standard `inbound_tx` channel;
//! outbound replies, edits, and health probes dispatch through [`PluginImTransport`]
//! backed by the plugin's sandboxed `agentTools` / host-signed HTTP proxy.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use vibex_core::{
    ImChannelErrorView, ImChannelId, ImChannelKind, ImChannelState, ImChannelStatus,
    ImChannelTestReport, ImPluginChannelConfig, unix_timestamp_ms,
};

use crate::adapter::ImAdapter;
use crate::error::{ImError, ImResult};
use crate::types::{ImButton, ImSentMessage, ImTarget, ImThreadTarget};

/// Runtime transport bridge allowing [`PluginImAdapter`] to invoke a connector
/// plugin's outbound / probe tools without coupling `vibex-im-channel` to
/// `DesktopRuntime` or QuickJS directly.
#[async_trait]
pub trait PluginImTransport: Send + Sync + 'static {
    async fn invoke_channel_action(
        &self,
        plugin_id: &str,
        channel_id: &str,
        action: &str,
        payload: Value,
    ) -> Result<Value, String>;
}

/// Concrete [`ImAdapter`] delegating messaging operations to an enabled
/// connector plugin declared in `contributes.imChannels`.
pub struct PluginImAdapter {
    channel_id: ImChannelId,
    config: ImPluginChannelConfig,
    transport: Arc<dyn PluginImTransport>,
    status: Arc<Mutex<ImChannelStatus>>,
}

impl PluginImAdapter {
    pub fn new(
        channel_id: ImChannelId,
        config: ImPluginChannelConfig,
        transport: Arc<dyn PluginImTransport>,
        status: Arc<Mutex<ImChannelStatus>>,
    ) -> Self {
        Self {
            channel_id,
            config,
            transport,
            status,
        }
    }

    pub fn channel_id(&self) -> &ImChannelId {
        &self.channel_id
    }

    pub fn plugin_id(&self) -> &str {
        &self.config.plugin_id
    }

    pub fn plugin_channel_id(&self) -> &str {
        &self.config.channel_id
    }
}

fn serialize_buttons(buttons: &[ImButton]) -> Vec<Value> {
    buttons
        .iter()
        .map(|b| {
            json!({
                "label": b.label,
                "actionId": b.action_id.as_str(),
            })
        })
        .collect()
}

#[async_trait]
impl ImAdapter for PluginImAdapter {
    fn kind(&self) -> ImChannelKind {
        ImChannelKind::Plugin
    }

    async fn send_text(
        &self,
        target: &ImTarget,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        let payload = json!({
            "chatId": target.chat_id,
            "threadKey": target.thread_key,
            "text": text,
            "format": "plain",
            "buttons": serialize_buttons(buttons),
            "channelMetadata": self.config.metadata,
        });
        let result = self
            .transport
            .invoke_channel_action(
                &self.config.plugin_id,
                &self.config.channel_id,
                "send_text",
                payload,
            )
            .await
            .map_err(|message| ImError::ProviderRejected {
                code: "plugin_im_send_failed".to_owned(),
                message,
            })?;
        let message_id = result
            .get("messageId")
            .or_else(|| result.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("plugin_msg")
            .to_owned();
        Ok(ImSentMessage { message_id })
    }

    async fn send_markdown(
        &self,
        target: &ImTarget,
        markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        let payload = json!({
            "chatId": target.chat_id,
            "threadKey": target.thread_key,
            "markdown": markdown,
            "text": crate::markdown::to_plain_text(markdown),
            "format": "markdown",
            "buttons": serialize_buttons(buttons),
            "channelMetadata": self.config.metadata,
        });
        let result = self
            .transport
            .invoke_channel_action(
                &self.config.plugin_id,
                &self.config.channel_id,
                "send_markdown",
                payload,
            )
            .await
            .map_err(|message| ImError::ProviderRejected {
                code: "plugin_im_send_failed".to_owned(),
                message,
            })?;
        let message_id = result
            .get("messageId")
            .or_else(|| result.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("plugin_msg")
            .to_owned();
        Ok(ImSentMessage { message_id })
    }

    async fn edit_text(
        &self,
        target: &ImTarget,
        message_id: &str,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<()> {
        let payload = json!({
            "chatId": target.chat_id,
            "threadKey": target.thread_key,
            "messageId": message_id,
            "text": text,
            "buttons": serialize_buttons(buttons),
        });
        self.transport
            .invoke_channel_action(
                &self.config.plugin_id,
                &self.config.channel_id,
                "edit_text",
                payload,
            )
            .await
            .map(|_| ())
            .map_err(|message| ImError::ProviderRejected {
                code: "plugin_im_edit_failed".to_owned(),
                message,
            })
    }

    async fn answer_callback(&self, callback_query_id: &str, text: Option<&str>) -> ImResult<()> {
        let _ = self
            .transport
            .invoke_channel_action(
                &self.config.plugin_id,
                &self.config.channel_id,
                "answer_callback",
                json!({
                    "callbackQueryId": callback_query_id,
                    "text": text,
                }),
            )
            .await;
        Ok(())
    }

    async fn probe(&self) -> ImResult<ImChannelTestReport> {
        let res = self
            .transport
            .invoke_channel_action(
                &self.config.plugin_id,
                &self.config.channel_id,
                "probe",
                json!({
                    "chatId": self.config.chat_id,
                    "channelMetadata": self.config.metadata,
                }),
            )
            .await;
        match res {
            Ok(val) => {
                let ok = val.get("ok").and_then(Value::as_bool).unwrap_or(true);
                let bot_name = val
                    .get("botName")
                    .or_else(|| val.get("botIdentity"))
                    .or_else(|| val.get("accountLabel"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let warnings = val
                    .get("warnings")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let message = val
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
                status.state = if ok {
                    ImChannelState::Connected
                } else {
                    ImChannelState::Degraded
                };
                status.since_ms = unix_timestamp_ms();
                status.last_error = if ok {
                    None
                } else {
                    Some(ImChannelErrorView {
                        code: "plugin_im_probe_failed".to_owned(),
                        message: message.unwrap_or_else(|| "plugin probe failed".to_owned()),
                        retry_at_ms: None,
                    })
                };
                Ok(ImChannelTestReport {
                    ok,
                    bot_name,
                    chat_title: self.config.chat_id.clone(),
                    warnings,
                })
            }
            Err(err) => {
                let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
                status.state = ImChannelState::Degraded;
                status.since_ms = unix_timestamp_ms();
                status.last_error = Some(ImChannelErrorView {
                    code: "plugin_im_probe_failed".to_owned(),
                    message: err.clone(),
                    retry_at_ms: None,
                });
                Ok(ImChannelTestReport {
                    ok: false,
                    bot_name: None,
                    chat_title: self.config.chat_id.clone(),
                    warnings: vec![err],
                })
            }
        }
    }

    async fn is_group_trigger(&self, text: &str) -> bool {
        if !self.config.require_mention_in_groups {
            return true;
        }
        let trimmed = text.trim();
        trimmed.starts_with('/') || trimmed.contains('@')
    }

    fn mark_inbound(&self) {
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.last_inbound_at_ms = Some(unix_timestamp_ms());
        if status.state == ImChannelState::Starting {
            status.state = ImChannelState::Connected;
        }
    }

    async fn create_thread(&self, title: &str) -> ImResult<ImThreadTarget> {
        let res = self
            .transport
            .invoke_channel_action(
                &self.config.plugin_id,
                &self.config.channel_id,
                "create_thread",
                json!({
                    "chatId": self.config.chat_id,
                    "title": title,
                }),
            )
            .await
            .map_err(|_| ImError::Unsupported)?;
        let Some(thread_key) = res
            .get("threadKey")
            .or_else(|| res.get("threadId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(ImError::Unsupported);
        };
        let thread_kind = res
            .get("threadKind")
            .and_then(Value::as_str)
            .unwrap_or("thread")
            .to_owned();
        Ok(ImThreadTarget {
            thread_key: thread_key.to_owned(),
            thread_kind,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct FakeTransport;

    #[async_trait]
    impl PluginImTransport for FakeTransport {
        async fn invoke_channel_action(
            &self,
            plugin_id: &str,
            channel_id: &str,
            action: &str,
            payload: Value,
        ) -> Result<Value, String> {
            match action {
                "send_text" | "send_markdown" => Ok(json!({
                    "messageId": format!("{plugin_id}:{channel_id}:{}", payload["chatId"].as_str().unwrap_or(""))
                })),
                "probe" => Ok(json!({
                    "ok": true,
                    "botName": "@vibex-slack-bot"
                })),
                _ => Ok(json!({ "ok": true })),
            }
        }
    }

    #[tokio::test]
    async fn plugin_im_adapter_routes_send_and_probe() {
        let status = Arc::new(Mutex::new(ImChannelStatus::default()));
        let adapter = PluginImAdapter::new(
            ImChannelId::new(),
            ImPluginChannelConfig {
                plugin_id: "acme.slack-connector".to_owned(),
                channel_id: "slack".to_owned(),
                chat_id: Some("C12345".to_owned()),
                require_mention_in_groups: true,
                metadata: BTreeMap::new(),
            },
            Arc::new(FakeTransport),
            Arc::clone(&status),
        );

        assert_eq!(adapter.kind(), ImChannelKind::Plugin);
        let probe = adapter.probe().await.expect("probe");
        assert!(probe.ok);
        assert_eq!(probe.bot_name.as_deref(), Some("@vibex-slack-bot"));

        let sent = adapter
            .send_text(
                &ImTarget {
                    chat_id: "C12345".to_owned(),
                    thread_key: "main".to_owned(),
                },
                "hello from vibex",
                &[],
            )
            .await
            .expect("send_text");
        assert_eq!(sent.message_id, "acme.slack-connector:slack:C12345");
        assert!(adapter.is_group_trigger("@bot help").await);
        assert!(!adapter.is_group_trigger("plain chatter").await);
    }
}
