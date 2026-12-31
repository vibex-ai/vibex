pub mod http;
pub mod stdio;
pub mod tools;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use vibex_core::{OFFICE_MCP_SERVER_ID, VibexResult, VibexSessionId, WorkspaceId};

use crate::service::OfficeService;

pub const DEFAULT_MCP_PROTOCOL_VERSION: &str = "2024-11-05";
pub const MAX_STDIO_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_STDIO_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_STDIO_HEADER_LINES: usize = 32;

pub use http::{
    MAX_OFFICE_MCP_BODY_BYTES, OfficeMcpEndpoint, build_loopback_client, forward_to_endpoint,
};
pub use stdio::{OFFICE_MCP_ENDPOINT_ENV, OFFICE_MCP_TOKEN_ENV, run_office_mcp_stdio};

#[derive(Debug, Clone)]
pub struct OfficeMcpSession {
    pub agent_session_id: VibexSessionId,
    pub actor_label: String,
    pub workspace_id: Option<WorkspaceId>,
    pub allowed_roots: Vec<PathBuf>,
    pub can_accept_proposals: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeOverwriteDecision {
    Approve,
    Deny,
}

#[async_trait]
pub trait OfficeMcpHost: Send + Sync {
    async fn resolve_token(&self, token: &str) -> Option<OfficeMcpSession>;

    async fn request_overwrite_approval(
        &self,
        _session: &OfficeMcpSession,
        _target_path: &Path,
        _summary: &str,
    ) -> OfficeOverwriteDecision {
        OfficeOverwriteDecision::Deny
    }
}

pub struct OfficeMcpHandler {
    service: Arc<OfficeService>,
    host: Option<Arc<dyn OfficeMcpHost>>,
}

impl OfficeMcpHandler {
    pub fn new(service: Arc<OfficeService>) -> Self {
        Self {
            service,
            host: None,
        }
    }

    pub fn with_host(mut self, host: Arc<dyn OfficeMcpHost>) -> Self {
        self.host = Some(host);
        self
    }

    pub fn service(&self) -> &Arc<OfficeService> {
        &self.service
    }

    pub async fn handle_message(
        &self,
        session: &OfficeMcpSession,
        message: Value,
    ) -> Option<Value> {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return message.get("id").cloned().map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32600, "message": "invalid JSON-RPC request" },
                })
            });
        };

        let Some(id) = message.get("id").cloned() else {
            // Notifications (e.g. `notifications/initialized`) carry no `id` and expect no reply.
            return None;
        };

        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => self.initialize(&params),
            "ping" => json!({}),
            "tools/list" => tools::tools_list_payload(),
            "tools/call" => {
                tools::dispatch_tool_call(&self.service, self.host.as_deref(), session, &params)
                    .await
            }
            other => {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("`{other}` is not supported by the Office MCP server"),
                    },
                }));
            }
        };

        Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }))
    }

    fn initialize(&self, params: &Value) -> Value {
        let protocol_version = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_MCP_PROTOCOL_VERSION);
        json!({
            "protocolVersion": protocol_version,
            "capabilities": {
                "tools": { "listChanged": false },
            },
            "serverInfo": {
                "name": OFFICE_MCP_SERVER_ID,
                "version": env!("CARGO_PKG_VERSION"),
            },
            "instructions": tools::initialize_instructions(),
        })
    }
}

enum BoundedLineOutcome {
    Eof,
    Line,
    Oversized,
}

fn read_bounded_stdio_line<R: std::io::BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<BoundedLineOutcome> {
    out.clear();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(if out.is_empty() {
                BoundedLineOutcome::Eof
            } else {
                BoundedLineOutcome::Line
            });
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if out.len().saturating_add(take) <= max_bytes {
                out.extend_from_slice(&available[..take]);
                reader.consume(take);
                return Ok(BoundedLineOutcome::Line);
            }
            reader.consume(take);
            return Ok(BoundedLineOutcome::Oversized);
        }
        let len = available.len();
        if out.len().saturating_add(len) > max_bytes {
            reader.consume(len);
            loop {
                let rest = reader.fill_buf()?;
                if rest.is_empty() {
                    break;
                }
                if let Some(pos) = rest.iter().position(|&b| b == b'\n') {
                    reader.consume(pos + 1);
                    break;
                }
                let rlen = rest.len();
                reader.consume(rlen);
            }
            return Ok(BoundedLineOutcome::Oversized);
        }
        out.extend_from_slice(available);
        reader.consume(len);
    }
}

fn parse_content_length_header(line: &str) -> Option<&str> {
    let (name, value) = line.split_once(':')?;
    name.trim()
        .eq_ignore_ascii_case("Content-Length")
        .then(|| value.trim())
}

/// Reads one MCP stdio message, supporting both `Content-Length` framing and
/// newline-delimited JSON-RPC framing.
pub fn read_stdio_message<R: std::io::BufRead>(reader: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    let mut first_buf = Vec::new();
    let mut header_buf = Vec::new();
    loop {
        match read_bounded_stdio_line(reader, &mut first_buf, MAX_STDIO_MESSAGE_BYTES + 2)? {
            BoundedLineOutcome::Eof => return Ok(None),
            BoundedLineOutcome::Oversized => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Office MCP stdio message exceeds maximum size",
                ));
            }
            BoundedLineOutcome::Line => {}
        }
        let first = std::str::from_utf8(&first_buf)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        let trimmed = first.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(value) = parse_content_length_header(trimmed) {
            if first_buf.len() > MAX_STDIO_HEADER_LINE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Office MCP stdio header exceeds maximum size",
                ));
            }
            let length: usize = value.parse().map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "invalid Office MCP stdio Content-Length header",
                )
            })?;
            if length == 0 || length > MAX_STDIO_MESSAGE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Office MCP stdio Content-Length exceeds maximum size or is zero",
                ));
            }
            let mut header_lines = 1usize;
            loop {
                match read_bounded_stdio_line(reader, &mut header_buf, MAX_STDIO_HEADER_LINE_BYTES)?
                {
                    BoundedLineOutcome::Eof => return Ok(None),
                    BoundedLineOutcome::Oversized => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "Office MCP stdio header exceeds maximum size",
                        ));
                    }
                    BoundedLineOutcome::Line => {}
                }
                let header = std::str::from_utf8(&header_buf)
                    .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
                if header.trim().is_empty() {
                    break;
                }
                header_lines += 1;
                if header_lines > MAX_STDIO_HEADER_LINES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "Office MCP stdio frame exceeds maximum header count",
                    ));
                }
            }
            let mut buffer = vec![0u8; length];
            std::io::Read::read_exact(reader, &mut buffer)?;
            return Ok(Some(buffer));
        }
        if trimmed.len() > MAX_STDIO_MESSAGE_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Office MCP stdio message exceeds maximum size",
            ));
        }
        return Ok(Some(trimmed.as_bytes().to_vec()));
    }
}

pub fn write_stdio_message<W: std::io::Write>(
    writer: &mut W,
    value: &Value,
) -> std::io::Result<()> {
    let encoded = serde_json::to_vec(value)?;
    writer.write_all(&encoded)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

pub type OfficeMcpForwardResult<T> = VibexResult<T>;
