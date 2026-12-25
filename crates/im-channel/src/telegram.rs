use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use vibex_core::{
    ImActionId, ImChannelId, ImChannelState, ImChannelStatus, ImChannelTestReport,
    unix_timestamp_ms,
};

use crate::adapter::ImAdapter;
use crate::error::{ImError, ImResult};
use crate::types::{
    ImAttachment, ImButton, ImCallback, ImChatType, ImCommandSpec, ImInboundEvent, ImSentMessage,
    ImTarget, ImThreadTarget,
};

const TELEGRAM_API_BASE: &str = "https://api.telegram.org";

/// The only emoji Telegram accepts as a reaction.
///
/// The vocabulary is the provider's, not a preference: anything outside it is a
/// `400`, so the channel checks before it asks. `❤‍🔥` carries a zero-width
/// joiner and is spelled out rather than composed.
const TELEGRAM_REACTION_EMOJI: &[&str] = &[
    "👍",
    "👎",
    "❤",
    "🔥",
    "🥰",
    "👏",
    "😁",
    "🤔",
    "🤯",
    "😱",
    "🤬",
    "😢",
    "🎉",
    "🤩",
    "🤮",
    "💩",
    "🙏",
    "👌",
    "🕊",
    "🤡",
    "🥱",
    "🥴",
    "😍",
    "🐳",
    "❤‍🔥",
    "🌚",
    "🌭",
    "💯",
    "🤣",
    "⚡",
    "🍌",
    "🏆",
    "💔",
    "🤨",
    "😐",
    "🍓",
    "🍾",
    "😴",
    "😄",
    "😑",
    "😇",
];

/// The largest file a chat message may bring in.
///
/// The bot API itself refuses files over 20 MB, and a prompt carrying a large
/// binary is rarely what the user meant. The channel caps well below that so a
/// paste of a disk image is rejected with a reason instead of timing out.
const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
/// The largest JSON control-plane API response body accepted from Telegram.
const MAX_IM_API_JSON_BYTES: usize = 4 * 1024 * 1024;

/// Whether a document is worth handing to the Agent.
fn is_accepted_document(mime_type: &str) -> bool {
    let mime = mime_type.to_ascii_lowercase();
    mime.starts_with("image/")
        || mime.starts_with("text/")
        || matches!(
            mime.as_str(),
            "application/json" | "application/pdf" | "application/x-ndjson"
        )
}

pub struct TelegramAdapter {
    channel_id: ImChannelId,
    token: String,
    chat_id: String,
    require_mention_in_groups: bool,
    client: Client,
    api_base: String,
    bot_username: tokio::sync::RwLock<Option<String>>,
    status: Arc<Mutex<ImChannelStatus>>,
}

impl TelegramAdapter {
    pub fn new(
        channel_id: ImChannelId,
        token: String,
        chat_id: String,
        require_mention_in_groups: bool,
        api_base: Option<String>,
        status: Arc<Mutex<ImChannelStatus>>,
    ) -> ImResult<Self> {
        if token.trim().is_empty() {
            return Err(ImError::ConfigurationInvalid(
                "Telegram bot token is required".to_string(),
            ));
        }
        if chat_id.trim().is_empty() {
            return Err(ImError::ConfigurationInvalid(
                "Telegram chat id is required".to_string(),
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
            token,
            chat_id,
            require_mention_in_groups,
            client,
            api_base: api_base.unwrap_or_else(|| TELEGRAM_API_BASE.to_string()),
            bot_username: tokio::sync::RwLock::new(None),
            status,
        })
    }

    pub fn channel_id(&self) -> &ImChannelId {
        &self.channel_id
    }

    pub fn status(&self) -> Arc<Mutex<ImChannelStatus>> {
        Arc::clone(&self.status)
    }

    fn url(&self, method: &str) -> String {
        format!("{}/bot{}/{}", self.api_base, self.token, method)
    }

    /// Starts the long-poll loop. The returned task stops when `shutdown`
    /// flips to true.
    pub fn spawn(
        self: &Arc<Self>,
        inbound_tx: mpsc::Sender<ImInboundEvent>,
        mut shutdown: watch::Receiver<bool>,
    ) -> JoinHandle<()> {
        let adapter = Arc::clone(self);
        tokio::spawn(async move {
            let _ = adapter.refresh_bot_username().await;
            let mut offset: Option<i64> = None;
            let mut backoff_secs = 1_u64;
            loop {
                if *shutdown.borrow() {
                    break;
                }
                let result = tokio::select! {
                    _ = shutdown.changed() => break,
                    result = adapter.get_updates(offset) => result,
                };
                match result {
                    Ok(updates) => {
                        adapter.set_state(ImChannelState::Connected, None, 0);
                        backoff_secs = 1;
                        for update in updates {
                            if let Some(update_id) = update.get("update_id").and_then(Value::as_i64)
                            {
                                offset = Some(update_id.saturating_add(1));
                            }
                            if let Some(event) = adapter.parse_update(&update).await
                                && inbound_tx.send(event).await.is_err()
                            {
                                return;
                            }
                        }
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

    async fn get_updates(&self, offset: Option<i64>) -> ImResult<Vec<Value>> {
        let mut body = json!({
            "timeout": 25,
            "allowed_updates": ["message", "callback_query"],
        });
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        let response = self
            .client
            .post(self.url("getUpdates"))
            .json(&body)
            .send()
            .await
            .map_err(|_| ImError::Transport)?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ImError::AuthFailed);
        }
        let too_many_requests = status == reqwest::StatusCode::TOO_MANY_REQUESTS;
        let value = read_bounded_json(response, MAX_IM_API_JSON_BYTES).await?;
        if too_many_requests || value.get("error_code").and_then(Value::as_i64) == Some(429) {
            return Err(ImError::RateLimited {
                retry_after_ms: retry_after_ms(&value),
            });
        }
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(provider_error(&value));
        }
        Ok(value
            .get("result")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    async fn refresh_bot_username(&self) -> ImResult<()> {
        let value = self.call("getMe", json!({})).await?;
        let username = value
            .get("username")
            .and_then(Value::as_str)
            .map(str::to_string);
        *self.bot_username.write().await = username;
        Ok(())
    }

    async fn call(&self, method: &str, body: Value) -> ImResult<Value> {
        let response = self
            .client
            .post(self.url(method))
            .json(&body)
            .send()
            .await
            .map_err(|_| ImError::Transport)?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ImError::AuthFailed);
        }
        let too_many_requests = status == reqwest::StatusCode::TOO_MANY_REQUESTS;
        let value = read_bounded_json(response, MAX_IM_API_JSON_BYTES).await?;
        if too_many_requests || value.get("error_code").and_then(Value::as_i64) == Some(429) {
            return Err(ImError::RateLimited {
                retry_after_ms: retry_after_ms(&value),
            });
        }
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(provider_error(&value));
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn parse_update(&self, update: &Value) -> Option<ImInboundEvent> {
        let received_at_ms = unix_timestamp_ms();
        if let Some(message) = update.get("message") {
            let from = message.get("from")?;
            if from.get("is_bot").and_then(Value::as_bool) == Some(true) {
                return None;
            }
            let chat = message.get("chat")?;
            let external_chat_id = chat.get("id")?.as_i64()?.to_string();
            let text = message
                .get("text")
                .or_else(|| message.get("caption"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            // A photo or a document carries no text; without this the message
            // would parse as an empty prompt and be dropped before the service
            // ever saw the file.
            let attachments = self.download_attachments(message).await.unwrap_or_default();
            let chat_type = match chat.get("type").and_then(Value::as_str) {
                Some("private") => ImChatType::Direct,
                _ => ImChatType::Group,
            };
            let thread_key = message
                .get("message_thread_id")
                .and_then(Value::as_i64)
                .map(|id| id.to_string())
                .unwrap_or_default();
            Some(ImInboundEvent {
                channel_id: self.channel_id.clone(),
                provider_update_id: update.get("update_id")?.as_i64()?.to_string(),
                external_chat_id,
                chat_type,
                thread_kind: (!thread_key.is_empty()).then(|| "telegram_forum_topic".to_string()),
                thread_key,
                external_user_id: from.get("id")?.as_i64()?.to_string(),
                sender_display_name: sender_name(from),
                external_message_id: message
                    .get("message_id")
                    .and_then(Value::as_i64)
                    .map(|id| id.to_string()),
                text,
                attachments,
                callback: None,
                received_at_ms,
            })
        } else if let Some(callback) = update.get("callback_query") {
            let from = callback.get("from")?;
            let message = callback.get("message")?;
            let chat = message.get("chat")?;
            let external_chat_id = chat.get("id")?.as_i64()?.to_string();
            let thread_key = message
                .get("message_thread_id")
                .and_then(Value::as_i64)
                .map(|id| id.to_string())
                .unwrap_or_default();
            let action_id = callback
                .get("data")
                .and_then(Value::as_str)
                .and_then(|value| ImActionId::parse(value).ok());
            Some(ImInboundEvent {
                channel_id: self.channel_id.clone(),
                provider_update_id: update.get("update_id")?.as_i64()?.to_string(),
                external_chat_id,
                chat_type: ImChatType::Group,
                thread_kind: (!thread_key.is_empty()).then(|| "telegram_forum_topic".to_string()),
                thread_key,
                external_user_id: from.get("id")?.as_i64()?.to_string(),
                sender_display_name: sender_name(from),
                external_message_id: message
                    .get("message_id")
                    .and_then(Value::as_i64)
                    .map(|id| id.to_string()),
                text: String::new(),
                attachments: Vec::new(),
                callback: Some(ImCallback {
                    callback_query_id: callback
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    action_id,
                }),
                received_at_ms,
            })
        } else {
            None
        }
    }

    pub async fn send_text(
        &self,
        target: &ImTarget,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        self.send_rendered(target, text, buttons, false).await
    }

    /// Sends Markdown as Telegram HTML, falling back to the raw text when
    /// Telegram refuses the entities.
    ///
    /// A refusal is recoverable and must not cost the answer: the same bytes
    /// that failed as markup are still valid as plain text. Losing a reply to a
    /// stray `<` in a code sample would be a worse outcome than losing its
    /// bold.
    pub async fn send_markdown(
        &self,
        target: &ImTarget,
        markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        match self.send_rendered(target, markdown, buttons, true).await {
            Err(error) if is_entity_error(&error) => {
                self.send_rendered(target, markdown, buttons, false).await
            }
            result => result,
        }
    }

    async fn send_rendered(
        &self,
        target: &ImTarget,
        text: &str,
        buttons: &[ImButton],
        render: bool,
    ) -> ImResult<ImSentMessage> {
        let text = if render {
            crate::markdown::to_telegram_html(text)
        } else {
            text.to_string()
        };
        let body = self.message_body(target, &text, buttons, render);
        // Retry policy belongs to the outbox: it knows the message priority and
        // whether the caller is waiting, and a second sleep here would stack on
        // top of that. Report the provider's own cool-down and let it decide.
        let result = self.call("sendMessage", body).await?;
        self.mark_outbound();
        let message_id = result
            .get("message_id")
            .and_then(Value::as_i64)
            .map(|id| id.to_string())
            .ok_or(ImError::ProviderRejected {
                code: "telegram_missing_message_id".to_string(),
                message: "Telegram did not return a message id".to_string(),
            })?;
        Ok(ImSentMessage { message_id })
    }

    /// Sends a PNG snapshot via Telegram `sendPhoto`, falling back to plain-text
    /// caption on HTML entity rejection or to [`TelegramAdapter::send_markdown`]
    /// if the photo upload is rejected.
    pub async fn send_image(
        &self,
        target: &ImTarget,
        png_bytes: &[u8],
        filename: &str,
        caption_markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        if png_bytes.is_empty() {
            return self.send_markdown(target, caption_markdown, buttons).await;
        }
        let html_caption =
            truncate_telegram_caption(&crate::markdown::to_telegram_html(caption_markdown), 1024);
        match self
            .send_photo_multipart(target, png_bytes, filename, &html_caption, buttons, true)
            .await
        {
            Ok(sent) => Ok(sent),
            Err(error) if is_entity_error(&error) => {
                let plain_caption = truncate_telegram_caption(
                    &crate::markdown::to_plain_text(caption_markdown),
                    1024,
                );
                match self
                    .send_photo_multipart(
                        target,
                        png_bytes,
                        filename,
                        &plain_caption,
                        buttons,
                        false,
                    )
                    .await
                {
                    Ok(sent) => Ok(sent),
                    Err(_) => self.send_markdown(target, caption_markdown, buttons).await,
                }
            }
            Err(_) => self.send_markdown(target, caption_markdown, buttons).await,
        }
    }

    async fn send_photo_multipart(
        &self,
        target: &ImTarget,
        png_bytes: &[u8],
        filename: &str,
        caption: &str,
        buttons: &[ImButton],
        html_parse_mode: bool,
    ) -> ImResult<ImSentMessage> {
        let mut fields: Vec<(&str, String)> = vec![("chat_id", target.chat_id.clone())];
        if !target.thread_key.is_empty() {
            fields.push(("message_thread_id", target.thread_key.clone()));
        }
        if !caption.trim().is_empty() {
            fields.push(("caption", caption.to_string()));
            if html_parse_mode {
                fields.push(("parse_mode", "HTML".to_string()));
            }
        }
        if !buttons.is_empty() {
            let width = button_row_width(buttons);
            let rows: Vec<Vec<Value>> = buttons
                .chunks(width)
                .map(|row| {
                    row.iter()
                        .map(|button| {
                            json!({
                                "text": button.label,
                                "callback_data": button.action_id.as_str(),
                            })
                        })
                        .collect()
                })
                .collect();
            let markup = json!({ "inline_keyboard": rows }).to_string();
            fields.push(("reply_markup", markup));
        }

        let field_refs: Vec<(&str, &str)> = fields
            .iter()
            .map(|(key, val)| (*key, val.as_str()))
            .collect();
        let (content_type, body) = crate::adapter::encode_multipart_form_data(
            &field_refs,
            "photo",
            filename,
            "image/png",
            png_bytes,
        );

        let response = self
            .client
            .post(self.url("sendPhoto"))
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body)
            .send()
            .await
            .map_err(|_| ImError::Transport)?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ImError::AuthFailed);
        }
        let too_many_requests = status == reqwest::StatusCode::TOO_MANY_REQUESTS;
        let value = read_bounded_json(response, MAX_IM_API_JSON_BYTES).await?;
        if too_many_requests || value.get("error_code").and_then(Value::as_i64) == Some(429) {
            return Err(ImError::RateLimited {
                retry_after_ms: retry_after_ms(&value),
            });
        }
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(provider_error(&value));
        }
        self.mark_outbound();
        let message_id = value
            .pointer("/result/message_id")
            .and_then(Value::as_i64)
            .map(|id| id.to_string())
            .ok_or(ImError::ProviderRejected {
                code: "telegram_missing_message_id".to_string(),
                message: "Telegram did not return a message id".to_string(),
            })?;
        Ok(ImSentMessage { message_id })
    }

    pub async fn edit_text(
        &self,
        target: &ImTarget,
        message_id: &str,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<()> {
        self.edit_rendered(target, message_id, text, buttons, false)
            .await
    }

    /// Replaces a message with rendered Markdown, falling back to plain text.
    pub async fn edit_markdown(
        &self,
        target: &ImTarget,
        message_id: &str,
        markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<()> {
        match self
            .edit_rendered(target, message_id, markdown, buttons, true)
            .await
        {
            Err(error) if is_entity_error(&error) => {
                self.edit_rendered(target, message_id, markdown, buttons, false)
                    .await
            }
            result => result,
        }
    }

    async fn edit_rendered(
        &self,
        target: &ImTarget,
        message_id: &str,
        text: &str,
        buttons: &[ImButton],
        render: bool,
    ) -> ImResult<()> {
        let text = if render {
            crate::markdown::to_telegram_html(text)
        } else {
            text.to_string()
        };
        let mut body = self.message_body(target, &text, buttons, render);
        body["message_id"] = json!(message_id);
        self.call("editMessageText", body).await?;
        self.mark_outbound();
        Ok(())
    }

    /// The shared `text` body of `sendMessage` and `editMessageText`.
    fn message_body(
        &self,
        target: &ImTarget,
        text: &str,
        buttons: &[ImButton],
        render: bool,
    ) -> Value {
        let mut body = json!({
            "chat_id": target.chat_id,
            "text": text,
            "disable_web_page_preview": true,
        });
        if render {
            body["parse_mode"] = json!("HTML");
        }
        if !target.thread_key.is_empty() {
            body["message_thread_id"] = json!(target.thread_key);
        }
        if !buttons.is_empty() {
            let width = button_row_width(buttons);
            let rows: Vec<Vec<Value>> = buttons
                .chunks(width)
                .map(|row| {
                    row.iter()
                        .map(|button| {
                            json!({
                                "text": button.label,
                                "callback_data": button.action_id.as_str(),
                            })
                        })
                        .collect()
                })
                .collect();
            body["reply_markup"] = json!({ "inline_keyboard": rows });
        }
        body
    }

    /// Sets the bot's reaction on a message.
    ///
    /// Telegram accepts a fixed emoji vocabulary for reactions and answers
    /// anything else with a 400; an emoji outside it is skipped instead. An
    /// empty emoji clears the reaction, which is how the Agent withdrawing its
    /// mark reaches the chat.
    pub async fn set_reaction(
        &self,
        target: &ImTarget,
        message_id: &str,
        emoji: &str,
    ) -> ImResult<()> {
        let Ok(message_id) = message_id.parse::<i64>() else {
            return Err(ImError::Unsupported);
        };
        let Some(reaction) = reaction_payload(emoji) else {
            return Err(ImError::Unsupported);
        };
        self.call(
            "setMessageReaction",
            json!({
                "chat_id": target.chat_id,
                "message_id": message_id,
                "reaction": reaction,
            }),
        )
        .await?;
        self.mark_outbound();
        Ok(())
    }

    /// Publishes the slash-command menu a client shows in its `/` picker.
    ///
    /// Telegram only accepts lowercase names of letters, digits and underscore,
    /// so anything else is dropped rather than sent and rejected.
    pub async fn register_commands(&self, commands: &[ImCommandSpec]) -> ImResult<()> {
        let commands: Vec<Value> = commands
            .iter()
            .filter_map(|spec| {
                let name = spec.command.trim_start_matches('/').to_ascii_lowercase();
                if name.is_empty()
                    || name.len() > 32
                    || !name.chars().all(|character| {
                        character.is_ascii_lowercase()
                            || character.is_ascii_digit()
                            || character == '_'
                    })
                {
                    return None;
                }
                let description: String = spec.description.chars().take(256).collect();
                Some(json!({ "command": name, "description": description }))
            })
            .collect();
        if commands.is_empty() {
            return Ok(());
        }
        self.call("setMyCommands", json!({ "commands": commands }))
            .await?;
        Ok(())
    }

    pub async fn answer_callback(
        &self,
        callback_query_id: &str,
        text: Option<&str>,
    ) -> ImResult<()> {
        let mut body = json!({ "callback_query_id": callback_query_id });
        if let Some(text) = text {
            body["text"] = json!(text);
        }
        let _ = self.call("answerCallbackQuery", body).await;
        Ok(())
    }

    pub async fn create_forum_topic(&self, title: &str) -> ImResult<String> {
        let value = self
            .call(
                "createForumTopic",
                json!({ "chat_id": self.chat_id, "name": truncate_title(title) }),
            )
            .await?;
        value
            .get("message_thread_id")
            .and_then(Value::as_i64)
            .map(|id| id.to_string())
            .ok_or(ImError::ProviderRejected {
                code: "telegram_missing_thread_id".to_string(),
                message: "Telegram did not return a forum topic id".to_string(),
            })
    }

    pub async fn edit_forum_topic(&self, thread_id: &str, title: &str) -> ImResult<()> {
        self.call(
            "editForumTopic",
            json!({
                "chat_id": self.chat_id,
                "message_thread_id": thread_id,
                "name": truncate_title(title),
            }),
        )
        .await?;
        Ok(())
    }

    pub async fn probe(&self) -> ImResult<ImChannelTestReport> {
        let me = self.call("getMe", json!({})).await?;
        let chat = self
            .call("getChat", json!({ "chat_id": self.chat_id }))
            .await?;
        let mut warnings = Vec::new();
        if chat.get("type").and_then(Value::as_str) == Some("channel") {
            warnings.push(
                "This chat is a channel; bots cannot read member messages there.".to_string(),
            );
        }
        Ok(ImChannelTestReport {
            ok: true,
            bot_name: me
                .get("username")
                .and_then(Value::as_str)
                .map(|name| format!("@{name}")),
            chat_title: chat
                .get("title")
                .and_then(Value::as_str)
                .or_else(|| chat.get("username").and_then(Value::as_str))
                .map(str::to_string),
            warnings,
        })
    }

    /// Downloads a photo or document Telegram is hosting.
    ///
    /// Only two shapes are accepted, and both are capped: a photo is taken at
    /// the largest size the message offers, a document only when it declares
    /// an image MIME type or a text-like one. Anything else is named back to the
    /// user by the service rather than silently dropped.
    pub async fn download_attachments(&self, message: &Value) -> ImResult<Vec<ImAttachment>> {
        let mut files = Vec::new();
        if let Some(photos) = message.get("photo").and_then(Value::as_array)
            && let Some(photo) = photos
                .iter()
                .max_by_key(|photo| photo.get("file_size").and_then(Value::as_i64).unwrap_or(0))
            && let Some(file_id) = photo.get("file_id").and_then(Value::as_str)
            && let Some(bytes) = self.download_file(file_id).await?
        {
            files.push(ImAttachment {
                file_name: format!("photo-{}.jpg", files.len() + 1),
                mime_type: "image/jpeg".to_string(),
                bytes,
            });
        }
        if let Some(document) = message.get("document")
            && let Some(mime_type) = document.get("mime_type").and_then(Value::as_str)
            && is_accepted_document(mime_type)
            && let Some(file_id) = document.get("file_id").and_then(Value::as_str)
            && let Some(bytes) = self.download_file(file_id).await?
        {
            files.push(ImAttachment {
                file_name: document
                    .get("file_name")
                    .and_then(Value::as_str)
                    .unwrap_or("document")
                    .to_string(),
                mime_type: mime_type.to_string(),
                bytes,
            });
        }
        Ok(files)
    }

    async fn download_file(&self, file_id: &str) -> ImResult<Option<Vec<u8>>> {
        let file = self.call("getFile", json!({ "file_id": file_id })).await?;
        let Some(path) = file.get("file_path").and_then(Value::as_str) else {
            return Ok(None);
        };
        let Some(encoded_path) = crate::adapter::percent_encode_relative_path(path) else {
            return Err(ImError::ProviderRejected {
                code: "telegram_file_path_invalid".to_string(),
                message: "Telegram returned an invalid file path".to_string(),
            });
        };
        let declared = file.get("file_size").and_then(Value::as_i64).unwrap_or(0);
        if declared > MAX_ATTACHMENT_BYTES as i64 {
            return Err(ImError::ProviderRejected {
                code: "telegram_attachment_too_large".to_string(),
                message: "the file is larger than this channel accepts".to_string(),
            });
        }
        let response = self
            .client
            .get(format!(
                "{}/file/bot{}/{encoded_path}",
                self.api_base.trim_end_matches('/'),
                self.token
            ))
            .send()
            .await
            .map_err(|_| ImError::Transport)?;
        let bytes =
            match crate::adapter::read_bounded_response_bytes(response, MAX_ATTACHMENT_BYTES).await
            {
                Ok(bytes) => bytes,
                Err(crate::adapter::BoundedDownloadError::HttpStatus(status)) => {
                    tracing::warn!(
                        channel_id = %self.channel_id,
                        file_id,
                        status = %status,
                        "Telegram attachment download returned non-success HTTP status"
                    );
                    if status == reqwest::StatusCode::UNAUTHORIZED
                        || status == reqwest::StatusCode::FORBIDDEN
                    {
                        return Err(ImError::AuthFailed);
                    }
                    return Err(ImError::ProviderRejected {
                        code: format!("telegram_file_http_{}", status.as_u16()),
                        message: format!(
                            "Telegram file download failed with HTTP {}",
                            status.as_u16()
                        ),
                    });
                }
                Err(crate::adapter::BoundedDownloadError::TooLarge) => {
                    return Err(ImError::ProviderRejected {
                        code: "telegram_attachment_too_large".to_string(),
                        message: "the file is larger than this channel accepts".to_string(),
                    });
                }
                Err(crate::adapter::BoundedDownloadError::Transport) => {
                    return Err(ImError::Transport);
                }
            };
        Ok(Some(bytes))
    }

    pub async fn is_group_trigger(&self, text: &str) -> bool {
        let text = text.trim_start();
        if text.starts_with('/') {
            return true;
        }
        // A channel that opted out of the mention requirement accepts any text
        // in a group. The default stays conservative: a group bot that reacts to
        // every message is a surprise nobody asked for.
        if !self.require_mention_in_groups {
            return !text.is_empty();
        }
        let username = self.bot_username.read().await.clone();
        username
            .as_deref()
            .is_some_and(|username| contains_telegram_mention(text, username))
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
            message: "Telegram connection reported an error".to_string(),
            retry_at_ms: (retry_after_ms > 0)
                .then(|| unix_timestamp_ms().saturating_add(retry_after_ms as i64)),
        });
    }

    fn mark_outbound(&self) {
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        status.last_outbound_at_ms = Some(unix_timestamp_ms());
        status.state = ImChannelState::Connected;
    }

    pub fn mark_inbound(&self) {
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        status.last_inbound_at_ms = Some(unix_timestamp_ms());
    }
}

fn is_telegram_username_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn contains_telegram_mention(text: &str, bot_username: &str) -> bool {
    let username = bot_username.trim().trim_start_matches('@');
    if username.is_empty() {
        return false;
    }
    for (at_idx, _) in text.match_indices('@') {
        let prev_char = text[..at_idx].chars().next_back();
        if prev_char.is_some_and(is_telegram_username_char) {
            continue;
        }
        let after_at = &text[at_idx + 1..];
        let Some(candidate) = after_at.get(..username.len()) else {
            continue;
        };
        if !candidate.eq_ignore_ascii_case(username) {
            continue;
        }
        let next_char = after_at[username.len()..].chars().next();
        if next_char.is_some_and(is_telegram_username_char) {
            continue;
        }
        return true;
    }
    false
}

fn sender_name(from: &Value) -> String {
    let mut name = from
        .get("first_name")
        .and_then(Value::as_str)
        .unwrap_or("Telegram user")
        .to_string();
    if let Some(last) = from.get("last_name").and_then(Value::as_str) {
        name.push(' ');
        name.push_str(last);
    }
    if let Some(username) = from.get("username").and_then(Value::as_str) {
        name.push_str(&format!(" (@{username})"));
    }
    name
}

/// Telegram reports its own cool-down in `parameters.retry_after` (seconds).
/// Guessing a delay instead of reading it either hammers the API or stalls a
/// reply that could have gone out sooner.
fn retry_after_ms(value: &Value) -> u64 {
    value
        .pointer("/parameters/retry_after")
        .and_then(Value::as_f64)
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .map(|seconds| (seconds * 1000.0).min(60_000.0) as u64)
        .unwrap_or(1_000)
}

/// Whether an error is Telegram refusing the message's markup rather than the
/// message itself.
///
/// The distinction matters: an entity problem is fixed by resending the same
/// text without `parse_mode`, while a transport or auth failure is not.
fn is_entity_error(error: &ImError) -> bool {
    let ImError::ProviderRejected { code, message } = error else {
        return false;
    };
    if code == "400" {
        let message = message.to_ascii_lowercase();
        return message.contains("parse entities")
            || message.contains("unsupported start tag")
            || message.contains("can't parse");
    }
    false
}

/// The `reaction` field for one emoji, or `None` when Telegram has no such
/// reaction. An empty emoji clears the reaction.
fn reaction_payload(emoji: &str) -> Option<Value> {
    let emoji = emoji.trim();
    if emoji.is_empty() {
        return Some(json!([]));
    }
    TELEGRAM_REACTION_EMOJI
        .contains(&emoji)
        .then(|| json!([{ "type": "emoji", "emoji": emoji }]))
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
    let code = value
        .get("error_code")
        .and_then(Value::as_i64)
        .map(|code| code.to_string())
        .unwrap_or_else(|| "telegram_error".to_string());
    let message = value
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("Telegram rejected the request")
        .to_string();
    ImError::ProviderRejected { code, message }
}

#[async_trait::async_trait]
impl ImAdapter for TelegramAdapter {
    fn kind(&self) -> vibex_core::ImChannelKind {
        vibex_core::ImChannelKind::Telegram
    }

    async fn send_text(
        &self,
        target: &ImTarget,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        TelegramAdapter::send_text(self, target, text, buttons).await
    }

    async fn edit_text(
        &self,
        target: &ImTarget,
        message_id: &str,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<()> {
        TelegramAdapter::edit_text(self, target, message_id, text, buttons).await
    }

    async fn send_markdown(
        &self,
        target: &ImTarget,
        markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        TelegramAdapter::send_markdown(self, target, markdown, buttons).await
    }

    async fn send_image(
        &self,
        target: &ImTarget,
        png_bytes: &[u8],
        filename: &str,
        caption_markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        TelegramAdapter::send_image(self, target, png_bytes, filename, caption_markdown, buttons)
            .await
    }

    async fn edit_markdown(
        &self,
        target: &ImTarget,
        message_id: &str,
        markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<()> {
        TelegramAdapter::edit_markdown(self, target, message_id, markdown, buttons).await
    }

    async fn register_commands(&self, commands: &[ImCommandSpec]) -> ImResult<()> {
        TelegramAdapter::register_commands(self, commands).await
    }

    async fn set_reaction(&self, target: &ImTarget, message_id: &str, emoji: &str) -> ImResult<()> {
        TelegramAdapter::set_reaction(self, target, message_id, emoji).await
    }

    async fn answer_callback(&self, callback_query_id: &str, text: Option<&str>) -> ImResult<()> {
        TelegramAdapter::answer_callback(self, callback_query_id, text).await
    }

    async fn probe(&self) -> ImResult<ImChannelTestReport> {
        TelegramAdapter::probe(self).await
    }

    async fn is_group_trigger(&self, text: &str) -> bool {
        TelegramAdapter::is_group_trigger(self, text).await
    }

    fn mark_inbound(&self) {
        TelegramAdapter::mark_inbound(self);
    }

    async fn create_thread(&self, title: &str) -> ImResult<ImThreadTarget> {
        Ok(ImThreadTarget {
            thread_key: self.create_forum_topic(title).await?,
            thread_kind: "telegram_forum_topic".to_string(),
        })
    }

    async fn edit_thread_title(&self, thread_key: &str, title: &str) -> ImResult<()> {
        self.edit_forum_topic(thread_key, title).await
    }
}

/// How many picker buttons share a row.
///
/// Eight buttons in one row leaves every label elided to `Cla...`, and a
/// button cannot show an icon to tell them apart. The row is sized from the
/// widest label instead, so a long one gets a row to itself. An approval card
/// is two or three short labels and keeps the single row it always had.
fn button_row_width(buttons: &[ImButton]) -> usize {
    if buttons.len() <= 3 {
        return buttons.len().max(1);
    }
    let widest = buttons
        .iter()
        .map(|button| button_display_width(&button.label))
        .max()
        .unwrap_or(0);
    if widest <= 8 {
        3
    } else if widest <= 24 {
        2
    } else {
        1
    }
}

/// A rough screen width: a CJK character or an emoji is about twice a Latin
/// one, which is what decides how many buttons fit beside each other.
fn button_display_width(text: &str) -> usize {
    text.chars()
        .map(|character| if character as u32 >= 0x1100 { 2 } else { 1 })
        .sum()
}

fn truncate_title(title: &str) -> String {
    title.chars().take(128).collect()
}

fn truncate_telegram_caption(caption: &str, max_chars: usize) -> String {
    let mut chars = caption.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > 1 {
        let mut trimmed: String = collected.chars().take(max_chars - 1).collect();
        trimmed.push('…');
        trimmed
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn adapter() -> TelegramAdapter {
        TelegramAdapter::new(
            ImChannelId::new(),
            "123:test".to_string(),
            "-100123".to_string(),
            true,
            Some("http://127.0.0.1:1".to_string()),
            Arc::new(Mutex::new(ImChannelStatus::default())),
        )
        .expect("adapter")
    }

    fn button(label: &str) -> ImButton {
        ImButton {
            action_id: ImActionId::new(),
            label: label.to_string(),
        }
    }

    #[test]
    fn a_short_picker_spreads_and_a_long_label_gets_its_own_row() {
        let short: Vec<ImButton> = (0..6).map(|_| button("Codex")).collect();
        assert_eq!(button_row_width(&short), 3);
        let names: Vec<ImButton> = (0..6).map(|_| button("Claude Code")).collect();
        assert_eq!(button_row_width(&names), 2);
        let long: Vec<ImButton> = (0..6)
            .map(|_| button("loomy/DeepSeek-V4.1-Flash"))
            .collect();
        assert_eq!(button_row_width(&long), 1);
    }

    #[test]
    fn an_approval_card_keeps_one_row() {
        let card = vec![button("Approve"), button("Always allow"), button("Deny")];
        assert_eq!(button_row_width(&card), 3);
    }

    #[test]
    fn a_reaction_is_only_sent_for_an_emoji_telegram_accepts() {
        assert_eq!(
            reaction_payload("👍"),
            Some(json!([{ "type": "emoji", "emoji": "👍" }]))
        );
        assert_eq!(reaction_payload("  "), Some(json!([])));
        assert_eq!(reaction_payload("🦄"), None);
    }

    #[tokio::test]
    async fn message_update_normalizes_sender_and_thread() {
        let adapter = adapter();
        let update = json!({
            "update_id": 42,
            "message": {
                "message_id": 7,
                "date": 1,
                "text": "/status",
                "message_thread_id": 99,
                "chat": { "id": -100123, "type": "supergroup", "title": "Team" },
                "from": { "id": 123, "is_bot": false, "first_name": "Ada", "last_name": "L", "username": "ada" }
            }
        });
        let event = adapter.parse_update(&update).await.expect("event");
        assert_eq!(event.provider_update_id, "42");
        assert_eq!(event.external_chat_id, "-100123");
        assert_eq!(event.external_user_id, "123");
        assert_eq!(event.thread_key, "99");
        assert_eq!(event.thread_kind.as_deref(), Some("telegram_forum_topic"));
        assert_eq!(event.sender_display_name, "Ada L (@ada)");
        assert_eq!(event.text, "/status");
        assert_eq!(event.chat_type, ImChatType::Group);
    }

    #[tokio::test]
    async fn callback_update_carries_action_id_and_ignores_bot_senders() {
        let adapter = adapter();
        let action_id = ImActionId::new();
        let update = json!({
            "update_id": 43,
            "callback_query": {
                "id": "cb-1",
                "from": { "id": 123, "is_bot": false, "first_name": "Ada" },
                "data": action_id.as_str(),
                "message": {
                    "message_id": 8,
                    "chat": { "id": -100123, "type": "supergroup" },
                    "message_thread_id": 99
                }
            }
        });
        let event = adapter.parse_update(&update).await.expect("event");
        let callback = event.callback.expect("callback");
        assert_eq!(callback.callback_query_id.as_deref(), Some("cb-1"));
        assert_eq!(callback.action_id, Some(action_id));

        let bot_message = json!({
            "update_id": 44,
            "message": {
                "message_id": 9,
                "chat": { "id": -100123, "type": "supergroup" },
                "from": { "id": 999, "is_bot": true, "first_name": "Bot" }
            }
        });
        assert!(adapter.parse_update(&bot_message).await.is_none());
    }

    async fn spawn_mock_telegram_server(
        router: axum::Router,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock telegram server");
        let addr = listener.local_addr().expect("mock addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        (format!("http://{addr}"), handle)
    }

    fn adapter_with_base(api_base: String) -> TelegramAdapter {
        TelegramAdapter::new(
            ImChannelId::new(),
            "123:test".to_string(),
            "-100123".to_string(),
            true,
            Some(api_base),
            Arc::new(Mutex::new(ImChannelStatus::default())),
        )
        .expect("adapter")
    }

    #[tokio::test]
    async fn download_file_rejects_non_2xx_http_responses() {
        use axum::Json;
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        use axum::routing::{get, post};

        let router = axum::Router::new()
            .route(
                "/bot123:test/getFile",
                post(|Json(body): Json<Value>| async move {
                    let file_id = body
                        .get("file_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let path = match file_id {
                        "missing" => "photos/missing.jpg",
                        "server_err" => "photos/err.jpg",
                        "unauth" => "photos/unauth.jpg",
                        _ => "photos/other.jpg",
                    };
                    Json(json!({
                        "ok": true,
                        "result": { "file_id": file_id, "file_path": path }
                    }))
                }),
            )
            .route(
                "/file/bot123:test/photos/missing.jpg",
                get(|| async {
                    (
                        StatusCode::NOT_FOUND,
                        r#"{"ok":false,"error_code":404,"description":"Not Found"}"#,
                    )
                        .into_response()
                }),
            )
            .route(
                "/file/bot123:test/photos/err.jpg",
                get(|| async {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "<html><body>500 Error</body></html>",
                    )
                        .into_response()
                }),
            )
            .route(
                "/file/bot123:test/photos/unauth.jpg",
                get(|| async { (StatusCode::UNAUTHORIZED, "unauthorized").into_response() }),
            );
        let (api_base, server) = spawn_mock_telegram_server(router).await;
        let adapter = adapter_with_base(api_base);

        let err_404 = adapter
            .download_file("missing")
            .await
            .expect_err("404 must fail");
        assert!(matches!(
            err_404,
            ImError::ProviderRejected { ref code, .. } if code == "telegram_file_http_404"
        ));

        let err_500 = adapter
            .download_file("server_err")
            .await
            .expect_err("500 must fail");
        assert!(matches!(
            err_500,
            ImError::ProviderRejected { ref code, .. } if code == "telegram_file_http_500"
        ));

        let err_401 = adapter
            .download_file("unauth")
            .await
            .expect_err("401 must fail");
        assert!(matches!(err_401, ImError::AuthFailed));

        // parse_update must not attach 404 error text as a fake image.
        let update = json!({
            "update_id": 100,
            "message": {
                "message_id": 10,
                "date": 1,
                "caption": "look",
                "chat": { "id": -100123, "type": "private" },
                "from": { "id": 123, "is_bot": false, "first_name": "Ada" },
                "photo": [{ "file_id": "missing", "file_size": 128 }]
            }
        });
        let inbound = adapter.parse_update(&update).await.expect("inbound");
        assert!(inbound.attachments.is_empty());

        server.abort();
    }

    #[tokio::test]
    async fn download_file_stream_caps_oversized_responses_and_content_length() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::Json;
        use axum::body::Body;
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::{get, post};

        let streamed_bytes = Arc::new(AtomicUsize::new(0));
        let streamed_bytes_handler = Arc::clone(&streamed_bytes);

        let router = axum::Router::new()
            .route(
                "/bot123:test/getFile",
                post(|Json(body): Json<Value>| async move {
                    let file_id = body
                        .get("file_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let path = match file_id {
                        "stream_huge" => "documents/huge.bin",
                        "cl_huge" => "documents/cl_huge.bin",
                        _ => "documents/other.bin",
                    };
                    Json(json!({
                        "ok": true,
                        "result": { "file_id": file_id, "file_path": path }
                    }))
                }),
            )
            .route(
                "/file/bot123:test/documents/huge.bin",
                get(move || {
                    let counter = Arc::clone(&streamed_bytes_handler);
                    async move {
                        let chunk = vec![b'z'; 256 * 1024];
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
                "/file/bot123:test/documents/cl_huge.bin",
                get(|| async {
                    let declared = MAX_ATTACHMENT_BYTES + 1024;
                    (
                        StatusCode::OK,
                        [(header::CONTENT_LENGTH, declared.to_string())],
                        vec![b'q'; declared],
                    )
                        .into_response()
                }),
            );
        let (api_base, server) = spawn_mock_telegram_server(router).await;
        let adapter = adapter_with_base(api_base);

        let stream_err = adapter
            .download_file("stream_huge")
            .await
            .expect_err("oversized stream must fail");
        assert!(matches!(
            stream_err,
            ImError::ProviderRejected { ref code, .. } if code == "telegram_attachment_too_large"
        ));
        let produced = streamed_bytes.load(Ordering::SeqCst);
        assert!(
            produced > MAX_ATTACHMENT_BYTES && produced < 30 * 1024 * 1024,
            "streaming download should abort near MAX_ATTACHMENT_BYTES without reading 100 MiB, produced={produced}"
        );

        let cl_err = adapter
            .download_file("cl_huge")
            .await
            .expect_err("oversized content-length must fail");
        assert!(matches!(
            cl_err,
            ImError::ProviderRejected { ref code, .. } if code == "telegram_attachment_too_large"
        ));

        server.abort();
    }

    #[tokio::test]
    async fn download_file_encodes_path_segments_and_returns_valid_bytes() {
        use axum::Json;
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        use axum::routing::post;

        let captured_uri = Arc::new(Mutex::new(None::<String>));
        let captured_uri_handler = Arc::clone(&captured_uri);

        let router = axum::Router::new()
            .route(
                "/bot123:test/getFile",
                post(|Json(body): Json<Value>| async move {
                    let file_id = body
                        .get("file_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let file_path = match file_id {
                        "traversal_file" => "photos/../secret.jpg",
                        _ => "photos/my file?foo=1#frag.jpg",
                    };
                    Json(json!({
                        "ok": true,
                        "result": {
                            "file_id": file_id,
                            "file_path": file_path
                        }
                    }))
                }),
            )
            .fallback(move |req: axum::extract::Request| {
                let captured = Arc::clone(&captured_uri_handler);
                async move {
                    *captured.lock().unwrap() = Some(req.uri().to_string());
                    (StatusCode::OK, b"JPEGDATA".to_vec()).into_response()
                }
            });
        let (api_base, server) = spawn_mock_telegram_server(router).await;
        let adapter = adapter_with_base(api_base);

        let bytes = adapter
            .download_file("ok_file")
            .await
            .expect("download ok")
            .expect("some bytes");
        assert_eq!(bytes, b"JPEGDATA");
        assert_eq!(
            captured_uri.lock().unwrap().as_deref(),
            Some("/file/bot123:test/photos/my%20file%3Ffoo%3D1%23frag.jpg")
        );

        *captured_uri.lock().unwrap() = None;
        let traversal_err = adapter
            .download_file("traversal_file")
            .await
            .expect_err("traversal path must be rejected");
        assert!(matches!(
            traversal_err,
            ImError::ProviderRejected { ref code, .. } if code == "telegram_file_path_invalid"
        ));
        assert_eq!(*captured_uri.lock().unwrap(), None);

        server.abort();
    }

    #[test]
    fn contains_telegram_mention_matches_case_insensitively_on_token_boundaries() {
        assert!(contains_telegram_mention("@mybot", "mybot"));
        assert!(contains_telegram_mention("@MyBot", "@mybot"));
        assert!(contains_telegram_mention("@MYBOT hello", "mybot"));
        assert!(contains_telegram_mention("hello @mybot!", "mybot"));
        assert!(contains_telegram_mention(
            "hey @MyBot: check this?",
            "mybot"
        ));
        assert!(contains_telegram_mention("(@mybot)", "mybot"));
        assert!(contains_telegram_mention("你好@MyBot，帮我看看", "mybot"));
        assert!(contains_telegram_mention(
            "email@mybot.com ping @MyBot please",
            "mybot"
        ));

        assert!(!contains_telegram_mention("hello world", "mybot"));
        assert!(!contains_telegram_mention("@mybot_other hello", "mybot"));
        assert!(!contains_telegram_mention("@mybot2 hello", "mybot"));
        assert!(!contains_telegram_mention("@mybotextra", "mybot"));
        assert!(!contains_telegram_mention("email@mybot.com", "mybot"));
        assert!(!contains_telegram_mention("user_1@mybot.org", "mybot"));
        assert!(!contains_telegram_mention("prefix_@mybot", "mybot"));
        assert!(!contains_telegram_mention("hello @你好世界", "mybot"));
        assert!(!contains_telegram_mention("@mybot", ""));
        assert!(!contains_telegram_mention("@mybot", "@"));
    }

    #[tokio::test]
    async fn is_group_trigger_uses_case_insensitive_boundary_mention_matching() {
        let adapter = adapter();
        *adapter.bot_username.write().await = Some("MyBot".to_string());

        assert!(adapter.is_group_trigger("@MyBot").await);
        assert!(adapter.is_group_trigger("@mybot hello").await);
        assert!(adapter.is_group_trigger("  @MYBOT, status?").await);
        assert!(adapter.is_group_trigger("hello @mybot!").await);
        assert!(
            adapter
                .is_group_trigger("hey @MyBot can you check this?")
                .await
        );
        assert!(adapter.is_group_trigger("/status").await);
        assert!(adapter.is_group_trigger("/status@mybot").await);

        assert!(!adapter.is_group_trigger("hello everyone").await);
        assert!(!adapter.is_group_trigger("@mybot_other hello").await);
        assert!(!adapter.is_group_trigger("@mybotextra").await);
        assert!(!adapter.is_group_trigger("email@mybot.com").await);
        assert!(!adapter.is_group_trigger("   ").await);

        let no_mention_adapter = TelegramAdapter::new(
            ImChannelId::new(),
            "123:test".to_string(),
            "-100123".to_string(),
            false,
            Some("http://127.0.0.1:1".to_string()),
            Arc::new(Mutex::new(ImChannelStatus::default())),
        )
        .expect("adapter");
        assert!(no_mention_adapter.is_group_trigger("plain message").await);
        assert!(!no_mention_adapter.is_group_trigger("   ").await);
    }

    #[tokio::test]
    async fn json_api_rejects_oversized_responses_and_preserves_status_handling() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::body::Body;
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::post;

        let streamed_bytes = Arc::new(AtomicUsize::new(0));
        let streamed_bytes_handler = Arc::clone(&streamed_bytes);

        let router = axum::Router::new()
            .route(
                "/bot123:test/getMe",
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
                                    let mut prefix =
                                        br#"{"ok":true,"result":{"username":""#.to_vec();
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
            )
            .route(
                "/bot123:test/getUpdates",
                post(|| async {
                    let declared = MAX_IM_API_JSON_BYTES + 1024;
                    (
                        StatusCode::OK,
                        [(header::CONTENT_LENGTH, declared.to_string())],
                        vec![b' '; declared],
                    )
                        .into_response()
                }),
            )
            .route(
                "/bot123:test/sendPhoto",
                post(|| async {
                    let declared = MAX_IM_API_JSON_BYTES + 2048;
                    (
                        StatusCode::OK,
                        [(header::CONTENT_LENGTH, declared.to_string())],
                        vec![b' '; declared],
                    )
                        .into_response()
                }),
            )
            .route(
                "/bot123:test/unauth",
                post(|| async { (StatusCode::UNAUTHORIZED, "unauthorized").into_response() }),
            )
            .route(
                "/bot123:test/forbidden",
                post(|| async { (StatusCode::FORBIDDEN, "forbidden").into_response() }),
            )
            .route(
                "/bot123:test/ratelimit",
                post(|| async {
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        axum::Json(json!({
                            "ok": false,
                            "error_code": 429,
                            "description": "Too Many Requests",
                            "parameters": { "retry_after": 3 }
                        })),
                    )
                        .into_response()
                }),
            );
        let (api_base, server) = spawn_mock_telegram_server(router).await;
        let adapter = adapter_with_base(api_base);

        // Chunked > 4 MiB JSON response on `call()` aborts early as ImError::Transport.
        let call_err = adapter
            .call("getMe", json!({}))
            .await
            .expect_err("oversized chunked JSON response must fail");
        assert!(matches!(call_err, ImError::Transport));
        let produced = streamed_bytes.load(Ordering::SeqCst);
        assert!(
            produced > MAX_IM_API_JSON_BYTES && produced < 16 * 1024 * 1024,
            "streaming JSON cap should abort near MAX_IM_API_JSON_BYTES without reading 32 MiB, produced={produced}"
        );

        // Oversized Content-Length JSON response on `get_updates()` fails as ImError::Transport.
        let updates_err = adapter
            .get_updates(None)
            .await
            .expect_err("oversized getUpdates JSON must fail");
        assert!(matches!(updates_err, ImError::Transport));

        // Oversized JSON response on `send_photo_multipart()` fails as ImError::Transport.
        let target = ImTarget {
            chat_id: "-100123".to_string(),
            thread_key: String::new(),
        };
        let photo_err = adapter
            .send_photo_multipart(&target, b"\x89PNG", "test.png", "cap", &[], false)
            .await
            .expect_err("oversized sendPhoto JSON must fail");
        assert!(matches!(photo_err, ImError::Transport));

        // Existing 401/403 AuthFailed and 429 RateLimited semantics remain intact.
        assert!(matches!(
            adapter.call("unauth", json!({})).await,
            Err(ImError::AuthFailed)
        ));
        assert!(matches!(
            adapter.call("forbidden", json!({})).await,
            Err(ImError::AuthFailed)
        ));
        assert!(matches!(
            adapter.call("ratelimit", json!({})).await,
            Err(ImError::RateLimited {
                retry_after_ms: 3_000
            })
        ));

        server.abort();
    }

    #[test]
    fn telegram_adapter_status_updates_recover_from_poisoned_mutex() {
        let status = Arc::new(Mutex::new(ImChannelStatus::default()));
        let adapter = TelegramAdapter::new(
            ImChannelId::new(),
            "123456:TESTTOKEN".to_string(),
            "-100123".to_string(),
            true,
            None,
            Arc::clone(&status),
        )
        .expect("adapter");

        let status_for_poison = Arc::clone(&status);
        let _ = std::thread::spawn(move || {
            let _guard = status_for_poison.lock().unwrap();
            panic!("intentional telegram status poison");
        })
        .join();
        assert!(status.is_poisoned());

        adapter.set_state(
            ImChannelState::Degraded,
            Some("poll_timeout".to_string()),
            1_500,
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
            Some("poll_timeout")
        );
    }

    #[tokio::test]
    async fn telegram_adapter_enforces_hardened_redirect_hop_limit_and_allows_local_redirect() {
        use axum::Json;
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::{get, post};

        let router = axum::Router::new()
            .route(
                "/bot123:test/getFile",
                post(|Json(body): Json<Value>| async move {
                    let file_id = body
                        .get("file_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let file_path = match file_id {
                        "one_hop" => "photos/one_hop.jpg",
                        _ => "photos/too_many.jpg",
                    };
                    Json(json!({
                        "ok": true,
                        "result": { "file_id": file_id, "file_path": file_path }
                    }))
                }),
            )
            .route(
                "/file/bot123:test/photos/one_hop.jpg",
                get(|| async {
                    (StatusCode::FOUND, [(header::LOCATION, "/cdn/final.jpg")]).into_response()
                }),
            )
            .route(
                "/cdn/final.jpg",
                get(|| async { (StatusCode::OK, b"TGIMG".to_vec()).into_response() }),
            )
            .route(
                "/file/bot123:test/photos/too_many.jpg",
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
        let (api_base, server) = spawn_mock_telegram_server(router).await;
        let adapter = adapter_with_base(api_base);

        // 1-hop local redirect succeeds.
        let bytes = adapter
            .download_file("one_hop")
            .await
            .expect("1-hop local redirect should succeed")
            .expect("some bytes");
        assert_eq!(bytes, b"TGIMG");

        // >5 redirect hops is rejected by im_http_redirect_policy (default reqwest allows 10).
        let err = adapter
            .download_file("too_many")
            .await
            .expect_err("TelegramAdapter must reject redirect chains exceeding 5 hops");
        assert!(matches!(err, ImError::Transport));

        server.abort();
    }
}
