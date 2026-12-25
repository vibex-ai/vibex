//! Peer-instance CLI subcommands for headless `vibex-server`:
//!
//! - `vibex-server peer add <pairing-link> [--id ID] [--name NAME] [--trust same_owner|restricted_peer] [--allow-insecure-local-dev] [--json]`
//! - `vibex-server peer list [--json]`
//! - `vibex-server peer remove <instance_id> [--json]`
//! - `vibex-server peer pair [--permission ...] [--ttl-ms N] [--json]`

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use vibex_core::{
    ErrorCategory, PeerInstanceRecord, PeerTransportKind, PeerTrustTier, RemoteAuthProof,
    RemoteClientType, RemoteDevicePermissionLevel, RemotePairingCodeLink,
    UpsertPeerInstanceRequest, VibexError, normalize_peer_instance_id,
};
use vibex_db::{PeerInstanceRepository, apply_migrations, open_database};
use vibex_desktop_runtime::DesktopRuntimeConfig;
use vibex_remote_client::claim_peer_instance_pairing_code;

use crate::peer_pool::HeadlessPeerEndpointConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerCommand {
    Add {
        pairing_link: String,
        instance_id: Option<String>,
        display_name: Option<String>,
        trust_tier: PeerTrustTier,
        allow_insecure_local_dev: bool,
        json: bool,
    },
    List {
        json: bool,
    },
    Remove {
        instance_id: String,
        json: bool,
    },
    Pair {
        permission: RemoteDevicePermissionLevel,
        ttl_ms: Option<u32>,
        json: bool,
    },
}

impl PeerCommand {
    pub fn parse(args: &[String]) -> Result<Self, VibexError> {
        let sub = args.first().map(String::as_str).ok_or_else(|| {
            VibexError::validation(
                "server_peer_subcommand_missing",
                "peer requires a subcommand: add, list, remove, or pair",
            )
        })?;
        let rest = &args[1..];
        let json = rest.iter().any(|arg| arg == "--json");
        match sub {
            "add" => {
                let pairing_link = first_positional(rest).ok_or_else(|| {
                    VibexError::validation(
                        "server_peer_link_missing",
                        "peer add requires a vibex:// pairing link",
                    )
                })?;
                let instance_id = option_value(rest, "--id");
                let display_name = option_value(rest, "--name");
                let trust_tier = match option_value(rest, "--trust").as_deref() {
                    None | Some("same_owner") | Some("same-owner") => PeerTrustTier::SameOwner,
                    Some("restricted_peer") | Some("restricted-peer") | Some("restricted") => {
                        PeerTrustTier::RestrictedPeer
                    }
                    Some(other) => {
                        return Err(VibexError::validation(
                            "server_peer_trust_invalid",
                            format!(
                                "invalid --trust '{other}'; expected same_owner or restricted_peer"
                            ),
                        ));
                    }
                };
                let allow_insecure_local_dev =
                    rest.iter().any(|arg| arg == "--allow-insecure-local-dev");
                Ok(Self::Add {
                    pairing_link,
                    instance_id,
                    display_name,
                    trust_tier,
                    allow_insecure_local_dev,
                    json,
                })
            }
            "list" => Ok(Self::List { json }),
            "remove" | "rm" => {
                let instance_id = first_positional(rest).ok_or_else(|| {
                    VibexError::validation(
                        "server_peer_id_missing",
                        "peer remove requires an instance id",
                    )
                })?;
                Ok(Self::Remove { instance_id, json })
            }
            "pair" => {
                let permission = option_value(rest, "--permission")
                    .map(|v| parse_permission(&v))
                    .transpose()?
                    .unwrap_or(RemoteDevicePermissionLevel::FullControl);
                let ttl_ms = option_value(rest, "--ttl-ms")
                    .map(|value| {
                        value.parse::<u32>().map_err(|_| {
                            VibexError::validation(
                                "server_ttl_invalid",
                                "--ttl-ms must be an unsigned integer",
                            )
                        })
                    })
                    .transpose()?;
                Ok(Self::Pair {
                    permission,
                    ttl_ms,
                    json,
                })
            }
            other => Err(VibexError::validation(
                "server_peer_subcommand_unknown",
                format!("unknown peer subcommand '{other}'; expected add, list, remove, or pair"),
            )),
        }
    }
}

pub fn print_help() {
    println!(
        "  peer add <pairing-link> [--id ID] [--name NAME] [--trust same_owner|restricted_peer] [--allow-insecure-local-dev] [--json]"
    );
    println!(
        "                                       pair with a remote Vibex runtime as a PeerInstance"
    );
    println!("  peer list [--json]                   list registered peer Vibex instances");
    println!(
        "  peer remove <instance_id> [--json]   remove a peer instance and its stored credentials"
    );
    println!("  peer pair [--permission full-control] [--ttl-ms N] [--json]");
    println!(
        "                                       mint a peer-instance pairing code and link for another runtime"
    );
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PeerAddOutput {
    instance_id: String,
    server_id: String,
    display_name: String,
    endpoint_url: String,
    device_id: String,
    trust_tier: PeerTrustTier,
    credential_file: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PeerRemoveOutput {
    instance_id: String,
    removed: bool,
    credential_removed: bool,
}

pub async fn run(config: &DesktopRuntimeConfig, command: PeerCommand) -> Result<(), VibexError> {
    match command {
        PeerCommand::Add {
            pairing_link,
            instance_id,
            display_name,
            trust_tier,
            allow_insecure_local_dev,
            json,
        } => {
            run_peer_add(
                config,
                &pairing_link,
                instance_id.as_deref(),
                display_name.as_deref(),
                trust_tier,
                allow_insecure_local_dev,
                json,
            )
            .await
        }
        PeerCommand::List { json } => run_peer_list(config, json),
        PeerCommand::Remove { instance_id, json } => run_peer_remove(config, &instance_id, json),
        PeerCommand::Pair {
            permission,
            ttl_ms,
            json,
        } => {
            let response = crate::create_peer_instance_pairing_code(config, permission, ttl_ms)?;
            let certificate = crate::pinned_certificate_for_config(config)?;
            if json {
                crate::print_pairing_json(
                    config,
                    &response,
                    certificate,
                    Some(vibex_core::RemoteDeviceRole::PeerInstance),
                )?;
            } else {
                crate::print_pairing_entry(config, None, &response, certificate);
                println!("role=peer_instance");
                println!("pairing_hint=on the peer runtime: vibex-server peer add <pairing_link>");
                println!("warning=one-time code; it is not stored in plaintext");
            }
            Ok(())
        }
    }
}

async fn run_peer_add(
    config: &DesktopRuntimeConfig,
    pairing_link_raw: &str,
    explicit_instance_id: Option<&str>,
    explicit_display_name: Option<&str>,
    trust_tier: PeerTrustTier,
    allow_insecure_local_dev: bool,
    json: bool,
) -> Result<(), VibexError> {
    let link = RemotePairingCodeLink::parse(pairing_link_raw.trim())?;
    let server_url = link.normalized_server_url()?;
    let certificate_der = link.certificate_der()?;
    let local_label = std::env::var("HOSTNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "vibex-server-peer".to_string());

    let bundle = claim_peer_instance_pairing_code(
        server_url,
        link.pairing_code.clone(),
        local_label,
        allow_insecure_local_dev,
        certificate_der,
        None,
    )
    .await
    .map_err(|err| VibexError::new(ErrorCategory::Remote, err.code, err.message))?;

    let derived_name = explicit_display_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let trimmed = bundle.server_display_name.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .unwrap_or_else(|| bundle.server_id.clone());

    let candidate_id = explicit_instance_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| derive_peer_instance_id(&derived_name, &bundle.server_id));
    let instance_id = normalize_peer_instance_id(&candidate_id)
        .map_err(|msg| VibexError::validation("server_peer_id_invalid", msg))?
        .ok_or_else(|| {
            VibexError::validation(
                "server_peer_id_invalid",
                "peer instance id cannot be empty or 'local'",
            )
        })?;

    let credential_ref = format!("peer-{instance_id}");
    let endpoint_cfg = HeadlessPeerEndpointConfig {
        url: bundle.credential.server_url.clone(),
        auth: RemoteAuthProof {
            device_id: bundle.response.device.device_id.clone(),
            auth_token: bundle.response.auth_token.clone(),
        },
        client_type: Some(RemoteClientType::PeerRuntime),
        identity_private_key: Some(bundle.identity.private_key_base64()),
        expected_server_id: Some(bundle.server_id.clone()),
        expected_server_identity_public_key: bundle.credential.server_identity_public_key.clone(),
        pinned_tls_certificate_der: link.tls_certificate_der.clone(),
        allow_insecure_local_dev,
        relay: None,
    };

    let cred_path = write_peer_credential_file(&config.home_dir, &credential_ref, &endpoint_cfg)?;
    let record = upsert_peer_in_db(
        config,
        UpsertPeerInstanceRequest {
            instance_id: instance_id.clone(),
            server_id: bundle.server_id.clone(),
            display_name: derived_name.clone(),
            transport_kind: PeerTransportKind::Direct,
            endpoint_json: serde_json::json!({ "url": bundle.credential.server_url }),
            credential_ref,
            trust_tier,
            default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
            confirm_before_autonomous_ask: true,
            enabled: true,
        },
    )?;

    if json {
        let output = PeerAddOutput {
            instance_id: record.instance_id,
            server_id: record.server_id,
            display_name: record.display_name,
            endpoint_url: bundle.credential.server_url,
            device_id: bundle.response.device.device_id.as_str().to_string(),
            trust_tier: record.trust_tier,
            credential_file: cred_path.display().to_string(),
        };
        println!(
            "{}",
            serde_json::to_string(&output).map_err(|err| {
                VibexError::storage(
                    "server_peer_encode_failed",
                    format!("failed to encode peer add result: {err}"),
                )
            })?
        );
    } else {
        println!("peer_added={}", record.instance_id);
        println!("display_name={}", record.display_name);
        println!("server_id={}", record.server_id);
        println!("endpoint={}", bundle.credential.server_url);
        println!("device_id={}", bundle.response.device.device_id.as_str());
        println!("trust_tier={:?}", record.trust_tier);
        println!("credential_file={}", cred_path.display());
    }
    Ok(())
}

fn run_peer_list(config: &DesktopRuntimeConfig, json: bool) -> Result<(), VibexError> {
    let records = list_peers_in_db(config)?;
    if json {
        println!(
            "{}",
            serde_json::to_string(&records).map_err(|err| {
                VibexError::storage(
                    "server_peer_encode_failed",
                    format!("failed to encode peer list: {err}"),
                )
            })?
        );
        return Ok(());
    }
    if records.is_empty() {
        println!("No peer instances registered.");
        return Ok(());
    }
    for record in records {
        let enabled_label = if record.enabled {
            "enabled"
        } else {
            "disabled"
        };
        println!(
            "{}\t{}\t{:?}\t{:?}\t{}\tserver_id={}",
            record.instance_id,
            record.display_name,
            record.transport_kind,
            record.trust_tier,
            enabled_label,
            record.server_id
        );
    }
    Ok(())
}

fn run_peer_remove(
    config: &DesktopRuntimeConfig,
    raw_instance_id: &str,
    json: bool,
) -> Result<(), VibexError> {
    let instance_id = normalize_peer_instance_id(raw_instance_id)
        .map_err(|msg| VibexError::validation("server_peer_id_invalid", msg))?
        .ok_or_else(|| {
            VibexError::validation(
                "server_peer_id_invalid",
                "peer instance id cannot be empty or 'local'",
            )
        })?;
    let (removed, credential_removed) = remove_peer_in_db(config, &instance_id)?;
    if json {
        let output = PeerRemoveOutput {
            instance_id,
            removed,
            credential_removed,
        };
        println!(
            "{}",
            serde_json::to_string(&output).map_err(|err| {
                VibexError::storage(
                    "server_peer_encode_failed",
                    format!("failed to encode peer remove result: {err}"),
                )
            })?
        );
    } else if removed {
        println!("peer_removed={instance_id}");
        if credential_removed {
            println!("credential_removed=true");
        }
    } else {
        println!("peer_not_found={instance_id}");
    }
    Ok(())
}

static PEER_CREDENTIAL_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn validate_peer_credential_ref(credential_ref: &str) -> Result<(), VibexError> {
    let invalid = |reason: &str| {
        VibexError::validation(
            "server_peer_credential_ref_invalid",
            format!("invalid peer credential reference: {reason}"),
        )
    };
    if credential_ref.is_empty() || credential_ref.trim().is_empty() {
        return Err(invalid("credential_ref cannot be empty"));
    }
    if matches!(credential_ref, "." | "..")
        || credential_ref.contains('/')
        || credential_ref.contains('\\')
        || credential_ref.contains('\0')
    {
        return Err(invalid(
            "credential_ref must be a single path-safe file name",
        ));
    }
    let mut components = Path::new(credential_ref).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(invalid(
            "credential_ref must be a single path-safe file name",
        )),
    }
}

pub(crate) fn write_peer_credential_file(
    home_dir: &Path,
    credential_ref: &str,
    cfg: &HeadlessPeerEndpointConfig,
) -> Result<PathBuf, VibexError> {
    validate_peer_credential_ref(credential_ref)?;

    let body = serde_json::to_string_pretty(cfg).map_err(|err| {
        VibexError::storage(
            "server_peer_credential_encode_failed",
            format!("failed to serialize peer credentials: {err}"),
        )
    })?;

    let peers_dir = home_dir.join("peers");
    if let Some(parent) = peers_dir
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|err| {
            VibexError::storage(
                "server_peer_dir_create_failed",
                format!("failed to create {}: {err}", peers_dir.display()),
            )
        })?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(&peers_dir).map_err(|err| {
            VibexError::storage(
                "server_peer_dir_create_failed",
                format!("failed to create {}: {err}", peers_dir.display()),
            )
        })?;
        fs::set_permissions(&peers_dir, fs::Permissions::from_mode(0o700)).map_err(|err| {
            VibexError::storage(
                "server_peer_dir_permissions_failed",
                format!("failed to secure {}: {err}", peers_dir.display()),
            )
        })?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(&peers_dir).map_err(|err| {
            VibexError::storage(
                "server_peer_dir_create_failed",
                format!("failed to create {}: {err}", peers_dir.display()),
            )
        })?;
    }

    let path = peers_dir.join(format!("{credential_ref}.json"));
    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = PEER_CREDENTIAL_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = peers_dir.join(format!(".{credential_ref}.json.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(err) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&tmp_path);
                        return Err(VibexError::storage(
                            "server_peer_credential_permissions_failed",
                            format!("failed to secure {}: {err}", tmp_path.display()),
                        ));
                    }
                }
                opened = Some((tmp_path, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(VibexError::storage(
                    "server_peer_credential_write_failed",
                    format!(
                        "failed to create temporary credential file {}: {err}",
                        tmp_path.display()
                    ),
                ));
            }
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err(VibexError::storage(
            "server_peer_credential_write_failed",
            format!(
                "could not allocate unique temporary file for {}",
                path.display()
            ),
        ));
    };

    let write_result = file
        .write_all(body.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(VibexError::storage(
            "server_peer_credential_write_failed",
            format!("failed to write {}: {err}", path.display()),
        ));
    }

    if let Err(err) = rename_replacing(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(VibexError::storage(
            "server_peer_credential_write_failed",
            format!("failed to publish {}: {err}", path.display()),
        ));
    }

    Ok(path)
}

fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn upsert_peer_in_db(
    config: &DesktopRuntimeConfig,
    request: UpsertPeerInstanceRequest,
) -> Result<PeerInstanceRecord, VibexError> {
    fs::create_dir_all(&config.home_dir).map_err(|_| {
        VibexError::storage(
            "server_home_create_failed",
            "headless runtime home could not be created",
        )
    })?;
    let mut conn = open_database(&config.database_path)?;
    apply_migrations(&mut conn)?;
    PeerInstanceRepository::upsert(&conn, &request)
}

fn list_peers_in_db(config: &DesktopRuntimeConfig) -> Result<Vec<PeerInstanceRecord>, VibexError> {
    if !config.database_path.exists() {
        return Ok(Vec::new());
    }
    let mut conn = open_database(&config.database_path)?;
    apply_migrations(&mut conn)?;
    PeerInstanceRepository::list(&conn, false)
}

fn remove_peer_in_db(
    config: &DesktopRuntimeConfig,
    instance_id: &str,
) -> Result<(bool, bool), VibexError> {
    if !config.database_path.exists() {
        return Ok((false, false));
    }
    let mut conn = open_database(&config.database_path)?;
    apply_migrations(&mut conn)?;
    let existing = PeerInstanceRepository::get(&conn, instance_id)?;
    let removed = PeerInstanceRepository::remove(&conn, instance_id)?;
    let mut credential_removed = false;
    if let Some(record) = existing {
        let cred_ref = record.credential_ref.trim();
        if validate_peer_credential_ref(cred_ref).is_ok() {
            let path = config
                .home_dir
                .join("peers")
                .join(format!("{cred_ref}.json"));
            if path.exists() && fs::remove_file(&path).is_ok() {
                credential_removed = true;
            }
        }
    }
    Ok((removed, credential_removed))
}

fn derive_peer_instance_id(display_name: &str, server_id: &str) -> String {
    let sanitize = |raw: &str| -> String {
        let mut out = String::new();
        let mut prev_dash = false;
        for ch in raw.trim().chars() {
            if ch.is_ascii_alphanumeric() {
                out.push(ch.to_ascii_lowercase());
                prev_dash = false;
            } else if matches!(ch, '-' | '_' | '.' | ' ') && !out.is_empty() && !prev_dash {
                out.push('-');
                prev_dash = true;
            }
        }
        out.trim_end_matches('-').to_string()
    };
    let from_name = sanitize(display_name);
    if !from_name.is_empty() && from_name != "local" {
        return from_name;
    }
    let from_server = sanitize(server_id);
    if !from_server.is_empty() && from_server != "local" {
        return from_server;
    }
    "peer-instance".to_string()
}

fn first_positional(args: &[String]) -> Option<String> {
    let mut idx = 0usize;
    while idx < args.len() {
        let arg = args[idx].as_str();
        if matches!(
            arg,
            "--id" | "--name" | "--trust" | "--permission" | "--ttl-ms"
        ) {
            idx += 2;
            continue;
        }
        if arg.starts_with("--") {
            idx += 1;
            continue;
        }
        return Some(args[idx].clone());
    }
    None
}

fn option_value(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
        .or_else(|| {
            let prefix = format!("{name}=");
            args.iter()
                .find_map(|arg| arg.strip_prefix(&prefix).map(ToString::to_string))
        })
}

fn parse_permission(value: &str) -> Result<RemoteDevicePermissionLevel, VibexError> {
    match value {
        "peer-bot-only" | "peer_bot_only" | "colleague" => {
            Ok(RemoteDevicePermissionLevel::PeerBotOnly)
        }
        "read-only" | "read_only" | "readonly" => Ok(RemoteDevicePermissionLevel::ReadOnly),
        "approve-only" | "approve_only" | "approve" => Ok(RemoteDevicePermissionLevel::ApproveOnly),
        "full-control" | "full_control" | "full" => Ok(RemoteDevicePermissionLevel::FullControl),
        _ => Err(VibexError::validation(
            "server_permission_invalid",
            "permission must be one of peer-bot-only, read-only, approve-only, or full-control",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::DeviceId;

    #[test]
    fn parses_peer_subcommands_and_flags() {
        let add = PeerCommand::parse(&[
            "add".to_string(),
            "vibex://pair?url=https://peer.example".to_string(),
            "--id".to_string(),
            "gpu-box".to_string(),
            "--name".to_string(),
            "GPU Box".to_string(),
            "--trust".to_string(),
            "restricted_peer".to_string(),
            "--json".to_string(),
        ])
        .expect("parse peer add");
        assert_eq!(
            add,
            PeerCommand::Add {
                pairing_link: "vibex://pair?url=https://peer.example".to_string(),
                instance_id: Some("gpu-box".to_string()),
                display_name: Some("GPU Box".to_string()),
                trust_tier: PeerTrustTier::RestrictedPeer,
                allow_insecure_local_dev: false,
                json: true,
            }
        );

        assert_eq!(
            PeerCommand::parse(&["list".to_string(), "--json".to_string()]).expect("parse list"),
            PeerCommand::List { json: true }
        );
        assert_eq!(
            PeerCommand::parse(&["remove".to_string(), "gpu-box".to_string()])
                .expect("parse remove"),
            PeerCommand::Remove {
                instance_id: "gpu-box".to_string(),
                json: false,
            }
        );
        assert_eq!(
            PeerCommand::parse(&[
                "pair".to_string(),
                "--permission".to_string(),
                "approve-only".to_string(),
                "--ttl-ms".to_string(),
                "120000".to_string(),
            ])
            .expect("parse pair"),
            PeerCommand::Pair {
                permission: RemoteDevicePermissionLevel::ApproveOnly,
                ttl_ms: Some(120_000),
                json: false,
            }
        );
    }

    #[test]
    fn peer_credential_file_and_db_lifecycle_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = DesktopRuntimeConfig::isolated_preview(dir.path());
        let cfg = HeadlessPeerEndpointConfig {
            url: "https://peer-b.local:4242".to_string(),
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "tok_secret_123".to_string(),
            },
            client_type: Some(RemoteClientType::PeerRuntime),
            identity_private_key: Some("priv_key_b64".to_string()),
            expected_server_id: Some("srv_peer_b".to_string()),
            expected_server_identity_public_key: Some("pub_key_b64".to_string()),
            pinned_tls_certificate_der: None,
            allow_insecure_local_dev: false,
            relay: None,
        };
        let cred_path =
            write_peer_credential_file(&config.home_dir, "peer-gpu-box", &cfg).expect("write cred");
        assert!(cred_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&cred_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let stored = upsert_peer_in_db(
            &config,
            UpsertPeerInstanceRequest {
                instance_id: "gpu-box".to_string(),
                server_id: "srv_peer_b".to_string(),
                display_name: "GPU Box".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({ "url": "https://peer-b.local:4242" }),
                credential_ref: "peer-gpu-box".to_string(),
                trust_tier: PeerTrustTier::SameOwner,
                default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
                enabled: true,
            },
        )
        .expect("upsert peer");
        assert_eq!(stored.instance_id, "gpu-box");

        let listed = list_peers_in_db(&config).expect("list peers");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].display_name, "GPU Box");

        let (removed, cred_removed) = remove_peer_in_db(&config, "gpu-box").expect("remove peer");
        assert!(removed);
        assert!(cred_removed);
        assert!(!cred_path.exists());
        assert!(
            list_peers_in_db(&config)
                .expect("empty after remove")
                .is_empty()
        );
    }

    fn sample_peer_endpoint_config(auth_token: &str) -> HeadlessPeerEndpointConfig {
        HeadlessPeerEndpointConfig {
            url: "https://peer-b.local:4242".to_string(),
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: auth_token.to_string(),
            },
            client_type: Some(RemoteClientType::PeerRuntime),
            identity_private_key: Some("priv_key_b64".to_string()),
            expected_server_id: Some("srv_peer_b".to_string()),
            expected_server_identity_public_key: Some("pub_key_b64".to_string()),
            pinned_tls_certificate_der: None,
            allow_insecure_local_dev: false,
            relay: None,
        }
    }

    #[test]
    fn write_peer_credential_file_secures_dir_and_overwrites_atomically() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home_dir = dir.path().join("home");
        let peers_dir = home_dir.join("peers");

        let first = sample_peer_endpoint_config("tok_initial");
        let path = write_peer_credential_file(&home_dir, "peer-gpu-box", &first)
            .expect("write initial cred");
        assert_eq!(path, peers_dir.join("peer-gpu-box.json"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&peers_dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            // Pre-existing permissive peers/ directory must also be tightened to 0700.
            fs::set_permissions(&peers_dir, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let updated = sample_peer_endpoint_config("tok_rotated");
        let overwritten = write_peer_credential_file(&home_dir, "peer-gpu-box", &updated)
            .expect("overwrite cred");
        assert_eq!(overwritten, path);
        let parsed: HeadlessPeerEndpointConfig =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed.auth.auth_token, "tok_rotated");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&peers_dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let leftover_temps: Vec<_> = fs::read_dir(&peers_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "no temporary credential files should remain: {leftover_temps:?}"
        );
    }

    #[test]
    fn write_peer_credential_file_cleans_up_temp_file_on_publish_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home_dir = dir.path().join("home");
        let peers_dir = home_dir.join("peers");
        let target_collision = peers_dir.join("peer-collision.json");
        fs::create_dir_all(&target_collision).unwrap();

        let cfg = sample_peer_endpoint_config("tok_secret");
        let err = write_peer_credential_file(&home_dir, "peer-collision", &cfg)
            .expect_err("rename over directory must fail");
        assert_eq!(err.code, "server_peer_credential_write_failed");

        let leftover_temps: Vec<_> = fs::read_dir(&peers_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "failed publish must clean up temp file: {leftover_temps:?}"
        );
    }

    #[test]
    fn write_peer_credential_file_rejects_invalid_and_traversal_refs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home_dir = dir.path().join("home");
        let cfg = sample_peer_endpoint_config("tok_secret");

        for invalid_ref in [
            "",
            "   ",
            ".",
            "..",
            "../outside",
            "..\\outside",
            "a/b",
            "a\\b",
            "peer\0bad",
            "/etc/passwd",
        ] {
            let Err(err) = write_peer_credential_file(&home_dir, invalid_ref, &cfg) else {
                panic!("expected rejection for {invalid_ref:?}");
            };
            assert_eq!(
                err.code, "server_peer_credential_ref_invalid",
                "unexpected error code for {invalid_ref:?}"
            );
        }
        assert!(!dir.path().join("outside.json").exists());
        assert!(!home_dir.join("outside.json").exists());
        assert!(!home_dir.join("peers").exists());
    }
}
