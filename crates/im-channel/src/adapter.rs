use async_trait::async_trait;
use vibex_core::{ImChannelKind, ImChannelTestReport};

use crate::error::ImResult;
use crate::types::{ImButton, ImCommandSpec, ImSentMessage, ImTarget, ImThreadTarget};

/// The platform-neutral operations the channel service needs from a transport.
///
/// The trait deliberately keeps the protocol surface small: text, buttons,
/// callback acknowledgements, a read-only probe, and optional thread support.
/// Platform-specific start-up stays in the concrete adapter so a transport can
/// own its long-poll loop without leaking it into the service.
#[async_trait]
pub trait ImAdapter: Send + Sync + 'static {
    fn kind(&self) -> ImChannelKind;

    async fn send_text(
        &self,
        target: &ImTarget,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage>;

    async fn edit_text(
        &self,
        target: &ImTarget,
        message_id: &str,
        text: &str,
        buttons: &[ImButton],
    ) -> ImResult<()>;

    async fn answer_callback(&self, callback_query_id: &str, text: Option<&str>) -> ImResult<()>;

    /// Sends Markdown, letting the transport render it.
    ///
    /// A transport without rich text gets the same text with the markup
    /// stripped: showing `**bold**` to a reader who cannot see bold is worse
    /// than showing `bold`.
    async fn send_markdown(
        &self,
        target: &ImTarget,
        markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        let plain = crate::markdown::to_plain_text(markdown);
        self.send_text(target, &plain, buttons).await
    }

    /// Replaces a message with rendered Markdown.
    async fn edit_markdown(
        &self,
        target: &ImTarget,
        message_id: &str,
        markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<()> {
        let plain = crate::markdown::to_plain_text(markdown);
        self.edit_text(target, message_id, &plain, buttons).await
    }

    /// Publishes the slash-command menu, when the transport has one.
    async fn register_commands(&self, _commands: &[ImCommandSpec]) -> ImResult<()> {
        Ok(())
    }

    /// Sets an emoji reaction on a message the bot can see. An empty emoji
    /// clears it.
    ///
    /// A transport without reactions, or one that refuses this emoji, says so
    /// rather than pretending it worked.
    async fn set_reaction(
        &self,
        _target: &ImTarget,
        _message_id: &str,
        _emoji: &str,
    ) -> ImResult<()> {
        Err(crate::error::ImError::Unsupported)
    }

    async fn probe(&self) -> ImResult<ImChannelTestReport>;

    /// Whether an inbound group message is addressed to the bot.
    ///
    /// The adapter owns this policy because it depends on what the transport
    /// can see: Telegram knows its own `@username`, a thread transport may only
    /// ever receive commands.
    async fn is_group_trigger(&self, text: &str) -> bool;

    fn mark_inbound(&self);

    async fn create_thread(&self, _title: &str) -> ImResult<ImThreadTarget> {
        Err(crate::error::ImError::Unsupported)
    }

    async fn edit_thread_title(&self, _thread_key: &str, _title: &str) -> ImResult<()> {
        Err(crate::error::ImError::Unsupported)
    }

    /// Sends a PNG image with a concise Markdown caption (and optional buttons).
    ///
    /// Transports that do not implement native media upload fall back cleanly
    /// to [`ImAdapter::send_markdown`] with the caption text.
    async fn send_image(
        &self,
        target: &ImTarget,
        _png_bytes: &[u8],
        _filename: &str,
        caption_markdown: &str,
        buttons: &[ImButton],
    ) -> ImResult<ImSentMessage> {
        self.send_markdown(target, caption_markdown, buttons).await
    }

    /// Downloads the files a message carried.
    ///
    /// The adapter owns this because only it knows how the provider exposes
    /// file bytes and how large a download it will tolerate. The default
    /// refuses, so a transport without attachment support says so instead of
    /// silently dropping them.
    async fn download_attachments(
        &self,
        _message: &serde_json::Value,
    ) -> ImResult<Vec<crate::types::ImAttachment>> {
        Err(crate::error::ImError::Unsupported)
    }
}

/// Failure modes when streaming an attachment download with a hard byte cap.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BoundedDownloadError {
    HttpStatus(reqwest::StatusCode),
    TooLarge,
    Transport,
}

/// Reads an HTTP response body only on 2xx status while enforcing `max_bytes`
/// upfront via `Content-Length` and incrementally per streamed chunk.
pub(crate) async fn read_bounded_response_bytes(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedDownloadError> {
    let status = response.status();
    if !status.is_success() {
        return Err(BoundedDownloadError::HttpStatus(status));
    }
    if let Some(content_length) = response.content_length()
        && content_length > max_bytes as u64
    {
        return Err(BoundedDownloadError::TooLarge);
    }
    let initial_capacity = response
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map(|len| len.min(max_bytes).min(64 * 1024))
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_capacity);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| BoundedDownloadError::Transport)?
    {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(BoundedDownloadError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Percent-encodes a single URL path segment using RFC 3986 unreserved bytes,
/// returning `None` for empty or dot (`.` / `..`) segments that WHATWG URL
/// normalization would collapse even if percent-encoded.
pub(crate) fn percent_encode_path_segment(value: &str) -> Option<String> {
    if value.is_empty() || matches!(value, "." | "..") {
        return None;
    }
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
    }
    Some(encoded)
}

/// Percent-encodes each segment of a slash-delimited relative URL path,
/// returning `None` if the path is empty or contains `.` / `..` segments.
pub(crate) fn percent_encode_relative_path(path: &str) -> Option<String> {
    let mut segments = Vec::new();
    for segment in path.trim_start_matches('/').split('/') {
        if segment.is_empty() {
            continue;
        }
        segments.push(percent_encode_path_segment(segment)?);
    }
    (!segments.is_empty()).then(|| segments.join("/"))
}

/// Encodes a `multipart/form-data` request body with text fields and one binary file part.
pub(crate) fn encode_multipart_form_data(
    fields: &[(&str, &str)],
    file_field: &str,
    filename: &str,
    content_type: &str,
    file_bytes: &[u8],
) -> (String, Vec<u8>) {
    let boundary = format!("----vibex-im-{}", uuid::Uuid::new_v4().simple());
    let safe_filename: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    let safe_filename = if safe_filename.is_empty() {
        "snapshot.png".to_string()
    } else {
        safe_filename
    };

    let mut body = Vec::with_capacity(file_bytes.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    }

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{file_field}\"; filename=\"{safe_filename}\"\r\n\
             Content-Type: {content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(file_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_multipart_form_data_with_fields_and_png_payload() {
        let (ct, body) = encode_multipart_form_data(
            &[("chat_id", "12345"), ("caption", "Hello")],
            "photo",
            "surface 1.png",
            "image/png",
            b"\x89PNG\r\n\x1a\n",
        );
        assert!(ct.starts_with("multipart/form-data; boundary=----vibex-im-"));
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"chat_id\"\r\n\r\n12345\r\n"));
        assert!(text.contains("name=\"caption\"\r\n\r\nHello\r\n"));
        assert!(text.contains("name=\"photo\"; filename=\"surface1.png\""));
        assert!(text.contains("Content-Type: image/png"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    }

    #[test]
    fn percent_encodes_path_segments_and_relative_paths() {
        assert_eq!(
            percent_encode_path_segment("om_123-abc.v1~").as_deref(),
            Some("om_123-abc.v1~")
        );
        assert_eq!(percent_encode_path_segment(""), None);
        assert_eq!(percent_encode_path_segment("."), None);
        assert_eq!(percent_encode_path_segment(".."), None);
        assert_eq!(
            percent_encode_path_segment("om_1/../secret?a=1#frag").as_deref(),
            Some("om_1%2F..%2Fsecret%3Fa%3D1%23frag")
        );
        assert_eq!(
            percent_encode_relative_path("/photos/my file?x=1#y.jpg").as_deref(),
            Some("photos/my%20file%3Fx%3D1%23y.jpg")
        );
        assert_eq!(percent_encode_relative_path("photos/../secret.png"), None);
        assert_eq!(percent_encode_relative_path("///"), None);
    }
}
