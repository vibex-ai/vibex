//! Stateless `--office-mcp` stdio-to-HTTP loopback sidecar for stdio-only Agent CLIs.

use std::io::BufReader;

use serde_json::{Value, json};

use crate::mcp::http::{
    build_loopback_client, forward_to_endpoint, validate_loopback_forward_endpoint,
};
use crate::mcp::{read_stdio_message, write_stdio_message};

pub const OFFICE_MCP_ENDPOINT_ENV: &str = "VIBEX_OFFICE_MCP_ENDPOINT";
pub const OFFICE_MCP_TOKEN_ENV: &str = "VIBEX_OFFICE_MCP_TOKEN";

pub fn run_office_mcp_stdio() -> Result<(), String> {
    let endpoint = std::env::var(OFFICE_MCP_ENDPOINT_ENV)
        .map_err(|_| format!("{OFFICE_MCP_ENDPOINT_ENV} is not set"))?;
    let token = std::env::var(OFFICE_MCP_TOKEN_ENV)
        .map_err(|_| format!("{OFFICE_MCP_TOKEN_ENV} is not set"))?;
    if endpoint.trim().is_empty() || token.trim().is_empty() {
        return Err("Office MCP endpoint and bearer token must not be empty".to_owned());
    }
    let validated_url = validate_loopback_forward_endpoint(&endpoint)
        .map_err(|err| err.message)?
        .to_string();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("failed to start Office MCP stdio runtime: {err}"))?;
    let client = build_loopback_client().map_err(|err| err.message)?;

    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut writer = stdout.lock();

    loop {
        let message = match read_stdio_message(&mut reader) {
            Ok(Some(msg)) => msg,
            Ok(None) => return Ok(()),
            Err(err) => return Err(format!("failed to read Office MCP stdio message: {err}")),
        };
        let value: Value = match serde_json::from_slice(&message) {
            Ok(v) => v,
            Err(err) => {
                let _ = write_stdio_message(
                    &mut writer,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("parse error: {err}") },
                    }),
                );
                continue;
            }
        };
        let is_notification = value.get("id").is_none();
        let response =
            match runtime.block_on(forward_to_endpoint(&client, &validated_url, &token, &value)) {
                Ok(resp) => resp,
                Err(err) => {
                    if is_notification {
                        continue;
                    }
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": value.get("id").cloned().unwrap_or(Value::Null),
                        "error": { "code": -32000, "message": err.message },
                    }))
                }
            };
        if let Some(resp) = response
            && let Err(err) = write_stdio_message(&mut writer, &resp)
        {
            return Err(format!("failed to write Office MCP stdio response: {err}"));
        }
    }
}
