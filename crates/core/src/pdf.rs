//! Remote paged PDF session DTOs shared between authority runtimes (`DesktopRuntime`),
//! remote transport (`RemoteWorkbenchRequest::PdfRpc`), and thin clients (Mobile / remote).

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{RemoteAuthProof, WorkspaceId};

pub const MAX_PDF_REMOTE_SESSIONS: usize = 16;
pub const PDF_REMOTE_SESSION_IDLE_TIMEOUT_SECS: u64 = 300;
pub const MAX_PDF_RENDERED_PNG_BYTES: usize = 4 * 1024 * 1024;
pub const MIN_PDF_TARGET_WIDTH_PX: u16 = 64;
pub const MAX_PDF_TARGET_WIDTH_PX: u16 = 2048;
pub const DEFAULT_PDF_TARGET_WIDTH_PX: u16 = 1080;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PdfSessionId(pub String);

impl PdfSessionId {
    pub fn new() -> Self {
        Self(format!("pdf_{}", Uuid::new_v4().simple()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for PdfSessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for PdfSessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPageSizePt {
    pub page_index: usize,
    pub width_points: f32,
    pub height_points: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfDocumentSnapshot {
    pub session_id: PdfSessionId,
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub title: String,
    pub page_count: usize,
    pub pages: Vec<PdfPageSizePt>,
    pub file_size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenPdfSessionRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderPdfPageRequest {
    pub session_id: PdfSessionId,
    pub page_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_width_px: Option<u16>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfRenderedPage {
    pub session_id: PdfSessionId,
    pub page_index: usize,
    pub width_px: u32,
    pub height_px: u32,
    pub page_width_pt: f32,
    pub page_height_pt: f32,
    pub png_bytes: Vec<u8>,
}

impl fmt::Debug for PdfRenderedPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PdfRenderedPage")
            .field("session_id", &self.session_id)
            .field("page_index", &self.page_index)
            .field("width_px", &self.width_px)
            .field("height_px", &self.height_px)
            .field("page_width_pt", &self.page_width_pt)
            .field("page_height_pt", &self.page_height_pt)
            .field("png_byte_len", &self.png_bytes.len())
            .finish()
    }
}

/// Typed Remote Protocol v2 PDF operations routed over `RemoteWorkbenchRequest::PdfRpc`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RemotePdfAction {
    OpenSession(OpenPdfSessionRequest),
    RenderPage(RenderPdfPageRequest),
    CloseSession { session_id: PdfSessionId },
}

impl RemotePdfAction {
    pub const fn is_read_only(&self) -> bool {
        matches!(self, Self::OpenSession(_) | Self::RenderPage(_))
    }

    pub const fn action_name(&self) -> &'static str {
        match self {
            Self::OpenSession(_) => "open_session",
            Self::RenderPage(_) => "render_page",
            Self::CloseSession { .. } => "close_session",
        }
    }
}

impl fmt::Debug for RemotePdfAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemotePdfAction")
            .field("kind", &self.action_name())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePdfRpcRequest {
    pub auth: RemoteAuthProof,
    pub action: RemotePdfAction,
}

impl fmt::Debug for RemotePdfRpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemotePdfRpcRequest")
            .field("auth", &self.auth)
            .field("action", &self.action.action_name())
            .finish()
    }
}

/// Clamps a requested mobile/remote PDF raster width to the safe server bounds.
pub const fn clamp_pdf_target_width_px(requested: Option<u16>) -> u16 {
    let raw = match requested {
        Some(width) => width,
        None => DEFAULT_PDF_TARGET_WIDTH_PX,
    };
    if raw < MIN_PDF_TARGET_WIDTH_PX {
        MIN_PDF_TARGET_WIDTH_PX
    } else if raw > MAX_PDF_TARGET_WIDTH_PX {
        MAX_PDF_TARGET_WIDTH_PX
    } else {
        raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_pdf_action_serializes_with_snake_case_tag_and_clamps_width() {
        let req = RemotePdfAction::RenderPage(RenderPdfPageRequest {
            session_id: PdfSessionId("pdf_123".into()),
            page_index: 2,
            target_width_px: Some(1200),
        });
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(value["action"], "render_page");
        assert_eq!(value["pageIndex"], 2);
        assert_eq!(value["targetWidthPx"], 1200);
        let decoded: RemotePdfAction = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, req);
        assert!(decoded.is_read_only());

        assert_eq!(clamp_pdf_target_width_px(None), DEFAULT_PDF_TARGET_WIDTH_PX);
        assert_eq!(clamp_pdf_target_width_px(Some(16)), MIN_PDF_TARGET_WIDTH_PX);
        assert_eq!(
            clamp_pdf_target_width_px(Some(9000)),
            MAX_PDF_TARGET_WIDTH_PX
        );
    }
}
