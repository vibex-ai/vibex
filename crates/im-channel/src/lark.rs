//! Lark / Feishu adapter.
//!
//! The adapter uses the long-connection event stream, so a desktop behind NAT
//! needs no public callback URL. Approval prompts go out as interactive cards
//! whose buttons carry the same one-shot action token the text fallback prints;
//! a press arrives as a `card.action.trigger` event and resolves through the
//! shared approval path.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::{RwLock, mpsc, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use vibex_core::{
    ImChannelId, ImChannelKind, ImChannelState, ImChannelStatus, ImChannelTestReport, ImLarkRegion,
    unix_timestamp_ms,
};

use crate::adapter::ImAdapter;
use crate::error::{ImError, ImResult};
use crate::types::{
    ImAttachment, ImButton, ImChatType, ImInboundEvent, ImSentMessage, ImTarget, ImThreadTarget,
};

/// The largest file a Lark message may bring in.
const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
/// The largest JSON control-plane API response body accepted from Lark.
const MAX_IM_API_JSON_BYTES: usize = 4 * 1024 * 1024;

pub struct LarkAdapter {
    channel_id: ImChannelId,
    app_id: String,
    app_secret: String,
    chat_id: Option<String>,
    client: Client,
    api_base: String,
    tenant_token: RwLock<Option<(String, i64)>>,
    token_refresh_lock: tokio::sync::Mutex<()>,
    status: Arc<Mutex<ImChannelStatus>>,
}

impl LarkAdapter {
    pub fn new(
        channel_id: ImChannelId,
        app_id: String,
        app_secret: String,
        chat_id: Option<String>,
        api_base: Option<String>,
        status: Arc<Mutex<ImChannelStatus>>,
    ) -> ImResult<Self> {
        if app_id.trim().is_empty() {
            return Err(ImError::ConfigurationInvalid(
                "Lark app id is required".to_string(),
            ));
        }
        if app_secret.trim().is_empty() {
            return Err(ImError::ConfigurationInvalid(
                "Lark app secret is required".to_string(),
            ));
        }
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .redirect(crate::im_http_redirect_policy())
            .build()
            .map_err(|_| ImError::Internal)?;
        Ok(Self {
            channel_id,
            app_id,
            app_secret,
            chat_id,
            client,
            api_base: api_base.unwrap_or_else(|| ImLarkRegion::Feishu.api_base().to_string()),
            tenant_token: RwLock::new(None),
            token_refresh_lock: tokio::sync::Mutex::new(()),
            status,
        })
    }

    pub fn channel_id(&self) -> &ImChannelId {
        &self.channel_id
    }

    pub fn spawn(
        self: &Arc<Self>,
        inbound_tx: mpsc::Sender<ImInboundEvent>,
        mut shutdown: watch::Receiver<bool>,
    ) -> JoinHandle<()> {
        let adapter = Arc::clone(self);
        tokio::spawn(async move {
            let mut backoff_secs = 1_u64;
            loop {
                if *shutdown.borrow() {
                    break;
                }
                let result = tokio::select! {
                    _ = shutdown.changed() => break,
                    result = adapter.run_connection(&inbound_tx) => result,
                };
                match result {
                    Ok(()) => {
                        backoff_secs = 1;
                        adapter.set_state(ImChannelState::Connected, None, 0);
                    }
                    Err(error) => {
                        let retry_after_ms = backoff_secs.saturating_mul(1000);
                        adapter.set_state(
                            ImChannelState::Degraded,
                            Some(error.code().to_string()),
                            retry_after_ms,
                        );
                        tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                        backoff_secs = (backoff_secs * 2).min(60);
                    }
                }
            }
            adapter.set_state(ImChannelState::Stopped, None, 0);
        })
    }

    async fn run_connection(&self, inbound_tx: &mpsc::Sender<ImInboundEvent>) -> ImResult<()> {
        let token = self.tenant_token().await?;
        let url = self.websocket_url().await?;
        let (stream, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|_| ImError::Transport)?;
        let (mut write, mut read) = stream.split();
        self.set_state(ImChannelState::Connected, None, 0);
        loop {
            let Some(message) = read.next().await else {
                break;
            };
            let message = message.map_err(|_| ImError::Transport)?;
            match message {
                Message::Binary(bytes) => {
                    if let Some(event) = decode_frame(&bytes).and_then(|frame| {
                        (frame.method == 1 && frame.payload_type == "event")
                            .then_some(frame.payload)
                            .and_then(|payload| String::from_utf8(payload).ok())
                            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                    }) && let Some(inbound) = self.parse_event(&event).await
                    {
                        self.mark_inbound();
                        if inbound_tx.send(inbound).await.is_err() {
                            break;
                        }
                    }
                }
                Message::Text(text) => {
                    if let Ok(event) = serde_json::from_str::<Value>(&text)
                        && let Some(inbound) = self.parse_event(&event).await
                    {
                        self.mark_inbound();
                        if inbound_tx.send(inbound).await.is_err() {
                            break;
                        }
                    }
                }
                Message::Ping(payload) => {
                    let _ = write.send(Message::Pong(payload)).await;
                }
                Message::Close(_) => break,
                Message::Pong(_) | Message::Frame(_) => {}
            }
        }
        let _ = write.close().await;
        let _ = token;
        Ok(())
    }

    async fn tenant_token(&self) -> ImResult<String> {
        if let Some((token, expires_at_ms)) = self.tenant_token.read().await.as_ref()
            && *expires_at_ms > unix_timestamp_ms()
        {
            return Ok(token.clone());
        }
        let _refresh_guard = self.token_refresh_lock.lock().await;
        if let Some((token, expires_at_ms)) = self.tenant_token.read().await.as_ref()
            && *expires_at_ms > unix_timestamp_ms()
        {
            return Ok(token.clone());
        }
        let response = self
            .client
            .post(format!(
                "{}/open-apis/auth/v3/tenant_access_token/internal",
                self.api_base
            ))
            .json(&json!({ "app_id": self.app_id, "app_secret": self.app_secret }))
            .send()
            .await
            .map_err(|_| ImError::Transport)?;
        let value = read_bounded_json(response, MAX_IM_API_JSON_BYTES).await?;
        if value.get("code").and_then(Value::as_i64) != Some(0) {
            return Err(provider_error(&value));
        }
        let token = value
            .get("tenant_access_token")
            .and_then(Value::as_str)
            .ok_or(ImError::AuthFailed)?
            .to_string();
        let expire = value.get("expire").and_then(Value::as_i64).unwrap_or(7200);
        *self.tenant_token.write().await = tenant_token_cache_ttl_ms(expire)
            .map(|ttl_ms| (token.clone(), unix_timestamp_ms().saturating_add(ttl_ms)));
        Ok(token)
    }

    async fn websocket_url(&self) -> ImResult<String> {
        let response = self
            .client
            .post(format!("{}/callback/ws/endpoint", self.api_base))
            .json(&json!({ "AppID": self.app_id, "AppSecret": self.app_secret }))
            .send()
            .await
            .map_err(|_| ImError::Transport)?;
        let value = read_bounded_json(response, MAX_IM_API_JSON_BYTES).await?;
        if value.get("code").and_then(Value::as_i64) != Some(0) {
            return Err(provider_error(&value));
        }
        value
            .pointer("/data/URL")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or(ImError::Transport)
    }

    async fn send_text(
        &self,
        target: &ImTarget,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        let token = self.tenant_token().await?;
        let body = message_body(text, buttons);
        let response = self
            .client
            .post(format!(
                "{}/open-apis/im/v1/messages?receive_id_type=chat_id",
                self.api_base
            ))
            .bearer_auth(token)
            .json(&json!({
                "receive_id": target.chat_id,
                "msg_type": body.msg_type,
                "content": body.content,
            }))
            .send()
            .await
            .map_err(|_| ImError::Transport)?;
        let value = read_bounded_json(response, MAX_IM_API_JSON_BYTES).await?;
        if value.get("code").and_then(Value::as_i64) != Some(0) {
            return Err(provider_error(&value));
        }
        self.mark_outbound();
        Ok(ImSentMessage {
            message_id: value
                .pointer("/data/message_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        })
    }

    async fn send_image(
        &self,
        target: &ImTarget,
        png_bytes: &[u8],
        filename: &str,
        caption_markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        let plain_caption = crate::markdown::to_plain_text(caption_markdown);
        if png_bytes.is_empty() {
            return self.send_text(target, &plain_caption, buttons).await;
        }
        let token = self.tenant_token().await?;
        let (content_type, body) = crate::adapter::encode_multipart_form_data(
            &[("image_type", "message")],
            "image",
            filename,
            "image/png",
            png_bytes,
        );
        let upload_resp = match self
            .client
            .post(format!("{}/open-apis/im/v1/images", self.api_base))
            .bearer_auth(&token)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(_) => return self.send_text(target, &plain_caption, buttons).await,
        };
        let upload_value = match read_bounded_json(upload_resp, MAX_IM_API_JSON_BYTES).await {
            Ok(v) => v,
            Err(_) => return self.send_text(target, &plain_caption, buttons).await,
        };
        let Some(image_key) = upload_value
            .pointer("/data/image_key")
            .and_then(Value::as_str)
            .filter(|k| !k.is_empty())
        else {
            return self.send_text(target, &plain_caption, buttons).await;
        };

        let send_resp = self
            .client
            .post(format!(
                "{}/open-apis/im/v1/messages?receive_id_type=chat_id",
                self.api_base
            ))
            .bearer_auth(&token)
            .json(&json!({
                "receive_id": target.chat_id,
                "msg_type": "image",
                "content": json!({ "image_key": image_key }).to_string(),
            }))
            .send()
            .await
            .map_err(|_| ImError::Transport)?;
        let send_value = read_bounded_json(send_resp, MAX_IM_API_JSON_BYTES).await?;
        if send_value.get("code").and_then(Value::as_i64) != Some(0) {
            return self.send_text(target, &plain_caption, buttons).await;
        }
        self.mark_outbound();
        let image_msg_id = send_value
            .pointer("/data/message_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        if !plain_caption.trim().is_empty() || !buttons.is_empty() {
            let _ = self.send_text(target, &plain_caption, buttons).await;
        }
        Ok(ImSentMessage {
            message_id: image_msg_id,
        })
    }

    async fn edit_text(
        &self,
        _target: &ImTarget,
        message_id: &str,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<()> {
        if message_id.is_empty() {
            return Ok(());
        }
        let token = self.tenant_token().await?;
        let body = message_body(text, buttons);
        let Some(encoded_message_id) = crate::adapter::percent_encode_path_segment(message_id)
        else {
            return Err(ImError::ConfigurationInvalid(
                "Lark message id is invalid".to_string(),
            ));
        };
        let response = self
            .client
            .put(format!(
                "{}/open-apis/im/v1/messages/{encoded_message_id}",
                self.api_base.trim_end_matches('/')
            ))
            .bearer_auth(token)
            .json(&json!({
                "msg_type": body.msg_type,
                "content": body.content,
            }))
            .send()
            .await
            .map_err(|_| ImError::Transport)?;
        let value = read_bounded_json(response, MAX_IM_API_JSON_BYTES).await?;
        if value.get("code").and_then(Value::as_i64) != Some(0) {
            return Err(provider_error(&value));
        }
        Ok(())
    }

    async fn probe(&self) -> ImResult<ImChannelTestReport> {
        let token = self.tenant_token().await?;
        let mut chat_title = None;
        if let Some(chat_id) = self.chat_id.as_deref() {
            let Some(encoded_chat_id) = crate::adapter::percent_encode_path_segment(chat_id) else {
                return Err(ImError::ConfigurationInvalid(
                    "Lark chat id is invalid".to_string(),
                ));
            };
            let response = self
                .client
                .get(format!(
                    "{}/open-apis/im/v1/chats/{encoded_chat_id}",
                    self.api_base.trim_end_matches('/')
                ))
                .bearer_auth(token)
                .send()
                .await
                .map_err(|_| ImError::Transport)?;
            let value = read_bounded_json(response, MAX_IM_API_JSON_BYTES).await?;
            if value.get("code").and_then(Value::as_i64) != Some(0) {
                return Err(provider_error(&value));
            }
            chat_title = value
                .pointer("/data/name")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        Ok(ImChannelTestReport {
            ok: true,
            bot_name: Some(self.app_id.clone()),
            chat_title,
            warnings: Vec::new(),
        })
    }

    async fn parse_event(&self, event: &Value) -> Option<ImInboundEvent> {
        if let Some(action) = self.parse_card_action(event) {
            return Some(action);
        }
        let event_type = event.pointer("/header/event_type")?.as_str()?;
        if event_type != "im.message.receive_v1" {
            return None;
        }
        let sender = event.pointer("/event/sender")?;
        if sender.get("sender_type").and_then(Value::as_str) == Some("app") {
            return None;
        }
        let message = event.pointer("/event/message")?;
        let message_type = message.get("message_type").and_then(Value::as_str)?;
        if !matches!(message_type, "text" | "image" | "file") {
            return None;
        }
        let content = message.get("content").and_then(Value::as_str)?;
        let content: Value = serde_json::from_str(content).ok()?;
        let mut text = content
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if let Some(mentions) = message.get("mentions").and_then(Value::as_array) {
            for mention in mentions {
                if let Some(key) = mention.get("key").and_then(Value::as_str) {
                    text = text.replace(key, "");
                }
            }
        }
        let attachments = self.download_lark_attachments(message).await;
        if text.trim().is_empty() && attachments.is_empty() {
            return None;
        }
        let text = text.trim().to_string();
        let chat_id = message.get("chat_id")?.as_str()?.to_string();
        let chat_type = match message.get("chat_type").and_then(Value::as_str) {
            Some("p2p") => ImChatType::Direct,
            _ => ImChatType::Group,
        };
        let thread_key = message
            .get("thread_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Some(ImInboundEvent {
            channel_id: self.channel_id.clone(),
            provider_update_id: event.pointer("/header/event_id")?.as_str()?.to_string(),
            external_chat_id: chat_id,
            chat_type,
            thread_kind: (!thread_key.is_empty()).then(|| "lark_thread".to_string()),
            thread_key,
            external_user_id: sender
                .pointer("/sender_id/open_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            sender_display_name: sender
                .pointer("/sender_id/open_id")
                .and_then(Value::as_str)
                .unwrap_or("Lark user")
                .to_string(),
            external_message_id: message
                .get("message_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            text,
            attachments,
            callback: None,
            received_at_ms: unix_timestamp_ms(),
        })
    }

    /// A card button press arrives as its own event with the button's `value`.
    fn parse_card_action(&self, event: &Value) -> Option<ImInboundEvent> {
        let event_type = event.pointer("/header/event_type")?.as_str()?;
        if event_type != "card.action.trigger" {
            return None;
        }
        let action = event.pointer("/event/action")?;
        let value = action.get("value")?;
        let action_id = value
            .get("vibex_action")
            .and_then(Value::as_str)
            .and_then(|value| vibex_core::ImActionId::parse(value).ok())?;
        let operator = event.pointer("/event/operator")?;
        let chat_id = event
            .pointer("/event/context/open_chat_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Some(ImInboundEvent {
            channel_id: self.channel_id.clone(),
            provider_update_id: event.pointer("/header/event_id")?.as_str()?.to_string(),
            external_chat_id: chat_id,
            chat_type: ImChatType::Direct,
            thread_key: String::new(),
            thread_kind: None,
            external_user_id: operator
                .pointer("/operator_id/open_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            sender_display_name: operator
                .pointer("/operator_id/open_id")
                .and_then(Value::as_str)
                .unwrap_or("Lark user")
                .to_string(),
            external_message_id: None,
            text: String::new(),
            attachments: Vec::new(),
            callback: Some(crate::types::ImCallback {
                callback_query_id: None,
                action_id: Some(action_id),
            }),
            received_at_ms: unix_timestamp_ms(),
        })
    }

    /// Downloads the image or file a Lark message carried.
    ///
    /// The resource endpoint needs the message id and the file key, both of
    /// which the message content names. A failure is reported as no attachment
    /// rather than dropping the whole message: the text may still be useful.
    async fn download_lark_attachments(&self, message: &Value) -> Vec<ImAttachment> {
        let Some(message_id) = message.get("message_id").and_then(Value::as_str) else {
            return Vec::new();
        };
        let Some(content) = message
            .get("content")
            .and_then(Value::as_str)
            .and_then(|content| serde_json::from_str::<Value>(content).ok())
        else {
            return Vec::new();
        };
        // An image message names `image_key`; a file message names `file_key`.
        // The resource endpoint wants the key under a `type` that matches.
        let (file_key, resource_type) = if let Some(key) = content
            .get("file_key")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
        {
            (key, "file")
        } else if let Some(key) = content
            .get("image_key")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
        {
            (key, "image")
        } else {
            return Vec::new();
        };
        let Ok(token) = self.tenant_token().await else {
            return Vec::new();
        };
        let (Some(encoded_message_id), Some(encoded_file_key)) = (
            crate::adapter::percent_encode_path_segment(message_id),
            crate::adapter::percent_encode_path_segment(file_key),
        ) else {
            tracing::warn!(
                channel_id = %self.channel_id,
                message_id,
                file_key,
                "Lark attachment download skipped due to invalid path segment"
            );
            return Vec::new();
        };
        let response = match self
            .client
            .get(format!(
                "{}/open-apis/im/v1/messages/{encoded_message_id}/resources/{encoded_file_key}?type={resource_type}",
                self.api_base.trim_end_matches('/')
            ))
            .bearer_auth(token)
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(
                    channel_id = %self.channel_id,
                    message_id,
                    file_key,
                    error = %error,
                    "Lark attachment download request failed"
                );
                return Vec::new();
            }
        };
        let bytes =
            match crate::adapter::read_bounded_response_bytes(response, MAX_ATTACHMENT_BYTES).await
            {
                Ok(bytes) => bytes,
                Err(crate::adapter::BoundedDownloadError::HttpStatus(status)) => {
                    tracing::warn!(
                        channel_id = %self.channel_id,
                        message_id,
                        file_key,
                        status = %status,
                        "Lark attachment download returned non-success HTTP status"
                    );
                    return Vec::new();
                }
                Err(crate::adapter::BoundedDownloadError::TooLarge) => {
                    tracing::warn!(
                        channel_id = %self.channel_id,
                        message_id,
                        file_key,
                        max_bytes = MAX_ATTACHMENT_BYTES,
                        "Lark attachment download exceeded maximum size"
                    );
                    return Vec::new();
                }
                Err(crate::adapter::BoundedDownloadError::Transport) => {
                    tracing::warn!(
                        channel_id = %self.channel_id,
                        message_id,
                        file_key,
                        "Lark attachment download stream failed"
                    );
                    return Vec::new();
                }
            };
        if bytes.is_empty() {
            return Vec::new();
        }
        vec![ImAttachment {
            file_name: content
                .get("file_name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if resource_type == "image" {
                        format!("image-{}.jpg", file_key)
                    } else {
                        "lark-file".to_string()
                    }
                }),
            mime_type: content
                .get("mime_type")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if resource_type == "image" {
                        "image/jpeg".to_string()
                    } else {
                        "application/octet-stream".to_string()
                    }
                }),
            bytes,
        }]
    }

    fn set_state(&self, state: ImChannelState, error_code: Option<String>, retry_after_ms: u64) {
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        status.state = state;
        status.since_ms = unix_timestamp_ms();
        status.generation = status.generation.saturating_add(1);
        status.last_error = error_code.map(|code| vibex_core::ImChannelErrorView {
            code,
            message: "Lark connection reported an error".to_string(),
            retry_at_ms: (retry_after_ms > 0)
                .then(|| unix_timestamp_ms().saturating_add(retry_after_ms as i64)),
        });
    }

    fn mark_inbound(&self) {
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        status.last_inbound_at_ms = Some(unix_timestamp_ms());
    }

    fn mark_outbound(&self) {
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        status.last_outbound_at_ms = Some(unix_timestamp_ms());
        status.state = ImChannelState::Connected;
    }
}

#[async_trait::async_trait]
impl ImAdapter for LarkAdapter {
    fn kind(&self) -> ImChannelKind {
        ImChannelKind::Lark
    }

    async fn send_text(
        &self,
        target: &ImTarget,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        LarkAdapter::send_text(self, target, text, buttons).await
    }

    async fn send_image(
        &self,
        target: &ImTarget,
        png_bytes: &[u8],
        filename: &str,
        caption_markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        LarkAdapter::send_image(self, target, png_bytes, filename, caption_markdown, buttons).await
    }

    async fn edit_text(
        &self,
        target: &ImTarget,
        message_id: &str,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<()> {
        LarkAdapter::edit_text(self, target, message_id, text, buttons).await
    }

    async fn answer_callback(&self, _callback_query_id: &str, _text: Option<&str>) -> ImResult<()> {
        Ok(())
    }

    async fn probe(&self) -> ImResult<ImChannelTestReport> {
        LarkAdapter::probe(self).await
    }

    async fn is_group_trigger(&self, text: &str) -> bool {
        text.trim_start().starts_with('/')
    }

    fn mark_inbound(&self) {
        LarkAdapter::mark_inbound(self);
    }

    async fn create_thread(&self, _title: &str) -> ImResult<ImThreadTarget> {
        Err(ImError::Unsupported)
    }

    async fn edit_thread_title(&self, _thread_key: &str, _title: &str) -> ImResult<()> {
        Err(ImError::Unsupported)
    }
}

/// One outbound message body: an interactive card when there are actions to
/// take, plain text otherwise.
struct MessageBody {
    msg_type: &'static str,
    content: String,
}

fn message_body(text: &str, buttons: &[ImButton]) -> MessageBody {
    if buttons.is_empty() {
        return MessageBody {
            msg_type: "text",
            content: json!({ "text": text }).to_string(),
        };
    }
    // The action value is the same one-shot token the text fallback prints, so
    // a card press and a typed code resolve through one path.
    let actions: Vec<Value> = buttons
        .iter()
        .map(|button| {
            json!({
                "tag": "button",
                "text": { "tag": "plain_text", "content": button.label },
                "type": "default",
                "value": {
                    "vibex_action": button.action_id.as_str(),
                },
            })
        })
        .collect();
    let card = json!({
        "config": { "wide_screen_mode": true },
        "elements": [
            { "tag": "div", "text": { "tag": "plain_text", "content": text } },
            { "tag": "action", "actions": actions },
        ],
    });
    MessageBody {
        msg_type: "interactive",
        content: card.to_string(),
    }
}

fn tenant_token_cache_ttl_ms(expire_secs: i64) -> Option<i64> {
    if expire_secs <= 0 {
        return None;
    }
    let cache_secs = if expire_secs > 300 {
        expire_secs - 300
    } else {
        (expire_secs / 2).max(1)
    };
    Some(cache_secs.saturating_mul(1000))
}

async fn read_bounded_json(mut response: reqwest::Response, max_bytes: usize) -> ImResult<Value> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(ImError::Transport);
    }
    let initial_capacity = response
        .content_length()
        .and_then(|length| usize::try_from(length).ok())
        .map(|length| length.min(max_bytes).min(64 * 1024))
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_capacity);
    while let Some(chunk) = response.chunk().await.map_err(|_| ImError::Transport)? {
        if bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|total| total > max_bytes)
        {
            return Err(ImError::Transport);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| ImError::Transport)
}

fn provider_error(value: &Value) -> ImError {
    ImError::ProviderRejected {
        code: value
            .get("code")
            .and_then(Value::as_i64)
            .map(|code| code.to_string())
            .unwrap_or_else(|| "lark_error".to_string()),
        message: value
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("Lark rejected the request")
            .to_string(),
    }
}

struct Frame {
    method: i32,
    payload_type: String,
    payload: Vec<u8>,
}

/// Minimal protobuf decoder for the long-connection frame envelope.
///
/// Only the fields the adapter reads are decoded; unknown fields are skipped
/// using their wire type so a newer server can add fields without breaking the
/// stream.
fn decode_frame(bytes: &[u8]) -> Option<Frame> {
    let mut cursor = 0;
    let mut method = 0;
    let mut payload_type = String::new();
    let mut payload = Vec::new();
    while cursor < bytes.len() {
        let key = read_varint(bytes, &mut cursor)?;
        let field = key >> 3;
        let wire = key & 7;
        match (field, wire) {
            (4, 0) => method = read_varint(bytes, &mut cursor)? as i32,
            (7, 2) => payload_type = read_string(bytes, &mut cursor)?,
            (8, 2) => payload = read_bytes(bytes, &mut cursor)?.to_vec(),
            _ => skip_field(bytes, &mut cursor, wire)?,
        }
    }
    Some(Frame {
        method,
        payload_type,
        payload,
    })
}

fn read_varint(bytes: &[u8], cursor: &mut usize) -> Option<u64> {
    let mut value = 0_u64;
    let mut shift = 0;
    while *cursor < bytes.len() {
        let byte = bytes[*cursor];
        *cursor += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

fn read_bytes<'a>(bytes: &'a [u8], cursor: &mut usize) -> Option<&'a [u8]> {
    let length = read_varint(bytes, cursor)? as usize;
    let end = cursor.checked_add(length)?;
    let slice = bytes.get(*cursor..end)?;
    *cursor = end;
    Some(slice)
}

fn read_string(bytes: &[u8], cursor: &mut usize) -> Option<String> {
    String::from_utf8(read_bytes(bytes, cursor)?.to_vec()).ok()
}

fn skip_field(bytes: &[u8], cursor: &mut usize, wire: u64) -> Option<()> {
    match wire {
        0 => {
            let _ = read_varint(bytes, cursor)?;
        }
        1 => *cursor = cursor.checked_add(8)?,
        2 => {
            let _ = read_bytes(bytes, cursor)?;
        }
        5 => *cursor = cursor.checked_add(4)?,
        _ => return None,
    }
    (*cursor <= bytes.len()).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    fn field(field: u64, wire: u64, payload: &[u8], out: &mut Vec<u8>) {
        varint((field << 3) | wire, out);
        if wire == 2 {
            varint(payload.len() as u64, out);
        }
        out.extend_from_slice(payload);
    }

    #[tokio::test]
    async fn parses_a_text_message_and_strips_mentions() {
        let adapter = LarkAdapter::new(
            ImChannelId::new(),
            "cli_test".to_string(),
            "secret".to_string(),
            Some("oc_test".to_string()),
            Some("http://127.0.0.1:1".to_string()),
            Arc::new(Mutex::new(ImChannelStatus::default())),
        )
        .expect("adapter");
        let event = json!({
            "header": {
                "event_type": "im.message.receive_v1",
                "event_id": "evt-1"
            },
            "event": {
                "sender": {
                    "sender_type": "user",
                    "sender_id": { "open_id": "ou_user" }
                },
                "message": {
                    "message_id": "om_1",
                    "chat_id": "oc_chat",
                    "chat_type": "group",
                    "message_type": "text",
                    "content": "{\"text\":\"@_user_1 /status\"}",
                    "mentions": [{ "key": "@_user_1" }],
                    "thread_id": "omt_1"
                }
            }
        });
        let inbound = adapter.parse_event(&event).await.expect("event");
        assert_eq!(inbound.text, "/status");
        assert_eq!(inbound.external_chat_id, "oc_chat");
        assert_eq!(inbound.external_user_id, "ou_user");
        assert_eq!(inbound.thread_key, "omt_1");
        assert_eq!(inbound.thread_kind.as_deref(), Some("lark_thread"));
    }

    #[tokio::test]
    async fn group_trigger_is_command_only() {
        let adapter = LarkAdapter::new(
            ImChannelId::new(),
            "cli_test".to_string(),
            "secret".to_string(),
            None,
            Some("http://127.0.0.1:1".to_string()),
            Arc::new(Mutex::new(ImChannelStatus::default())),
        )
        .expect("adapter");
        assert!(adapter.is_group_trigger("/status").await);
        assert!(!adapter.is_group_trigger("hello").await);
    }

    #[test]
    fn decodes_data_frame_envelope() {
        let mut bytes = Vec::new();
        field(4, 0, &[1], &mut bytes);
        field(7, 2, b"event", &mut bytes);
        field(8, 2, br#"{"header":{"event_type":"x"}}"#, &mut bytes);
        let frame = decode_frame(&bytes).expect("frame");
        assert_eq!(frame.method, 1);
        assert_eq!(frame.payload_type, "event");
        assert_eq!(frame.payload, br#"{"header":{"event_type":"x"}}"#.to_vec());
    }

    async fn spawn_mock_lark_server(router: axum::Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock lark server");
        let addr = listener.local_addr().expect("mock addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        (format!("http://{addr}"), handle)
    }

    fn mock_lark_adapter(api_base: String) -> LarkAdapter {
        LarkAdapter::new(
            ImChannelId::new(),
            "cli_test".to_string(),
            "secret".to_string(),
            Some("oc_test".to_string()),
            Some(api_base),
            Arc::new(Mutex::new(ImChannelStatus::default())),
        )
        .expect("adapter")
    }

    #[tokio::test]
    async fn attachment_download_rejects_non_2xx_http_responses() {
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        use axum::routing::{get, post};

        let router = axum::Router::new()
            .route(
                "/open-apis/auth/v3/tenant_access_token/internal",
                post(|| async {
                    axum::Json(json!({
                        "code": 0,
                        "tenant_access_token": "t-token",
                        "expire": 7200
                    }))
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_404/resources/img_missing",
                get(|| async {
                    (
                        StatusCode::NOT_FOUND,
                        r#"{"code":234001,"msg":"resource not found"}"#,
                    )
                        .into_response()
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_500/resources/img_err",
                get(|| async {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "<html><body>500 Internal Server Error</body></html>",
                    )
                        .into_response()
                }),
            );
        let (api_base, server) = spawn_mock_lark_server(router).await;
        let adapter = mock_lark_adapter(api_base);

        for (message_id, image_key) in [("om_404", "img_missing"), ("om_500", "img_err")] {
            let message = json!({
                "message_id": message_id,
                "content": json!({ "image_key": image_key }).to_string(),
            });
            let attachments = adapter.download_lark_attachments(&message).await;
            assert!(
                attachments.is_empty(),
                "non-2xx response for {message_id}/{image_key} must not become an attachment"
            );
        }

        server.abort();
    }

    #[tokio::test]
    async fn attachment_download_stream_caps_oversized_responses_and_content_length() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::body::Body;
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::{get, post};

        let streamed_bytes = Arc::new(AtomicUsize::new(0));
        let streamed_bytes_handler = Arc::clone(&streamed_bytes);
        let content_length_served = Arc::new(AtomicUsize::new(0));
        let content_length_handler = Arc::clone(&content_length_served);

        let router = axum::Router::new()
            .route(
                "/open-apis/auth/v3/tenant_access_token/internal",
                post(|| async {
                    axum::Json(json!({
                        "code": 0,
                        "tenant_access_token": "t-token",
                        "expire": 7200
                    }))
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_stream/resources/file_huge",
                get(move || {
                    let counter = Arc::clone(&streamed_bytes_handler);
                    async move {
                        let chunk = vec![b'x'; 256 * 1024];
                        let total_chunks = 400_usize; // 100 MiB if not aborted
                        let stream = futures_util::stream::unfold(0_usize, move |sent| {
                            let counter = Arc::clone(&counter);
                            let chunk = chunk.clone();
                            async move {
                                if sent >= total_chunks {
                                    return None;
                                }
                                counter.fetch_add(chunk.len(), Ordering::SeqCst);
                                Some((Ok::<_, std::io::Error>(chunk), sent + 1))
                            }
                        });
                        (StatusCode::OK, Body::from_stream(stream)).into_response()
                    }
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_cl/resources/file_cl",
                get(move || {
                    let counter = Arc::clone(&content_length_handler);
                    async move {
                        let declared = MAX_ATTACHMENT_BYTES + 4096;
                        let stream = futures_util::stream::unfold(false, move |done| {
                            let counter = Arc::clone(&counter);
                            async move {
                                if done {
                                    return None;
                                }
                                counter.fetch_add(declared, Ordering::SeqCst);
                                Some((Ok::<_, std::io::Error>(vec![b'y'; declared]), true))
                            }
                        });
                        (
                            StatusCode::OK,
                            [(header::CONTENT_LENGTH, declared.to_string())],
                            Body::from_stream(stream),
                        )
                            .into_response()
                    }
                }),
            );
        let (api_base, server) = spawn_mock_lark_server(router).await;
        let adapter = mock_lark_adapter(api_base);

        // Chunked stream with no Content-Length must abort as soon as MAX_ATTACHMENT_BYTES is crossed.
        let chunked_msg = json!({
            "message_id": "om_stream",
            "content": json!({ "file_key": "file_huge", "file_name": "huge.bin" }).to_string(),
        });
        assert!(
            adapter
                .download_lark_attachments(&chunked_msg)
                .await
                .is_empty()
        );
        let produced = streamed_bytes.load(Ordering::SeqCst);
        assert!(
            produced > MAX_ATTACHMENT_BYTES && produced < 30 * 1024 * 1024,
            "streaming download should abort near MAX_ATTACHMENT_BYTES without reading 100 MiB, produced={produced}"
        );

        // Oversized Content-Length must be rejected upfront.
        let cl_msg = json!({
            "message_id": "om_cl",
            "content": json!({ "file_key": "file_cl", "file_name": "cl.bin" }).to_string(),
        });
        assert!(adapter.download_lark_attachments(&cl_msg).await.is_empty());

        server.abort();
    }

    #[tokio::test]
    async fn attachment_download_percent_encodes_path_parameters() {
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        use axum::routing::post;

        let captured_uri = Arc::new(Mutex::new(None::<String>));
        let captured_uri_handler = Arc::clone(&captured_uri);

        let router = axum::Router::new()
            .route(
                "/open-apis/auth/v3/tenant_access_token/internal",
                post(|| async {
                    axum::Json(json!({
                        "code": 0,
                        "tenant_access_token": "t-token",
                        "expire": 7200
                    }))
                }),
            )
            .fallback(move |req: axum::extract::Request| {
                let captured = Arc::clone(&captured_uri_handler);
                async move {
                    *captured.lock().unwrap() = Some(req.uri().to_string());
                    (StatusCode::OK, b"PNGDATA".to_vec()).into_response()
                }
            });
        let (api_base, server) = spawn_mock_lark_server(router).await;
        let adapter = mock_lark_adapter(api_base);

        let message = json!({
            "message_id": "om_1/../admin?injected=1",
            "content": json!({ "image_key": "img_1/../../secret#frag" }).to_string(),
        });
        let attachments = adapter.download_lark_attachments(&message).await;
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].bytes, b"PNGDATA");
        assert_eq!(
            captured_uri.lock().unwrap().as_deref(),
            Some(
                "/open-apis/im/v1/messages/om_1%2F..%2Fadmin%3Finjected%3D1/resources/img_1%2F..%2F..%2Fsecret%23frag?type=image"
            )
        );

        // Dot segments (`..` / `.`) must be rejected outright without sending a traversal request.
        *captured_uri.lock().unwrap() = None;
        let dot_message = json!({
            "message_id": "..",
            "content": json!({ "image_key": "img_ok" }).to_string(),
        });
        assert!(
            adapter
                .download_lark_attachments(&dot_message)
                .await
                .is_empty()
        );
        assert_eq!(*captured_uri.lock().unwrap(), None);

        server.abort();
    }

    #[test]
    fn tenant_token_cache_ttl_handles_standard_short_and_non_positive_expire() {
        assert_eq!(tenant_token_cache_ttl_ms(-10), None);
        assert_eq!(tenant_token_cache_ttl_ms(0), None);
        assert_eq!(tenant_token_cache_ttl_ms(1), Some(1_000));
        assert_eq!(tenant_token_cache_ttl_ms(2), Some(1_000));
        assert_eq!(tenant_token_cache_ttl_ms(120), Some(60_000));
        assert_eq!(tenant_token_cache_ttl_ms(300), Some(150_000));
        assert_eq!(tenant_token_cache_ttl_ms(301), Some(1_000));
        assert_eq!(tenant_token_cache_ttl_ms(7200), Some(6_900_000));
        assert_eq!(tenant_token_cache_ttl_ms(i64::MAX), Some(i64::MAX));
    }

    #[tokio::test]
    async fn tenant_token_refreshes_single_flight_and_caches_short_ttl() {
        use axum::routing::post;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let token_hits = Arc::new(AtomicUsize::new(0));
        let token_hits_handler = Arc::clone(&token_hits);

        let router = axum::Router::new().route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(move || {
                let hits = Arc::clone(&token_hits_handler);
                async move {
                    let count = hits.fetch_add(1, Ordering::SeqCst) + 1;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    axum::Json(json!({
                        "code": 0,
                        "tenant_access_token": format!("t-short-{count}"),
                        "expire": 120
                    }))
                }
            }),
        );
        let (api_base, server) = spawn_mock_lark_server(router).await;
        let adapter = Arc::new(mock_lark_adapter(api_base));

        // Launch 8 concurrent callers; single-flight lock must issue only 1 HTTP request.
        let results = futures_util::future::join_all((0..8).map(|_| {
            let adapter = Arc::clone(&adapter);
            async move { adapter.tenant_token().await }
        }))
        .await;
        for result in results {
            assert_eq!(result.expect("token"), "t-short-1");
        }
        assert_eq!(token_hits.load(Ordering::SeqCst), 1);

        // Short-TTL token (`expire: 120`) must remain cached on subsequent calls instead of thrashing.
        assert_eq!(
            adapter.tenant_token().await.expect("cached token"),
            "t-short-1"
        );
        assert_eq!(token_hits.load(Ordering::SeqCst), 1);

        server.abort();
    }

    #[tokio::test]
    async fn tenant_token_does_not_cache_non_positive_expire() {
        use axum::routing::post;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let token_hits = Arc::new(AtomicUsize::new(0));
        let token_hits_handler = Arc::clone(&token_hits);

        let router = axum::Router::new().route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(move || {
                let hits = Arc::clone(&token_hits_handler);
                async move {
                    let count = hits.fetch_add(1, Ordering::SeqCst) + 1;
                    let expire = if count == 1 { 0 } else { -10 };
                    axum::Json(json!({
                        "code": 0,
                        "tenant_access_token": format!("t-ephemeral-{count}"),
                        "expire": expire
                    }))
                }
            }),
        );
        let (api_base, server) = spawn_mock_lark_server(router).await;
        let adapter = mock_lark_adapter(api_base);

        assert_eq!(
            adapter.tenant_token().await.expect("first token"),
            "t-ephemeral-1"
        );
        assert!(adapter.tenant_token.read().await.is_none());
        assert_eq!(
            adapter.tenant_token().await.expect("second token"),
            "t-ephemeral-2"
        );
        assert!(adapter.tenant_token.read().await.is_none());
        assert_eq!(token_hits.load(Ordering::SeqCst), 2);

        server.abort();
    }

    #[tokio::test]
    async fn json_api_rejects_oversized_responses_as_transport_error() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::body::Body;
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::{get, post};

        let streamed_bytes = Arc::new(AtomicUsize::new(0));
        let streamed_bytes_handler = Arc::clone(&streamed_bytes);

        let oversized_token_router = axum::Router::new().route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(move || {
                let counter = Arc::clone(&streamed_bytes_handler);
                async move {
                    let chunk = vec![b'a'; 256 * 1024];
                    let total_chunks = 128_usize; // 32 MiB if not aborted
                    let stream = futures_util::stream::unfold(0_usize, move |sent| {
                        let counter = Arc::clone(&counter);
                        let chunk = chunk.clone();
                        async move {
                            if sent >= total_chunks {
                                return None;
                            }
                            let piece = if sent == 0 {
                                let mut prefix = br#"{"code":0,"tenant_access_token":""#.to_vec();
                                prefix.extend_from_slice(&chunk);
                                prefix
                            } else {
                                chunk
                            };
                            counter.fetch_add(piece.len(), Ordering::SeqCst);
                            Some((Ok::<_, std::io::Error>(piece), sent + 1))
                        }
                    });
                    (StatusCode::OK, Body::from_stream(stream)).into_response()
                }
            }),
        );
        let (token_api_base, token_server) = spawn_mock_lark_server(oversized_token_router).await;
        let token_adapter = mock_lark_adapter(token_api_base);

        let err = token_adapter
            .tenant_token()
            .await
            .expect_err("oversized chunked JSON response must fail");
        assert!(matches!(err, ImError::Transport));
        let produced = streamed_bytes.load(Ordering::SeqCst);
        assert!(
            produced > MAX_IM_API_JSON_BYTES && produced < 16 * 1024 * 1024,
            "streaming JSON cap should abort near MAX_IM_API_JSON_BYTES without reading 32 MiB, produced={produced}"
        );
        token_server.abort();

        // Also verify Content-Length > 4 MiB is rejected on probe().
        let probe_router = axum::Router::new()
            .route(
                "/open-apis/auth/v3/tenant_access_token/internal",
                post(|| async {
                    axum::Json(json!({
                        "code": 0,
                        "tenant_access_token": "t-ok",
                        "expire": 7200
                    }))
                }),
            )
            .route(
                "/open-apis/im/v1/chats/oc_test",
                get(|| async {
                    let declared = MAX_IM_API_JSON_BYTES + 1024;
                    (
                        StatusCode::OK,
                        [(header::CONTENT_LENGTH, declared.to_string())],
                        vec![b' '; declared],
                    )
                        .into_response()
                }),
            );
        let (probe_api_base, probe_server) = spawn_mock_lark_server(probe_router).await;
        let probe_adapter = mock_lark_adapter(probe_api_base);

        let probe_err = probe_adapter
            .probe()
            .await
            .expect_err("oversized probe JSON must fail");
        assert!(matches!(probe_err, ImError::Transport));
        probe_server.abort();
    }

    #[test]
    fn lark_adapter_status_updates_recover_from_poisoned_mutex() {
        let status = Arc::new(Mutex::new(ImChannelStatus::default()));
        let adapter = LarkAdapter::new(
            ImChannelId::new(),
            "cli_test".to_string(),
            "secret".to_string(),
            Some("oc_test".to_string()),
            None,
            Arc::clone(&status),
        )
        .expect("adapter");

        let status_for_poison = Arc::clone(&status);
        let _ = std::thread::spawn(move || {
            let _guard = status_for_poison.lock().unwrap();
            panic!("intentional lark status poison");
        })
        .join();
        assert!(status.is_poisoned());

        adapter.set_state(
            ImChannelState::Degraded,
            Some("ws_closed".to_string()),
            2_000,
        );
        adapter.mark_inbound();
        adapter.mark_outbound();

        let guard = status.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(guard.state, ImChannelState::Connected);
        assert_eq!(guard.generation, 1);
        assert!(guard.last_inbound_at_ms.is_some());
        assert!(guard.last_outbound_at_ms.is_some());
        assert_eq!(
            guard.last_error.as_ref().map(|e| e.code.as_str()),
            Some("ws_closed")
        );
    }

    #[tokio::test]
    async fn lark_adapter_enforces_hardened_redirect_hop_limit_and_allows_local_redirect() {
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::{get, post};

        let router = axum::Router::new()
            .route(
                "/open-apis/auth/v3/tenant_access_token/internal",
                post(|| async {
                    axum::Json(json!({
                        "code": 0,
                        "tenant_access_token": "t-token",
                        "expire": 7200
                    }))
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_redir/resources/img_one_hop",
                get(|| async {
                    (StatusCode::FOUND, [(header::LOCATION, "/cdn/final.jpg")]).into_response()
                }),
            )
            .route(
                "/cdn/final.jpg",
                get(|| async { (StatusCode::OK, b"LARKIMG".to_vec()).into_response() }),
            )
            .route(
                "/open-apis/im/v1/messages/om_loop/resources/img_too_many",
                get(|| async {
                    (StatusCode::FOUND, [(header::LOCATION, "/hop/1")]).into_response()
                }),
            )
            .route(
                "/hop/{n}",
                get(
                    |axum::extract::Path(n): axum::extract::Path<usize>| async move {
                        if n < 8 {
                            (
                                StatusCode::FOUND,
                                [(header::LOCATION, format!("/hop/{}", n + 1))],
                            )
                                .into_response()
                        } else {
                            (StatusCode::OK, b"SHOULD_NOT_REACH".to_vec()).into_response()
                        }
                    },
                ),
            );
        let (api_base, server) = spawn_mock_lark_server(router).await;
        let adapter = mock_lark_adapter(api_base);

        // 1-hop local redirect succeeds.
        let one_hop_msg = json!({
            "message_id": "om_redir",
            "content": json!({ "image_key": "img_one_hop" }).to_string(),
        });
        let attachments = adapter.download_lark_attachments(&one_hop_msg).await;
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].bytes, b"LARKIMG");

        // >5 redirect hops is rejected by im_http_redirect_policy (default reqwest allows 10).
        let loop_msg = json!({
            "message_id": "om_loop",
            "content": json!({ "image_key": "img_too_many" }).to_string(),
        });
        assert!(
            adapter
                .download_lark_attachments(&loop_msg)
                .await
                .is_empty(),
            "LarkAdapter must reject redirect chains exceeding 5 hops"
        );

        server.abort();
    }
}
