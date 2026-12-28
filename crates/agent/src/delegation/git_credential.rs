//! Stateless Git credential helper (`--forge-git-credential`) bridging `git`
//! HTTPS push/fetch calls from Bot coding workers back to the runtime's local
//! loopback delegation broker to mint short-lived GitHub App installation tokens.
//!
//! No GitHub tokens are stored in environment variables, `.git/config`, or disk:
//! this helper only holds a per-session loopback capability token and strictly
//! enforces `protocol=https` plus single-line protocol-injection checks.

use std::io::{self, BufRead, Read, Write};
use std::net::SocketAddr;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::net::TcpStream;

use super::framing::{encode_json, read_bounded_line, write_frame};
use super::{BROKER_IO_TIMEOUT, MAX_BROKER_LINE_BYTES};

pub const GIT_CREDENTIAL_ENDPOINT_ENV: &str = "VIBEX_GIT_CREDENTIAL_ENDPOINT";
pub const GIT_CREDENTIAL_TOKEN_ENV: &str = "VIBEX_GIT_CREDENTIAL_TOKEN";
pub const GIT_CREDENTIAL_SESSION_ENV: &str = "VIBEX_GIT_CREDENTIAL_SESSION";
pub const GIT_CREDENTIAL_AUTHORITY_ENV: &str = "VIBEX_GIT_CREDENTIAL_AUTHORITY";
pub const GIT_CREDENTIAL_ACTIVATION_ENV: &str = "VIBEX_GIT_CREDENTIAL_ACTIVATION";

const MAX_CREDENTIAL_STDIN_BYTES: usize = 16 * 1024;
const CREDENTIAL_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Default, PartialEq, Eq)]
struct GitCredentialQuery {
    protocol: Option<String>,
    host: Option<String>,
    path: Option<String>,
}

// Credentials intentionally do not implement Debug.
#[derive(Clone)]
struct GitCredentialHelperConfig {
    endpoint: SocketAddr,
    token: String,
    session_id: String,
    authority: String,
    activation_revision: u64,
}

impl GitCredentialHelperConfig {
    fn from_environment() -> Result<Self, String> {
        fn required(name: &str) -> Result<String, String> {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| format!("{name} is missing"))
        }
        let endpoint = required(GIT_CREDENTIAL_ENDPOINT_ENV)?
            .parse::<SocketAddr>()
            .ok()
            .filter(|address| address.ip().is_loopback())
            .ok_or_else(|| {
                "the git credential broker endpoint must be a loopback address".to_string()
            })?;
        let session_id = required(GIT_CREDENTIAL_SESSION_ENV)?;
        vibex_core::VibexSessionId::parse(session_id.clone())
            .map_err(|_| "the git credential session id is invalid".to_string())?;
        let activation_revision = required(GIT_CREDENTIAL_ACTIVATION_ENV)?
            .parse::<u64>()
            .ok()
            .filter(|rev| *rev > 0)
            .ok_or_else(|| "the git credential activation revision is invalid".to_string())?;
        Ok(Self {
            endpoint,
            token: required(GIT_CREDENTIAL_TOKEN_ENV)?,
            session_id,
            authority: required(GIT_CREDENTIAL_AUTHORITY_ENV)?,
            activation_revision,
        })
    }
}

fn parse_credential_stdin<R: BufRead>(reader: R) -> io::Result<GitCredentialQuery> {
    let mut query = GitCredentialQuery::default();
    let mut limited = reader.take(MAX_CREDENTIAL_STDIN_BYTES as u64);
    let mut raw = String::new();
    limited.read_to_string(&mut raw)?;
    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            break;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "protocol" => query.protocol = Some(value.to_ascii_lowercase()),
            "host" => query.host = Some(value.to_string()),
            "path" => query.path = Some(value.to_string()),
            _ => {}
        }
    }
    Ok(query)
}

fn format_credential_response(username: &str, password: &str) -> Result<String, String> {
    let is_safe =
        |s: &str| !s.is_empty() && !s.contains('\n') && !s.contains('\r') && !s.contains('\0');
    if !is_safe(username) || !is_safe(password) {
        return Err("resolved git credential contains unsafe control characters".to_string());
    }
    Ok(format!("username={username}\npassword={password}\n"))
}

async fn request_credential_from_broker(
    config: &GitCredentialHelperConfig,
    host: &str,
    path: Option<&str>,
) -> Result<(String, String), String> {
    let stream = tokio::time::timeout(BROKER_IO_TIMEOUT, TcpStream::connect(config.endpoint))
        .await
        .map_err(|_| "timed out connecting to Vibex git credential broker".to_string())?
        .map_err(|err| format!("failed to connect to Vibex git credential broker: {err}"))?;
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);

    let payload = json!({
        "token": config.token,
        "parentSessionId": config.session_id,
        "authority": config.authority,
        "activationRevision": config.activation_revision,
        "method": "forge_git_credential",
        "params": {
            "host": host,
            "path": path,
        }
    });
    let encoded = encode_json(&payload, MAX_BROKER_LINE_BYTES - 1)
        .map_err(|err| format!("failed to encode git credential request: {err}"))?;
    tokio::time::timeout(BROKER_IO_TIMEOUT, write_frame(&mut writer, &encoded))
        .await
        .map_err(|_| "timed out writing git credential request".to_string())?
        .map_err(|err| format!("failed writing git credential request: {err}"))?;

    let line = tokio::time::timeout(
        CREDENTIAL_REQUEST_TIMEOUT,
        read_bounded_line(&mut reader, MAX_BROKER_LINE_BYTES),
    )
    .await
    .map_err(|_| "timed out waiting for Vibex git credential broker".to_string())?
    .map_err(|err| format!("failed reading git credential response: {err}"))?
    .ok_or_else(|| "Vibex git credential broker closed the connection".to_string())?;

    let response: Value = serde_json::from_slice(&line)
        .map_err(|err| format!("invalid git credential broker response: {err}"))?;
    if !response.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        let msg = response
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("Vibex git credential broker denied credential request");
        return Err(msg.to_string());
    }
    let username = response
        .pointer("/value/username")
        .and_then(Value::as_str)
        .ok_or_else(|| "git credential response missing username".to_string())?
        .to_string();
    let password = response
        .pointer("/value/password")
        .and_then(Value::as_str)
        .ok_or_else(|| "git credential response missing password".to_string())?
        .to_string();
    Ok((username, password))
}

/// Entry point for `vibex-desktop --forge-git-credential <get|store|erase>` and
/// `vibex-server --forge-git-credential <get|store|erase>`.
pub fn run_forge_git_credential_helper(args: &[String]) -> Result<(), String> {
    let action = args.first().map(String::as_str).unwrap_or("");
    if action != "get" {
        // `store` and `erase` are intentional no-ops: ephemeral GitHub App
        // tokens are cached solely inside the runtime process memory.
        return Ok(());
    }
    let stdin = io::stdin();
    let query = parse_credential_stdin(stdin.lock())
        .map_err(|err| format!("failed reading git credential stdin: {err}"))?;
    if query.protocol.as_deref() != Some("https") {
        return Ok(());
    }
    let Some(host) = query
        .host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(());
    };

    let config = GitCredentialHelperConfig::from_environment()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let (username, password) = runtime.block_on(request_credential_from_broker(
        &config,
        host,
        query.path.as_deref(),
    ))?;
    let output = format_credential_response(&username, &password)?;
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(output.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|err| format!("failed writing git credential stdout: {err}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn parses_git_credential_stdin_and_rejects_control_chars() {
        let raw = b"protocol=HTTPS\nhost=github.com\npath=vibex-ai/vibex.git\n\nignored=1\n";
        let q = parse_credential_stdin(&raw[..]).unwrap();
        assert_eq!(q.protocol.as_deref(), Some("https"));
        assert_eq!(q.host.as_deref(), Some("github.com"));
        assert_eq!(q.path.as_deref(), Some("vibex-ai/vibex.git"));

        let sample_token = format!("ghs_{}", vibex_core::RequestId::new().as_str());
        let expected = format!("username=x-access-token\npassword={sample_token}\n");
        assert_eq!(
            format_credential_response("x-access-token", &sample_token).unwrap(),
            expected
        );
        let injected_newline = format!("{sample_token}\npassword=evil");
        assert!(format_credential_response("x-access-token", &injected_newline).is_err());
        assert!(format_credential_response("bad\ruser", &sample_token).is_err());
    }

    #[test]
    fn non_get_actions_are_silent_noops() {
        assert!(run_forge_git_credential_helper(&["store".to_string()]).is_ok());
        assert!(run_forge_git_credential_helper(&["erase".to_string()]).is_ok());
    }

    #[tokio::test]
    async fn exchanges_credential_over_loopback_broker_protocol() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut reader = BufReader::new(reader);
            let line = read_bounded_line(&mut reader, MAX_BROKER_LINE_BYTES)
                .await
                .unwrap()
                .unwrap();
            let req: Value = serde_json::from_slice(&line).unwrap();
            assert_eq!(req["method"], "forge_git_credential");
            assert_eq!(req["params"]["host"], "github.com");
            assert_eq!(req["params"]["path"], "vibex-ai/vibex.git");
            assert_eq!(req["token"], "activation_test_token");

            let resp = json!({
                "ok": true,
                "value": {
                    "username": "x-access-token",
                    "password": "ghs_ephemeral_loopback_token"
                }
            });
            let bytes = encode_json(&resp, MAX_BROKER_LINE_BYTES - 1).unwrap();
            write_frame(&mut writer, &bytes).await.unwrap();
        });

        let config = GitCredentialHelperConfig {
            endpoint: addr,
            token: "activation_test_token".to_string(),
            session_id: vibex_core::VibexSessionId::new().as_str().to_string(),
            authority: "local".to_string(),
            activation_revision: 1,
        };
        let (user, pass) =
            request_credential_from_broker(&config, "github.com", Some("vibex-ai/vibex.git"))
                .await
                .unwrap();
        server.await.unwrap();
        assert_eq!(user, "x-access-token");
        assert_eq!(pass, "ghs_ephemeral_loopback_token");
    }
}
