//! Shared plugin system, marketplace, security advisory, theme-plugin, and
//! publishing contracts.
//!
//! This module owns canonical identifiers, manifest schemas, durable record
//! DTOs, update permission-delta calculation, and deterministic metadata-only
//! validation. It has zero filesystem, network, database, or UI framework
//! dependencies.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::str::FromStr;

use semver::{Version, VersionReq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use url::Url;

use crate::error::{VibexError, VibexResult};
use crate::ids::VibexSessionId;

/// Canonical manifest schema marker for `vibex-plugin.json`.
pub const PLUGIN_MANIFEST_SCHEMA_VERSION: &str = "vibex-plugin.v1";

/// Supported manifest schema versions accepted by [`parse_plugin_manifest_compat`].
pub const SUPPORTED_PLUGIN_MANIFEST_SCHEMAS: &[&str] = &[PLUGIN_MANIFEST_SCHEMA_VERSION];

/// Current stable `@vibex/api` HostChannel contract version.
pub const PLUGIN_API_VERSION: &str = "1.0.0";

/// Minimum permitted interval for plugin scheduled polling connectors (60s).
pub const PLUGIN_MIN_SCHEDULE_INTERVAL_SECS: u64 = 60;

/// Reserved plugin setting key prefix storing per-schedule enabled overrides
/// (`__schedule_enabled.<schedule_id>`).
pub const PLUGIN_SCHEDULE_ENABLED_SETTING_PREFIX: &str = "__schedule_enabled.";

/// Builds the reserved plugin setting key controlling whether a declared
/// `contributes.schedules` entry is enabled.
pub fn plugin_schedule_enabled_setting_key(schedule_id: &str) -> String {
    format!("{PLUGIN_SCHEDULE_ENABLED_SETTING_PREFIX}{schedule_id}")
}

/// Hard body limit (2 MiB) for inbound plugin webhooks.
pub const PLUGIN_WEBHOOK_MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Canonical static marketplace catalog schema marker (`catalog.v1.json`).
pub const PLUGIN_CATALOG_SCHEMA_VERSION: &str = "vibex-plugin-catalog.v1";

/// Canonical security advisory feed schema marker (`advisories.v1.json`).
pub const PLUGIN_ADVISORIES_SCHEMA_VERSION: &str = "vibex-plugin-advisories.v1";

/// Canonical official marketplace blocklist schema marker (`blocklist.v1.json`).
pub const PLUGIN_BLOCKLIST_SCHEMA_VERSION: &str = "vibex-plugin-blocklist.v1";

/// Official public index repository for zero-server catalog distribution.
pub const PLUGIN_REGISTRY_REPO: &str = "vibex-ai/vibex-plugins";

/// GitHub repository topic for public community plugin discovery.
pub const PLUGIN_GITHUB_TOPIC: &str = "vibex-plugin";

/// GitHub repository topic for private ("Only me") cross-device plugin sync.
pub const PLUGIN_GITHUB_PRIVATE_TOPIC: &str = "vibex-plugin-private";

/// Hard archive and extraction ceilings enforced across local check, install,
/// and marketplace ingestion.
pub const PLUGIN_MAX_ARCHIVE_BYTES: u64 = 16 * 1024 * 1024;
pub const PLUGIN_MAX_THEME_ARCHIVE_BYTES: u64 = 32 * 1024 * 1024;
pub const PLUGIN_MAX_EXTRACTED_BYTES: u64 = 32 * 1024 * 1024;
pub const PLUGIN_MAX_THEME_EXTRACTED_BYTES: u64 = 64 * 1024 * 1024;
pub const PLUGIN_MAX_FILES: usize = 400;
pub const PLUGIN_MAX_SINGLE_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const PLUGIN_MAX_ICON_BYTES: u64 = 1024 * 1024;
pub const PLUGIN_CATALOG_MAX_AGE_MS: i64 = 48 * 60 * 60 * 1000;
pub const PLUGIN_IDLE_SUGGESTION_DAYS: i64 = 30;
pub const PLUGIN_IDLE_SUGGESTION_MS: i64 = PLUGIN_IDLE_SUGGESTION_DAYS * 24 * 60 * 60 * 1000;
pub const PLUGIN_MAX_RELEASE_NOTES_CHARS: usize = 4_000;
pub const PLUGIN_MAX_AGENT_TOOL_NAME_CHARS: usize = 64;
pub const PLUGIN_THEME_MAX_DECORATIONS: usize = 8;
pub const PLUGIN_THEME_MAX_SVG_BYTES: usize = 256 * 1024;
/// Current `nsh` JS runtime version embedded in Vibex Desktop.
pub const CURRENT_NSH_RUNTIME_VERSION: &str = "0.11.1";

/// Returns `true` when a plugin's optional `apiVersion` declaration is
/// compatible with `current_api_version` (e.g. `"1.0.0"`).
///
/// Accepts:
/// - `None` or empty: defaults to v1 (compatible);
/// - Bare major (`"1"`): matches `cur.major == 1`;
/// - Bare `major.minor` (`"1.0"`): matches `cur.major == major && cur.minor >= minor`;
/// - Bare SemVer (`"1.0.0"`): matches `cur.major == req.major && cur >= req`;
/// - Explicit SemVer requirement range (`"^1.0"`, `">=1.0.0, <2.0.0"`).
pub fn is_plugin_api_version_compatible(required: Option<&str>, current_api_version: &str) -> bool {
    let Some(raw) = required.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Ok(cur) = Version::parse(current_api_version.trim()) else {
        return true;
    };
    if let Ok(major) = raw.parse::<u64>() {
        return cur.major == major;
    }
    if let Some((maj, min)) = raw.split_once('.')
        && !min.contains('.')
        && let (Ok(major), Ok(minor)) = (maj.parse::<u64>(), min.parse::<u64>())
    {
        return cur.major == major && cur.minor >= minor;
    }
    if let Ok(req) = Version::parse(raw) {
        return cur.major == req.major && cur >= req;
    }
    if let Ok(req_range) = VersionReq::parse(raw) {
        return req_range.matches(&cur);
    }
    false
}

/// Returns `true` when `raw` is a syntactically valid `apiVersion` declaration.
pub fn is_valid_plugin_api_version(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.parse::<u64>().is_ok() {
        return true;
    }
    if let Some((maj, min)) = trimmed.split_once('.')
        && !min.contains('.')
        && maj.parse::<u64>().is_ok()
        && min.parse::<u64>().is_ok()
    {
        return true;
    }
    Version::parse(trimmed).is_ok() || VersionReq::parse(trimmed).is_ok()
}

/// Returns `true` when a plugin's optional `nshRuntimeVersion` declaration is
/// compatible with `current_nsh_version`.
///
/// Because Vibex plugins distribute UTF-8 ESM JS source (`ui/bundle.js`)
/// backed by Vibex-owned `@vibex/api` / `@vibex/ui` host shims and host-local
/// `BYTECODE_VERSION`-keyed AOT bytecode caching (never raw `.nshc` bytecode):
/// - Bare SemVer strings (`"0.11.0"`) act as a minimum feature floor
///   (`current >= required`) so plugins survive routine `nsh` upgrades
///   (`0.11 -> 0.12 -> 1.0`) without false breakage.
/// - Explicit SemVer requirement ranges containing comparator operators
///   (`^`, `~`, `=`, `>=`, `<`, `,`, `*`) evaluate strictly via
///   `semver::VersionReq`, allowing authors who intentionally depend on a
///   narrow `nsh` range to pin an upper bound.
pub fn is_nsh_runtime_version_compatible(
    required: Option<&str>,
    current_nsh_version: &str,
) -> bool {
    let Some(raw) = required.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Ok(cur) = Version::parse(current_nsh_version.trim()) else {
        return true;
    };
    if let Ok(req) = Version::parse(raw) {
        return cur >= req;
    }
    if let Ok(req_range) = VersionReq::parse(raw) {
        return req_range.matches(&cur);
    }
    false
}

/// Parses a `vibex-plugin.json` document through the version-dispatched
/// compatibility adapter. Today `vibex-plugin.v1` maps directly; future
/// schema revisions (`v2+`) will upgrade `v1` manifests into the canonical
/// in-memory [`PluginManifest`] model here without breaking installed plugins.
pub fn parse_plugin_manifest_compat(raw_json: &str) -> VibexResult<PluginManifest> {
    let raw_value: Value = serde_json::from_str(raw_json).map_err(|err| {
        VibexError::validation(
            "plugin_manifest_invalid",
            format!("invalid vibex-plugin.json syntax: {err}"),
        )
    })?;
    let schema = raw_value
        .get("schemaVersion")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if !SUPPORTED_PLUGIN_MANIFEST_SCHEMAS.contains(&schema.as_str()) {
        return Err(VibexError::validation(
            "plugin_manifest_schema_unsupported",
            format!(
                "unsupported schemaVersion `{schema}`; supported schemas: {}",
                SUPPORTED_PLUGIN_MANIFEST_SCHEMAS.join(", ")
            ),
        ));
    }
    serde_json::from_value(raw_value).map_err(|err| {
        VibexError::validation(
            "plugin_manifest_invalid",
            format!("failed to decode `{schema}` manifest: {err}"),
        )
    })
}

/// Whitelisted desktop UI icon slots that theme plugins may override with
/// static, sanitized SVG icons.
pub const PLUGIN_THEME_ALLOWED_ICON_SLOTS: &[&str] = &[
    "composer_send",
    "brand_mark",
    "composer_sparkle",
    "sidebar_new_session",
    "sidebar_plugins",
];

/// Validates that an SVG asset contributed by a theme plugin is static,
/// self-contained, and free of scripts, inline event handlers, and external
/// network references (while permitting standard XML namespace URIs).
pub fn is_safe_plugin_svg_bytes(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > PLUGIN_THEME_MAX_SVG_BYTES {
        return false;
    }
    let Ok(raw) = std::str::from_utf8(bytes) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    if !lower.contains("<svg") || !lower.contains("</svg>") {
        return false;
    }
    for forbidden in [
        "<script",
        "</script",
        "<foreignobject",
        "<iframe",
        "<object",
        "<embed",
        "javascript:",
        "vbscript:",
        "data:text/html",
        "url(http://",
        "url(https://",
        "url('http://",
        "url('https://",
        "url(\"http://",
        "url(\"https://",
    ] {
        if lower.contains(forbidden) {
            return false;
        }
    }
    // Reject inline `on*="..."` event handler attributes.
    let bytes_lc = lower.as_bytes();
    for i in 0..bytes_lc.len().saturating_sub(4) {
        if matches!(bytes_lc[i], b' ' | b'\t' | b'\n' | b'\r' | b'/')
            && bytes_lc[i + 1] == b'o'
            && bytes_lc[i + 2] == b'n'
            && bytes_lc[i + 3].is_ascii_alphabetic()
        {
            let mut j = i + 4;
            while j < bytes_lc.len() && bytes_lc[j].is_ascii_alphabetic() {
                j += 1;
            }
            while j < bytes_lc.len() && bytes_lc[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes_lc.len() && bytes_lc[j] == b'=' {
                return false;
            }
        }
    }
    // Reject `href` / `src` attributes pointing to external network URLs.
    for attr in ["href=\"http", "href='http", "src=\"http", "src='http"] {
        if lower.contains(attr) {
            return false;
        }
    }
    true
}

/// Returns `true` when `value` parses as a valid SemVer version string.
pub fn is_valid_plugin_semver(value: &str) -> bool {
    Version::parse(value).is_ok()
}

/// Globally unique plugin identifier: `<publisher>.<slug>` or `local.<slug>`.
///
/// Both segments are single-hyphen lowercase kebab-case slugs (`a-z`, `0-9`,
/// single `-` separators, no consecutive `--`), keeping `<slug>--<theme-slug>`
/// theme namespaces unambiguous.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PluginId(String);

impl PluginId {
    pub fn parse(value: impl Into<String>) -> VibexResult<Self> {
        let raw = value.into();
        let trimmed = raw.trim();
        let Some((publisher, slug)) = trimmed.split_once('.') else {
            return Err(VibexError::validation(
                "plugin_id_invalid",
                format!("plugin id `{trimmed}` must use `<publisher>.<slug>` format"),
            ));
        };
        if slug.contains('.') || !is_plugin_segment(publisher, 32) || !is_plugin_segment(slug, 48) {
            return Err(VibexError::validation(
                "plugin_id_invalid",
                format!(
                    "plugin id `{trimmed}` must contain lowercase kebab-case publisher (<=32) and slug (<=48)"
                ),
            ));
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn publisher(&self) -> &str {
        self.0
            .split_once('.')
            .map(|(publisher, _)| publisher)
            .unwrap_or_default()
    }

    pub fn slug(&self) -> &str {
        self.0
            .split_once('.')
            .map(|(_, slug)| slug)
            .unwrap_or_default()
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PluginId {
    type Err = VibexError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for PluginId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PluginId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(value).map_err(serde::de::Error::custom)
    }
}

/// Validates a single-hyphen lowercase kebab-case identifier segment within
/// `max_len` ASCII bytes.
pub fn is_plugin_segment(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

/// Validates a public HTTPS URL suitable for plugin metadata (`homepage`,
/// `repository`, `helpUrl`) — forbids non-HTTPS schemes, embedded credentials
/// (`user:pass@`), control characters, and loopback/private/link-local hosts.
pub fn is_valid_plugin_public_https_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    !is_non_public_host(host)
}

/// Returns `true` when `host` targets a cloud instance metadata endpoint or
/// link-local metadata address that must ALWAYS be blocked for SSRF safety,
/// even when a plugin holds approved `network.privateHosts` grants.
pub fn is_cloud_metadata_host(host: &str) -> bool {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "instance-data.ec2.internal"
            | "metadata.azure.com"
            | "metadata.tencentyun.com"
    ) {
        return true;
    }
    let unbracketed = lower
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&lower);
    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                // AWS/GCP/Azure IMDS (169.254.169.254), link-local 169.254.0.0/16,
                // Alibaba Cloud IMDS (100.100.100.200), unspecified 0.0.0.0.
                v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                    || v4 == Ipv4Addr::new(100, 100, 100, 200)
            }
            IpAddr::V6(v6) => {
                if let Some(v4) = v6.to_ipv4_mapped() {
                    return v4.is_link_local()
                        || v4.is_unspecified()
                        || v4 == Ipv4Addr::new(100, 100, 100, 200);
                }
                let segs = v6.segments();
                v6.is_unspecified()
                    || v6.is_multicast()
                    || v6.is_unicast_link_local()
                    // AWS IPv6 IMDS fd00:ec2::254
                    || (segs[0] == 0xfd00 && segs[1] == 0x0ec2)
            }
        };
    }
    false
}

/// Validates a URL suitable for an explicitly approved enterprise/private
/// connector host (`https://`, or `http://` only when `allow_insecure_http`
/// is explicitly granted). Always rejects embedded userinfo, control chars,
/// and cloud metadata endpoints.
pub fn is_valid_plugin_private_url(raw: &str, allow_insecure_http: bool) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    let scheme_ok = match parsed.scheme() {
        "https" => true,
        "http" => allow_insecure_http,
        _ => false,
    };
    if !scheme_ok || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    !is_cloud_metadata_host(host)
}

/// Validates a declared `capabilities.network.privateHosts` pattern:
/// exact host, `host:port`, safe leading wildcard (`*.corp.local`), IPv4 CIDR
/// (`10.0.0.0/8`, `192.168.1.0/24`), or `${setting:<key>}` binding.
/// Rejects `*`, TLD wildcards, and cloud metadata targets.
pub fn is_valid_plugin_private_host_pattern(pattern: &str) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() || pat == "*" || pat.chars().any(char::is_control) {
        return false;
    }
    if let Some(rest) = pat.strip_prefix("${setting:")
        && let Some(key) = rest.strip_suffix('}')
    {
        let k = key.trim();
        return !k.is_empty()
            && k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    }
    if let Some((ip_str, prefix_str)) = pat.split_once('/') {
        let Ok(ip) = ip_str.parse::<Ipv4Addr>() else {
            return false;
        };
        let Ok(prefix) = prefix_str.parse::<u8>() else {
            return false;
        };
        if !(8..=32).contains(&prefix) || ip.is_link_local() || ip.is_unspecified() {
            return false;
        }
        return !is_cloud_metadata_host(ip_str);
    }
    let (host_part, port_part) = split_host_and_optional_port(pat);
    if let Some(port_str) = port_part
        && port_str.parse::<u16>().ok().filter(|&p| p > 0).is_none()
    {
        return false;
    }
    let host_lc = host_part.trim_end_matches('.').to_ascii_lowercase();
    if host_lc.is_empty() || is_cloud_metadata_host(&host_lc) {
        return false;
    }
    if let Some(suffix) = host_lc.strip_prefix("*.") {
        return !suffix.is_empty() && suffix.contains('.') && !suffix.contains('*');
    }
    !host_lc.contains('*')
}

/// Matches a concrete `(host, port)` against a resolved private-host pattern
/// (exact host, optional `:port`, safe wildcard `*.corp.local`, or IPv4 CIDR).
/// Always returns `false` for cloud metadata targets.
pub fn plugin_private_host_matches_pattern(pattern: &str, host: &str, port: Option<u16>) -> bool {
    let pat = pattern.trim();
    let target_host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if pat.is_empty() || target_host.is_empty() || is_cloud_metadata_host(&target_host) {
        return false;
    }
    if let Some((net_str, prefix_str)) = pat.split_once('/') {
        let (Ok(net_ip), Ok(prefix), Ok(target_ip)) = (
            net_str.parse::<Ipv4Addr>(),
            prefix_str.parse::<u8>(),
            target_host.parse::<Ipv4Addr>(),
        ) else {
            return false;
        };
        if !(8..=32).contains(&prefix) {
            return false;
        }
        let mask = if prefix == 0 {
            0u32
        } else {
            !0u32 << (32 - prefix)
        };
        return (u32::from(net_ip) & mask) == (u32::from(target_ip) & mask);
    }
    let (pat_host, pat_port) = split_host_and_optional_port(pat);
    if let Some(port_str) = pat_port {
        let Ok(expected_port) = port_str.parse::<u16>() else {
            return false;
        };
        if port != Some(expected_port) {
            return false;
        }
    }
    let pat_host_lc = pat_host.trim_end_matches('.').to_ascii_lowercase();
    let pat_unbracketed = pat_host_lc
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&pat_host_lc);
    let target_unbracketed = target_host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&target_host);
    if pat_unbracketed.starts_with("*.") {
        plugin_http_host_matches_pattern(pat_unbracketed, target_unbracketed)
    } else {
        !pat_unbracketed.contains('*') && pat_unbracketed == target_unbracketed
    }
}

fn split_host_and_optional_port(raw: &str) -> (&str, Option<&str>) {
    if let Some(rest) = raw.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        let host = &raw[..=end + 1];
        let after = &rest[end + 1..];
        let port = after.strip_prefix(':');
        return (host, port);
    }
    if let Some((h, p)) = raw.rsplit_once(':')
        && !h.contains(':')
    {
        return (h, Some(p));
    }
    (raw, None)
}

fn is_non_public_host(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
    {
        return true;
    }
    let unbracketed = lower
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&lower);
    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
            }
        };
    }
    false
}

/// Validates a relative archive/package path (`assets/icon.svg`, `themes/dark.json`).
pub fn is_safe_plugin_relative_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
    {
        return false;
    }
    trimmed
        .split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSourceKind {
    BuiltIn,
    Marketplace,
    GitRepository,
    LocalDirectory,
    AiAuthored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTrustTier {
    Official,
    Verified,
    Community,
    LocalDev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCategory {
    #[default]
    All,
    NativeUi,
    Theme,
    McpBundle,
    BotExtension,
    #[serde(alias = "connectors")]
    Connector,
    Development,
    Data,
    Productivity,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginVisibility {
    Public,
    Private,
    Unlisted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginAutoUpdatePolicy {
    #[default]
    Default,
    Auto,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginLifecycleState {
    Enabled,
    Disabled,
    PendingApproval,
    DisabledByAdvisory,
    Incompatible,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSlotKind {
    RightRail,
    WorkbenchTab,
    CustomEditor,
    BotStage,
    BotInspector,
    SettingsPage,
    StatusBar,
    FloatingWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCustomEditorPriority {
    #[default]
    Option,
    Default,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginAdvisorySeverity {
    Critical,
    High,
    Moderate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginActionKind {
    Install,
    Update,
    SwitchVersion,
    Uninstall,
    Publish,
    Unlist,
    Withdraw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginActionStatus {
    Claimed,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCheckSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginPublisherDeviceAuthState {
    Pending,
    SlowDown,
    Authorized,
    Expired,
    Denied,
}

/// Resolves the best plugin icon path for the active theme mode (`dark_mode`).
///
/// - Dark mode prefers `dark` -> `default` -> `light`.
/// - Light mode prefers `light` -> `default` -> `dark`.
pub fn resolve_themed_icon_path<'a>(
    default: Option<&'a str>,
    light: Option<&'a str>,
    dark: Option<&'a str>,
    dark_mode: bool,
) -> Option<&'a str> {
    let clean = |opt: Option<&'a str>| opt.map(str::trim).filter(|s| !s.is_empty());
    let (default, light, dark) = (clean(default), clean(light), clean(dark));
    if dark_mode {
        dark.or(default).or(light)
    } else {
        light.or(default).or(dark)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginViewContribution {
    pub id: String,
    pub title: String,
    pub slot: PluginSlotKind,
    pub entry: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_light: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_dark: Option<String>,
    #[serde(default)]
    pub supports_compact_mobile: bool,
}

impl PluginViewContribution {
    pub fn icon_for_theme(&self, dark_mode: bool) -> Option<&str> {
        resolve_themed_icon_path(
            self.icon.as_deref(),
            self.icon_light.as_deref(),
            self.icon_dark.as_deref(),
            dark_mode,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCustomEditorContribution {
    pub id: String,
    pub title: String,
    pub entry: String,
    #[serde(default)]
    pub file_patterns: Vec<String>,
    #[serde(default)]
    pub priority: PluginCustomEditorPriority,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginThemeWallpaper {
    #[serde(default)]
    pub light: Option<String>,
    #[serde(default)]
    pub dark: Option<String>,
    #[serde(default)]
    pub fit: Option<String>,
    #[serde(default)]
    pub default_opacity: Option<f32>,
    #[serde(default)]
    pub dim_percent: Option<u8>,
    #[serde(default)]
    pub blur_percent: Option<u8>,
}

/// Whitelisted declarative decoration anchor slots for Theme Pack v2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginThemeDecorationSlot {
    ComposerTopLeft,
    ComposerTopRight,
    ComposerTopEdge,
    SidebarFooter,
    WindowTopRight,
}

fn default_decoration_size() -> f32 {
    44.0
}

fn default_true_flag() -> bool {
    true
}

/// One declarative, non-interactive visual ornament anchored to a desktop UI
/// slot (for example a seasonal hat perched on the composer corner).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginThemeDecoration {
    pub slot: PluginThemeDecorationSlot,
    pub asset: String,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default = "default_decoration_size")]
    pub width: f32,
    #[serde(default = "default_decoration_size")]
    pub height: f32,
    #[serde(default)]
    pub offset_x: f32,
    #[serde(default)]
    pub offset_y: f32,
    #[serde(default)]
    pub opacity: Option<f32>,
}

/// Declarative composer focus/ambient border glow effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginComposerBorderEffect {
    pub kind: String,
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default)]
    pub intensity: Option<f32>,
    #[serde(default = "default_true_flag")]
    pub animated: bool,
}

/// Declarative window background ambient particle/atmosphere effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginAmbientEffect {
    pub kind: String,
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default)]
    pub density: Option<f32>,
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub opacity: Option<f32>,
}

/// Optional Theme Pack v2 visual effects block (`composerBorder` and `ambient`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginThemeEffects {
    #[serde(default)]
    pub composer_border: Option<PluginComposerBorderEffect>,
    #[serde(default)]
    pub ambient: Option<PluginAmbientEffect>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginThemeContribution {
    pub path: String,
    #[serde(default)]
    pub wallpaper: Option<PluginThemeWallpaper>,
    #[serde(default)]
    pub icon_overrides: BTreeMap<String, String>,
    #[serde(default)]
    pub decorations: Vec<PluginThemeDecoration>,
    #[serde(default)]
    pub effects: Option<PluginThemeEffects>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCommandContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub shortcut: Option<String>,
    #[serde(default)]
    pub when: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMenuContribution {
    pub location: String,
    pub command: String,
    #[serde(default)]
    pub when: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMcpServerContribution {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    pub transport: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// Optional environment variable templates for stdio MCP servers. Supports
    /// `${secret:<settingKey>}`, `${setting:<settingKey>}`, and
    /// `${oauth:access_token}` placeholders resolved exclusively on the host.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Optional HTTP header templates for HTTP/SSE MCP servers. Supports
    /// `${secret:<settingKey>}`, `${setting:<settingKey>}`, and
    /// `${oauth:access_token}` placeholders resolved exclusively on the host.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub expose_to_agents_by_default: bool,
}

/// Redirect callback mode used by plugin-level OAuth 2.0 authorization flows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginOAuthRedirectMode {
    /// Bind an ephemeral port (`http://127.0.0.1:<random>/oauth/callback`).
    #[default]
    LoopbackEphemeral,
    /// Try binding declared `redirectPorts` in order on `127.0.0.1` so providers
    /// requiring pre-registered exact loopback redirect URIs work seamlessly.
    LoopbackFixed,
    /// Route callback via OS custom URL scheme (`vibex://oauth/callback/<slug>`).
    CustomScheme,
}

/// OAuth 2.0 grant flow supported by a connector plugin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginOAuthGrantFlow {
    /// Browser-assisted OAuth 2.0 Authorization Code (+ optional PKCE).
    #[default]
    AuthorizationCode,
    /// RFC 8628 Device Authorization Grant (`deviceAuthorizeUrl` + `tokenUrl`).
    DeviceCode,
    /// Machine-to-machine OAuth 2.0 Client Credentials (`tokenUrl` only; ideal
    /// for enterprise apps like Feishu/Lark or DingTalk tenant tokens).
    ClientCredentials,
}

/// Declarative OAuth 2.0 / PKCE authorization metadata for connector plugins.
///
/// Tokens are exchanged and stored strictly inside the host Keychain and are
/// never returned in plaintext to the plugin QuickJS sandbox; plugins consume
/// them through `${oauth:access_token}` in host-proxied `vibex.http.request`
/// headers or contributed MCP servers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginOAuthContribution {
    pub provider_name: String,
    #[serde(default)]
    pub authorize_url: String,
    pub token_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_authorize_url: Option<String>,
    #[serde(default)]
    pub grant_flow: PluginOAuthGrantFlow,
    #[serde(default)]
    pub redirect_mode: PluginOAuthRedirectMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirect_ports: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id_setting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret_setting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_client_id: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default = "default_true")]
    pub pkce: bool,
    /// Client authentication style when exchanging at `tokenUrl`: `"body"`
    /// (default, OAuth 2.0 form parameters) or `"basic"` (HTTP Basic Auth,
    /// required by providers such as Notion).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_auth_method: Option<String>,
    /// Extra query parameters appended to `authorizeUrl` (e.g. `owner=user`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_authorize_params: BTreeMap<String, String>,
}

/// Verification strategy for an inbound plugin webhook endpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginWebhookAuthKind {
    /// Hex HMAC-SHA256 signature header (accepts optional `sha256=` prefix).
    #[default]
    HmacSha256,
    /// `Authorization: Bearer <secret>` header comparison (constant-time).
    BearerToken,
    /// Custom static secret header comparison (constant-time).
    StaticHeader,
}

/// Declarative inbound webhook endpoint exposed on `vibex-server`'s isolated
/// webhook listener at `POST /webhooks/plugins/<slug>/<id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginWebhookContribution {
    pub id: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub auth_kind: PluginWebhookAuthKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_header: Option<String>,
    /// `format: "secret"` setting key holding the webhook signing secret.
    pub secret_setting: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type_header: Option<String>,
    /// Optional plugin `agentTool` name invoked inside a bounded headless
    /// QuickJS worker when a verified webhook arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler_tool: Option<String>,
}

/// Declarative scheduled polling task driven by `DesktopRuntime`'s
/// `ScheduledTaskRunner` inside a bounded headless QuickJS worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginScheduleContribution {
    pub id: String,
    #[serde(default)]
    pub description: String,
    /// Polling cadence in seconds (minimum [`PLUGIN_MIN_SCHEDULE_INTERVAL_SECS`]).
    pub interval_secs: u64,
    /// Plugin `agentTool` name invoked on each schedule tick.
    pub tool_name: String,
    #[serde(default)]
    pub arguments: Value,
    #[serde(default)]
    pub enabled_by_default: bool,
}

/// Declarative IM chat channel bridge contributed by a connector plugin
/// (allowing Slack, Discord, WeCom, DingTalk, etc. without editing core enums).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginImChannelContribution {
    pub id: String,
    pub display_name: String,
    /// Plugin `agentTool` invoked to deliver outbound messages/cards.
    pub outbound_tool: String,
    /// Optional plugin `agentTool` invoked to probe channel credentials/health.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_tool: Option<String>,
    /// Optional `contributes.webhooks[].id` receiving inbound chat events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_id: Option<String>,
    #[serde(default)]
    pub supports_markdown: bool,
    #[serde(default)]
    pub supports_threads: bool,
}

/// Authentication configuration declared by a plugin-contributed Cloud Assistant
/// (`contributes.cloudAssistants[].auth`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCloudAssistantAuthConfig {
    pub kind: crate::CloudAssistantAuthKind,
    /// Optional OAuth reference matching the plugin's `contributes.oauth` entry
    /// (default `"default"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_ref: Option<String>,
    /// Optional HTTP header name used when injecting an API key on allowlisted hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_header: Option<String>,
    /// Optional public `https://` URL explaining where the user obtains an API key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_help_url: Option<String>,
    /// Optional public `https://` home URL for the third-party cloud service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_home_url: Option<String>,
}

/// Execution tier backing a plugin-contributed Cloud Assistant connector.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCloudAssistantExecutionKind {
    /// Layer 2 headless QuickJS `agentTools` executed inside Vibex's plugin sandbox.
    #[default]
    PluginTool,
    /// Layer 3 sandboxed out-of-process MCP server declared in `contributes.mcpServers`.
    McpServer,
}

/// Tool dispatch table mapping `CloudAssistantConnector` operations to plugin
/// `agentTools` or `mcpServers` tool names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCloudAssistantExecution {
    #[serde(default)]
    pub runtime: PluginCloudAssistantExecutionKind,
    /// Required when `runtime == McpServer`: must match `contributes.mcpServers[].id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_id: Option<String>,
    pub verify_account_tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_conversations_tool: Option<String>,
    pub read_conversation_tool: String,
    pub send_message_tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_turn_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve_approval_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_asleep_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_attachment_tool: Option<String>,
}

/// Declares a third-party Cloud Assistant connector contributed by a Vibex plugin
/// (`contributes.cloudAssistants[]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCloudAssistantContribution {
    pub id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub auth: PluginCloudAssistantAuthConfig,
    #[serde(default)]
    pub capabilities: crate::CloudAssistantCapabilities,
    #[serde(default)]
    pub poll_profile: crate::CloudAssistantPollProfile,
    pub execution: PluginCloudAssistantExecution,
}

impl PluginCloudAssistantContribution {
    pub fn connector_id(
        &self,
        plugin_id: &PluginId,
    ) -> VibexResult<crate::CloudAssistantConnectorId> {
        crate::CloudAssistantConnectorId::plugin(plugin_id.as_str(), &self.id)
    }
}

/// Non-secret OAuth connection summary exposed to Config Center and
/// `vibex.auth.status` (never contains plaintext access or refresh tokens).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginOAuthStatus {
    pub connected: bool,
    pub provider_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

/// One declarative hook rule loaded from a plugin's `contributes.hooks` JSON
/// descriptor (`hooks/*.json`).
///
/// Supported runtime events include `workspace.changed`, `session.changed`,
/// `agent.turn.completed`, `workspace.file.saved`, and `git.committed`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginHookRule {
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toast_message: Option<String>,
    /// Optional plugin `agentTool` invoked on the authority runtime when this
    /// lifecycle event fires (works both on Desktop and headless `vibex-server`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// Optional shallow key/value match filter applied to the event payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Value>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginAgentToolContribution {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub input_schema: Value,
}

/// Hard ceiling (2 MiB) for a compiled `.wasm` Model Gateway filter module.
pub const PLUGIN_GATEWAY_WASM_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Default deterministic instruction fuel budget per Wasm filter invocation.
pub const PLUGIN_GATEWAY_WASM_DEFAULT_FUEL: u64 = 500_000;
/// Maximum allowed instruction fuel budget per Wasm filter invocation.
pub const PLUGIN_GATEWAY_WASM_MAX_FUEL: u64 = 2_000_000;
/// Maximum linear memory pages (64 KiB each; 256 pages = 16 MiB) per Wasm filter instance.
pub const PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES: u32 = 256;

const fn default_gateway_filter_priority() -> i32 {
    100
}

fn default_gateway_filter_phases() -> Vec<PluginGatewayFilterPhase> {
    vec![PluginGatewayFilterPhase::Request]
}

/// Interception stage for a Model Gateway Wasm filter (`contributes.gatewayFilters`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginGatewayFilterPhase {
    Request,
    Response,
}

/// Failure disposition when a Model Gateway Wasm filter traps or exhausts fuel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginGatewayFilterFailureMode {
    /// Reject the gateway turn on Wasm trap or fuel exhaustion (default for security filters).
    #[default]
    FailClosed,
    /// Log a warning and forward the unmodified turn when the filter traps.
    FailOpen,
}

/// Declares a sandboxed WebAssembly filter (`vibex:gateway/filter@1.0.0`) attached
/// to `ModelGatewayService`'s Canonical IR pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginGatewayFilterContribution {
    pub id: String,
    /// Relative path inside the plugin package to the compiled `.wasm` module.
    pub wasm: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Optional route-group IDs to scope this filter to; empty matches all gateway requests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub route_groups: Vec<String>,
    #[serde(default = "default_gateway_filter_phases")]
    pub phases: Vec<PluginGatewayFilterPhase>,
    #[serde(default)]
    pub failure_mode: PluginGatewayFilterFailureMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_fuel: Option<u64>,
    #[serde(default = "default_gateway_filter_priority")]
    pub priority: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginContributes {
    #[serde(default)]
    pub views: Vec<PluginViewContribution>,
    /// Optional standalone JS bundle entry for headless/background `agentTools`,
    /// `webhooks`, `schedules`, `hooks`, and `imChannels` when no UI `views` are declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_entry: Option<String>,
    #[serde(default)]
    pub custom_editors: Vec<PluginCustomEditorContribution>,
    #[serde(default)]
    pub themes: Vec<PluginThemeContribution>,
    #[serde(default)]
    pub commands: Vec<PluginCommandContribution>,
    #[serde(default)]
    pub menus: Vec<PluginMenuContribution>,
    #[serde(default)]
    pub mcp_servers: Vec<PluginMcpServerContribution>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub prompts: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub agent_tools: Vec<PluginAgentToolContribution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<PluginOAuthContribution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub webhooks: Vec<PluginWebhookContribution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<PluginScheduleContribution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub im_channels: Vec<PluginImChannelContribution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cloud_assistants: Vec<PluginCloudAssistantContribution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gateway_filters: Vec<PluginGatewayFilterContribution>,
    #[serde(default)]
    pub settings_schema: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginHttpRule {
    pub host: String,
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub path_prefixes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginNetworkCapabilities {
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub http: Vec<PluginHttpRule>,
    #[serde(default)]
    pub sockets: Vec<String>,
    /// Explicitly approved enterprise/LAN/self-hosted targets (exact host,
    /// `host:port`, `*.corp.local`, IPv4 CIDR `10.0.0.0/8`, or `${setting:<key>}`).
    /// Never matches `*` or cloud metadata endpoints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub private_hosts: Vec<String>,
    /// Permits plain `http://` exclusively for approved `private_hosts`.
    /// Requires explicit user high-risk permission approval.
    #[serde(default)]
    pub allow_insecure_http: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginWindowsCapability {
    #[serde(default)]
    pub max_count: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginOpenUrlCapability {
    #[serde(default)]
    pub schemes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCapabilities {
    #[serde(default)]
    pub workspace: Vec<String>,
    #[serde(default)]
    pub git: Vec<String>,
    #[serde(default)]
    pub forge: Vec<String>,
    #[serde(default)]
    pub agent: Vec<String>,
    #[serde(default)]
    pub theme: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gateway: Vec<String>,
    #[serde(default)]
    pub network: PluginNetworkCapabilities,
    #[serde(default)]
    pub storage: bool,
    #[serde(default)]
    pub notifications: bool,
    #[serde(default)]
    pub clipboard: bool,
    #[serde(default)]
    pub windows: Option<PluginWindowsCapability>,
    #[serde(default)]
    pub open_url: Option<PluginOpenUrlCapability>,
}

impl PluginCapabilities {
    /// Expands all declared capabilities into a canonical sorted set of
    /// permission keys suitable for persistence and upgrade delta comparison.
    pub fn canonical_keys(&self) -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        for scope in &self.workspace {
            keys.insert(format!("workspace.{}", scope.trim().to_ascii_lowercase()));
        }
        for scope in &self.git {
            keys.insert(format!("git.{}", scope.trim().to_ascii_lowercase()));
        }
        for scope in &self.forge {
            keys.insert(format!("forge.{}", scope.trim().to_ascii_lowercase()));
        }
        for scope in &self.agent {
            keys.insert(format!("agent.{}", scope.trim().to_ascii_lowercase()));
        }
        for scope in &self.theme {
            keys.insert(format!("theme.{}", scope.trim().to_ascii_lowercase()));
        }
        for scope in &self.gateway {
            keys.insert(format!("gateway.{}", scope.trim().to_ascii_lowercase()));
        }
        for host in &self.network.hosts {
            keys.insert(format!("network.host:{}", host.trim().to_ascii_lowercase()));
        }
        for rule in &self.network.http {
            let mut methods: Vec<String> = rule
                .methods
                .iter()
                .map(|m| m.trim().to_ascii_uppercase())
                .collect();
            methods.sort();
            methods.dedup();
            let mut prefixes: Vec<String> = rule
                .path_prefixes
                .iter()
                .map(|p| p.trim().to_owned())
                .collect();
            prefixes.sort();
            prefixes.dedup();
            keys.insert(format!(
                "network.http:{}:[{}]:[{}]",
                rule.host.trim().to_ascii_lowercase(),
                methods.join(","),
                prefixes.join(",")
            ));
        }
        for socket in &self.network.sockets {
            keys.insert(format!(
                "network.socket:{}",
                socket.trim().to_ascii_lowercase()
            ));
        }
        for private_host in &self.network.private_hosts {
            keys.insert(format!(
                "network.private_host:{}",
                private_host.trim().to_ascii_lowercase()
            ));
        }
        if self.network.allow_insecure_http && !self.network.private_hosts.is_empty() {
            keys.insert("network.private_http_insecure".to_owned());
        }
        if self.storage {
            keys.insert("storage".to_owned());
        }
        if self.notifications {
            keys.insert("notifications".to_owned());
        }
        if self.clipboard {
            keys.insert("clipboard".to_owned());
        }
        if let Some(windows) = &self.windows
            && windows.max_count > 0
        {
            keys.insert(format!("windows.max:{}", windows.max_count));
        }
        if let Some(open_url) = &self.open_url {
            for scheme in &open_url.schemes {
                keys.insert(format!(
                    "open_url.scheme:{}",
                    scheme.trim().to_ascii_lowercase()
                ));
            }
        }
        keys
    }
}

/// A declared screenshot asset inside a plugin package (`vibex-plugin.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginScreenshot {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub caption_locales: BTreeMap<String, String>,
}

/// A resolved screenshot URL (local `file://` for installed plugins or public
/// `https://` for marketplace listings) rendered in the plugin detail gallery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginResolvedScreenshot {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub caption_locales: BTreeMap<String, String>,
}

/// Canonical `vibex-plugin.json` manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    pub id: PluginId,
    pub slug: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub name_locales: BTreeMap<String, String>,
    pub version: String,
    pub min_vibex_version: String,
    #[serde(default)]
    pub nsh_runtime_version: Option<String>,
    pub publisher: String,
    pub license: String,
    pub description: String,
    #[serde(default)]
    pub description_locales: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub readme_locales: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<PluginScreenshot>,
    #[serde(default)]
    pub category: PluginCategory,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_light: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_dark: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub contributes: PluginContributes,
    #[serde(default)]
    pub capabilities: PluginCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCheckFinding {
    pub severity: PluginCheckSeverity,
    pub code: String,
    pub path: Option<String>,
    pub message: String,
}

impl PluginCheckFinding {
    pub fn error(
        code: impl Into<String>,
        path: Option<impl Into<String>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: PluginCheckSeverity::Error,
            code: code.into(),
            path: path.map(Into::into),
            message: message.into(),
        }
    }

    pub fn warning(
        code: impl Into<String>,
        path: Option<impl Into<String>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: PluginCheckSeverity::Warning,
            code: code.into(),
            path: path.map(Into::into),
            message: message.into(),
        }
    }
}

impl PluginManifest {
    /// Resolves the best manifest icon path for the active theme mode.
    pub fn icon_for_theme(&self, dark_mode: bool) -> Option<&str> {
        resolve_themed_icon_path(
            self.icon.as_deref(),
            self.icon_light.as_deref(),
            self.icon_dark.as_deref(),
            dark_mode,
        )
    }

    /// Deterministic, side-effect-free metadata validation shared by local
    /// `plugin_check`, runtime installation, and marketplace verification.
    pub fn validate(&self) -> Vec<PluginCheckFinding> {
        let mut findings = Vec::new();
        if self.schema_version != PLUGIN_MANIFEST_SCHEMA_VERSION {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_schema_unsupported",
                Some("schemaVersion"),
                format!(
                    "expected schemaVersion `{PLUGIN_MANIFEST_SCHEMA_VERSION}`, found `{}`",
                    self.schema_version
                ),
            ));
        }
        if !is_plugin_segment(&self.slug, 48) {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_slug_invalid",
                Some("slug"),
                format!(
                    "plugin slug `{}` must be lowercase kebab-case (<=48 chars)",
                    self.slug
                ),
            ));
        } else if self.id.slug() != self.slug {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_slug_mismatch",
                Some("slug"),
                format!(
                    "manifest slug `{}` must match id suffix `{}`",
                    self.slug,
                    self.id.slug()
                ),
            ));
        }
        if !is_plugin_segment(&self.publisher, 32) {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_publisher_invalid",
                Some("publisher"),
                format!(
                    "publisher `{}` must be lowercase kebab-case (<=32 chars)",
                    self.publisher
                ),
            ));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 80 {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_name_invalid",
                Some("name"),
                "plugin name must be non-empty and at most 80 characters",
            ));
        }
        if self.description.trim().is_empty() || self.description.chars().count() > 240 {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_description_invalid",
                Some("description"),
                "plugin description must be non-empty and at most 240 characters",
            ));
        }
        if Version::parse(&self.version).is_err() {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_version_invalid",
                Some("version"),
                format!("version `{}` is not valid SemVer", self.version),
            ));
        }
        if Version::parse(&self.min_vibex_version).is_err() {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_min_vibex_version_invalid",
                Some("minVibexVersion"),
                format!(
                    "minVibexVersion `{}` is not valid SemVer",
                    self.min_vibex_version
                ),
            ));
        }
        if let Some(api_ver) = &self.api_version
            && !is_valid_plugin_api_version(api_ver)
        {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_api_version_invalid",
                Some("apiVersion"),
                format!("apiVersion `{api_ver}` is not a valid API version or SemVer range"),
            ));
        }
        if let Some(nsh_ver) = &self.nsh_runtime_version
            && Version::parse(nsh_ver).is_err()
            && VersionReq::parse(nsh_ver).is_err()
        {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_nsh_version_invalid",
                Some("nshRuntimeVersion"),
                format!("nshRuntimeVersion `{nsh_ver}` is not valid SemVer or SemVer range"),
            ));
        }
        if self.license.trim().is_empty() {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_license_missing",
                Some("license"),
                "license must declare an SPDX identifier",
            ));
        }
        for (field, icon_path) in [
            ("icon", self.icon.as_deref()),
            ("iconLight", self.icon_light.as_deref()),
            ("iconDark", self.icon_dark.as_deref()),
        ] {
            if let Some(icon) = icon_path
                && !is_safe_plugin_relative_path(icon)
            {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_icon_path_invalid",
                    Some(field),
                    format!("{field} path `{icon}` must be a safe relative package path"),
                ));
            }
        }
        for (tag, rel_readme) in &self.readme_locales {
            if !is_safe_plugin_relative_path(rel_readme) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_readme_path_invalid",
                    Some("readmeLocales"),
                    format!(
                        "localized README path `{rel_readme}` for `{tag}` must be a safe relative package path"
                    ),
                ));
            }
        }
        if self.screenshots.len() > 8 {
            findings.push(PluginCheckFinding::error(
                "plugin_manifest_screenshots_limit",
                Some("screenshots"),
                "at most 8 preview screenshots may be declared",
            ));
        }
        for shot in &self.screenshots {
            if !is_safe_plugin_relative_path(&shot.path) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_screenshot_path_invalid",
                    Some("screenshots"),
                    format!(
                        "screenshot path `{}` must be a safe relative package path",
                        shot.path
                    ),
                ));
            }
        }
        if let Some(homepage) = &self.homepage
            && !is_valid_plugin_public_https_url(homepage)
        {
            findings.push(PluginCheckFinding::error(
                "plugin_url_rejected",
                Some("homepage"),
                "homepage must be a public https:// URL without embedded credentials",
            ));
        }
        if let Some(repository) = &self.repository
            && !is_valid_plugin_public_https_url(repository)
        {
            findings.push(PluginCheckFinding::error(
                "plugin_url_rejected",
                Some("repository"),
                "repository must be a public https:// URL without embedded credentials",
            ));
        }
        for view in &self.contributes.views {
            if !is_plugin_segment(&view.id, 48) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_view_id_invalid",
                    Some("contributes.views"),
                    format!("view id `{}` must be lowercase kebab-case", view.id),
                ));
            }
            if !is_safe_plugin_relative_path(&view.entry) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_entry_path_invalid",
                    Some("contributes.views"),
                    format!("view entry `{}` must be a safe relative path", view.entry),
                ));
            }
            for icon in [
                view.icon.as_deref(),
                view.icon_light.as_deref(),
                view.icon_dark.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                if !is_safe_plugin_relative_path(icon) {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_icon_path_invalid",
                        Some("contributes.views"),
                        format!("view icon `{icon}` must be a safe relative package path"),
                    ));
                }
            }
        }
        for theme in &self.contributes.themes {
            if !is_safe_plugin_relative_path(&theme.path) {
                findings.push(PluginCheckFinding::error(
                    "plugin_theme_invalid",
                    Some("contributes.themes"),
                    format!("theme path `{}` must be a safe relative path", theme.path),
                ));
            }
            if let Some(wallpaper) = &theme.wallpaper {
                for path in wallpaper.light.iter().chain(wallpaper.dark.iter()) {
                    if !is_safe_plugin_relative_path(path) {
                        findings.push(PluginCheckFinding::error(
                            "plugin_theme_invalid",
                            Some("contributes.themes"),
                            format!("wallpaper path `{path}` must be a safe relative path"),
                        ));
                    }
                }
            }
        }
        for server in &self.contributes.mcp_servers {
            match server.transport.as_str() {
                "stdio" => {
                    if server
                        .command
                        .as_deref()
                        .is_none_or(|cmd| cmd.trim().is_empty())
                    {
                        findings.push(PluginCheckFinding::error(
                            "plugin_manifest_mcp_command_missing",
                            Some("contributes.mcpServers"),
                            format!("stdio MCP server `{}` requires a command", server.id),
                        ));
                    }
                }
                "http" | "sse" => {
                    if server
                        .url
                        .as_deref()
                        .is_none_or(|url| !is_valid_plugin_public_https_url(url))
                    {
                        findings.push(PluginCheckFinding::error(
                            "plugin_url_rejected",
                            Some("contributes.mcpServers"),
                            format!(
                                "remote MCP server `{}` requires a valid public https:// URL",
                                server.id
                            ),
                        ));
                    }
                }
                other => {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_mcp_transport_invalid",
                        Some("contributes.mcpServers"),
                        format!(
                            "MCP server `{}` uses unsupported transport `{other}`",
                            server.id
                        ),
                    ));
                }
            }
            for (k, v) in server.env.iter().chain(server.headers.iter()) {
                if k.trim().is_empty()
                    || k.chars().any(char::is_control)
                    || v.chars().any(char::is_control)
                {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_mcp_header_invalid",
                        Some("contributes.mcpServers"),
                        format!(
                            "MCP server `{}` contains an empty or control-character env/header entry",
                            server.id
                        ),
                    ));
                }
            }
        }
        let mut declared_commands = BTreeSet::new();
        for cmd in &self.contributes.commands {
            if cmd.id.trim().is_empty() || cmd.title.trim().is_empty() {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_command_invalid",
                    Some("contributes.commands"),
                    "contributed command must declare non-empty id and title",
                ));
            } else {
                declared_commands.insert(cmd.id.trim().to_owned());
            }
        }
        for menu in &self.contributes.menus {
            if menu.location.trim().is_empty() || menu.command.trim().is_empty() {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_menu_invalid",
                    Some("contributes.menus"),
                    "contributed menu item must declare non-empty location and command",
                ));
            } else if !declared_commands.is_empty()
                && !declared_commands.contains(menu.command.trim())
            {
                findings.push(PluginCheckFinding::warning(
                    "plugin_manifest_menu_command_unknown",
                    Some("contributes.menus"),
                    format!(
                        "menu entry references undeclared command `{}`",
                        menu.command
                    ),
                ));
            }
        }
        if let Some(oauth) = &self.contributes.oauth {
            if oauth.provider_name.trim().is_empty() {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_oauth_invalid",
                    Some("contributes.oauth"),
                    "contributes.oauth.providerName must be non-empty",
                ));
            }
            if !is_valid_plugin_public_https_url(&oauth.token_url) {
                findings.push(PluginCheckFinding::error(
                    "plugin_url_rejected",
                    Some("contributes.oauth"),
                    "contributes.oauth.tokenUrl must be a public https:// URL",
                ));
            }
            match oauth.grant_flow {
                PluginOAuthGrantFlow::AuthorizationCode => {
                    if !is_valid_plugin_public_https_url(&oauth.authorize_url) {
                        findings.push(PluginCheckFinding::error(
                            "plugin_url_rejected",
                            Some("contributes.oauth"),
                            "contributes.oauth.authorizeUrl must be a public https:// URL for authorization_code flow",
                        ));
                    }
                }
                PluginOAuthGrantFlow::DeviceCode => {
                    if oauth
                        .device_authorize_url
                        .as_deref()
                        .is_none_or(|url| !is_valid_plugin_public_https_url(url))
                    {
                        findings.push(PluginCheckFinding::error(
                            "plugin_url_rejected",
                            Some("contributes.oauth"),
                            "contributes.oauth.deviceAuthorizeUrl must be a public https:// URL for device_code flow",
                        ));
                    }
                }
                PluginOAuthGrantFlow::ClientCredentials => {}
            }
            if oauth.redirect_mode == PluginOAuthRedirectMode::LoopbackFixed {
                if oauth.redirect_ports.is_empty() || oauth.redirect_ports.len() > 8 {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_oauth_invalid",
                        Some("contributes.oauth.redirectPorts"),
                        "loopback_fixed redirect mode requires 1..=8 non-privileged ports",
                    ));
                } else if oauth.redirect_ports.iter().any(|&p| p < 1024) {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_oauth_invalid",
                        Some("contributes.oauth.redirectPorts"),
                        "contributes.oauth.redirectPorts must use non-privileged ports (>= 1024)",
                    ));
                }
            }
            if let Some(path) = oauth.redirect_path.as_deref()
                && (!path.starts_with('/')
                    || path.contains("..")
                    || path.chars().any(char::is_control))
            {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_oauth_invalid",
                    Some("contributes.oauth.redirectPath"),
                    format!("invalid contributes.oauth.redirectPath `{path}`"),
                ));
            }
            if let Some(method) = oauth.token_auth_method.as_deref()
                && !matches!(method.trim(), "body" | "basic")
            {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_oauth_invalid",
                    Some("contributes.oauth"),
                    format!(
                        "unsupported contributes.oauth.tokenAuthMethod `{method}` (expected `body` or `basic`)"
                    ),
                ));
            }
        }
        for private_host in &self.capabilities.network.private_hosts {
            if !is_valid_plugin_private_host_pattern(private_host) {
                findings.push(PluginCheckFinding::error(
                    "plugin_network_private_host_invalid",
                    Some("capabilities.network.privateHosts"),
                    format!(
                        "private host pattern `{private_host}` is invalid or targets a forbidden metadata endpoint"
                    ),
                ));
            }
        }
        let mut declared_webhooks = BTreeSet::new();
        for webhook in &self.contributes.webhooks {
            if !is_plugin_segment(&webhook.id, 48) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_webhook_invalid",
                    Some("contributes.webhooks"),
                    format!("webhook id `{}` must be lowercase kebab-case", webhook.id),
                ));
            } else {
                declared_webhooks.insert(webhook.id.clone());
            }
            if webhook.secret_setting.trim().is_empty() {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_webhook_invalid",
                    Some("contributes.webhooks"),
                    format!(
                        "webhook `{}` must declare a `secretSetting` key",
                        webhook.id
                    ),
                ));
            }
        }
        for schedule in &self.contributes.schedules {
            if !is_plugin_segment(&schedule.id, 48) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_schedule_invalid",
                    Some("contributes.schedules"),
                    format!("schedule id `{}` must be lowercase kebab-case", schedule.id),
                ));
            }
            if schedule.interval_secs < PLUGIN_MIN_SCHEDULE_INTERVAL_SECS {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_schedule_invalid",
                    Some("contributes.schedules"),
                    format!(
                        "schedule `{}` intervalSecs ({}) must be >= {PLUGIN_MIN_SCHEDULE_INTERVAL_SECS}",
                        schedule.id, schedule.interval_secs
                    ),
                ));
            }
            if schedule.tool_name.trim().is_empty() {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_schedule_invalid",
                    Some("contributes.schedules"),
                    format!(
                        "schedule `{}` must specify a non-empty toolName",
                        schedule.id
                    ),
                ));
            }
        }
        for channel in &self.contributes.im_channels {
            if !is_plugin_segment(&channel.id, 48) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_im_channel_invalid",
                    Some("contributes.imChannels"),
                    format!("imChannel id `{}` must be lowercase kebab-case", channel.id),
                ));
            }
            if channel.display_name.trim().is_empty() || channel.outbound_tool.trim().is_empty() {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_im_channel_invalid",
                    Some("contributes.imChannels"),
                    format!(
                        "imChannel `{}` requires non-empty displayName and outboundTool",
                        channel.id
                    ),
                ));
            }
            if let Some(wh) = channel.webhook_id.as_deref()
                && !declared_webhooks.contains(wh)
            {
                findings.push(PluginCheckFinding::warning(
                    "plugin_manifest_im_channel_webhook_unknown",
                    Some("contributes.imChannels"),
                    format!(
                        "imChannel `{}` references undeclared webhook `{wh}`",
                        channel.id
                    ),
                ));
            }
        }
        let declared_mcp_ids: BTreeSet<&str> = self
            .contributes
            .mcp_servers
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        let declared_agent_tools: BTreeSet<&str> = self
            .contributes
            .agent_tools
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        let mut seen_cloud_assistant_ids = BTreeSet::new();
        for ca in &self.contributes.cloud_assistants {
            if !is_plugin_segment(&ca.id, 48) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_cloud_assistant_invalid",
                    Some("contributes.cloudAssistants"),
                    format!(
                        "cloudAssistant id `{}` must be lowercase kebab-case (<=48 chars)",
                        ca.id
                    ),
                ));
            } else if !seen_cloud_assistant_ids.insert(ca.id.as_str()) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_cloud_assistant_duplicate",
                    Some("contributes.cloudAssistants"),
                    format!("duplicate cloudAssistant id `{}`", ca.id),
                ));
            }
            if ca.display_name.trim().is_empty() {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_cloud_assistant_invalid",
                    Some("contributes.cloudAssistants"),
                    format!(
                        "cloudAssistant `{}` requires a non-empty displayName",
                        ca.id
                    ),
                ));
            }
            if let Some(icon) = ca.icon.as_deref()
                && !is_safe_plugin_relative_path(icon)
            {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_cloud_assistant_icon_invalid",
                    Some("contributes.cloudAssistants"),
                    format!(
                        "cloudAssistant `{}` icon `{icon}` must be a safe relative path",
                        ca.id
                    ),
                ));
            }
            if let Some(help_url) = ca.auth.account_help_url.as_deref()
                && !is_valid_plugin_public_https_url(help_url)
            {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_cloud_assistant_url_invalid",
                    Some("contributes.cloudAssistants"),
                    format!(
                        "cloudAssistant `{}` accountHelpUrl must be a public https:// URL",
                        ca.id
                    ),
                ));
            }
            if let Some(home_url) = ca.auth.service_home_url.as_deref()
                && !is_valid_plugin_public_https_url(home_url)
            {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_cloud_assistant_url_invalid",
                    Some("contributes.cloudAssistants"),
                    format!(
                        "cloudAssistant `{}` serviceHomeUrl must be a public https:// URL",
                        ca.id
                    ),
                ));
            }
            if matches!(
                ca.auth.kind,
                crate::CloudAssistantAuthKind::OAuthPkce
                    | crate::CloudAssistantAuthKind::OAuthDevice
            ) && self.contributes.oauth.is_none()
            {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_cloud_assistant_oauth_missing",
                    Some("contributes.cloudAssistants"),
                    format!(
                        "cloudAssistant `{}` uses OAuth authentication but manifest does not declare `contributes.oauth`",
                        ca.id
                    ),
                ));
            }
            if ca.execution.verify_account_tool.trim().is_empty()
                || ca.execution.read_conversation_tool.trim().is_empty()
                || ca.execution.send_message_tool.trim().is_empty()
            {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_cloud_assistant_tools_missing",
                    Some("contributes.cloudAssistants"),
                    format!(
                        "cloudAssistant `{}` requires verifyAccountTool, readConversationTool, and sendMessageTool",
                        ca.id
                    ),
                ));
            }
            match ca.execution.runtime {
                PluginCloudAssistantExecutionKind::McpServer => {
                    match ca.execution.mcp_server_id.as_deref().map(str::trim) {
                        Some(sid) if !sid.is_empty() && declared_mcp_ids.contains(sid) => {}
                        _ => {
                            findings.push(PluginCheckFinding::error(
                                "plugin_manifest_cloud_assistant_mcp_missing",
                                Some("contributes.cloudAssistants"),
                                format!(
                                    "cloudAssistant `{}` with runtime=mcp_server requires mcpServerId matching contributes.mcpServers",
                                    ca.id
                                ),
                            ));
                        }
                    }
                }
                PluginCloudAssistantExecutionKind::PluginTool => {
                    for required_tool in [
                        ca.execution.verify_account_tool.as_str(),
                        ca.execution.read_conversation_tool.as_str(),
                        ca.execution.send_message_tool.as_str(),
                    ] {
                        if !required_tool.trim().is_empty()
                            && !declared_agent_tools.contains(required_tool)
                        {
                            findings.push(PluginCheckFinding::warning(
                                "plugin_manifest_cloud_assistant_tool_undeclared",
                                Some("contributes.cloudAssistants"),
                                format!(
                                    "cloudAssistant `{}` references tool `{required_tool}` not declared in contributes.agentTools",
                                    ca.id
                                ),
                            ));
                        }
                    }
                }
            }
            if ca.poll_profile.turn_poll_ms < 250 || ca.poll_profile.idle_poll_ms < 5_000 {
                findings.push(PluginCheckFinding::warning(
                    "plugin_manifest_cloud_assistant_poll_aggressive",
                    Some("contributes.cloudAssistants"),
                    format!(
                        "cloudAssistant `{}` pollProfile values will be clamped to safe minimums at runtime",
                        ca.id
                    ),
                ));
            }
        }
        for tool in &self.contributes.agent_tools {
            let valid_tool_name = !tool.name.is_empty()
                && tool.name.len() <= PLUGIN_MAX_AGENT_TOOL_NAME_CHARS
                && tool
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
            if !valid_tool_name {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_tool_name_invalid",
                    Some("contributes.agentTools"),
                    format!("agent tool name `{}` is invalid", tool.name),
                ));
            }
        }
        for path in self
            .contributes
            .skills
            .iter()
            .chain(self.contributes.prompts.iter())
            .chain(self.contributes.hooks.iter())
        {
            if !is_safe_plugin_relative_path(path) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_asset_path_invalid",
                    Some("contributes"),
                    format!("contributed path `{path}` must be a safe relative path"),
                ));
            }
        }
        if let Some(bg_entry) = self.contributes.background_entry.as_deref() {
            if !is_safe_plugin_relative_path(bg_entry) {
                findings.push(PluginCheckFinding::error(
                    "plugin_manifest_entry_path_invalid",
                    Some("contributes.backgroundEntry"),
                    format!("backgroundEntry `{bg_entry}` must be a safe relative package path"),
                ));
            } else if bg_entry.ends_with(".nshc") {
                findings.push(PluginCheckFinding::error(
                    "plugin_bytecode_forbidden",
                    Some("contributes.backgroundEntry"),
                    "raw QuickJS bytecode (.nshc) is forbidden; ship UTF-8 JS source (.js)",
                ));
            }
        }
        if !self.contributes.gateway_filters.is_empty() {
            let cap_keys = self.capabilities.canonical_keys();
            if !cap_keys.contains("gateway.filter") {
                findings.push(PluginCheckFinding::error(
                    "plugin_gateway_capability_missing",
                    Some("capabilities.gateway"),
                    "plugins declaring `contributes.gatewayFilters` must declare `capabilities.gateway: [\"filter\"]`",
                ));
            }
            let mut seen_filter_ids = BTreeSet::new();
            for filter in &self.contributes.gateway_filters {
                if !is_plugin_segment(&filter.id, 48) {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_gateway_filter_invalid",
                        Some("contributes.gatewayFilters"),
                        format!(
                            "gatewayFilter id `{}` must be lowercase kebab-case",
                            filter.id
                        ),
                    ));
                } else if !seen_filter_ids.insert(filter.id.clone()) {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_gateway_filter_duplicate",
                        Some("contributes.gatewayFilters"),
                        format!("duplicate gatewayFilter id `{}`", filter.id),
                    ));
                }
                if !is_safe_plugin_relative_path(&filter.wasm) || !filter.wasm.ends_with(".wasm") {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_gateway_filter_invalid",
                        Some("contributes.gatewayFilters"),
                        format!(
                            "gatewayFilter `{}` wasm path `{}` must be a safe relative `.wasm` path",
                            filter.id, filter.wasm
                        ),
                    ));
                }
                if filter.phases.is_empty() {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_gateway_filter_invalid",
                        Some("contributes.gatewayFilters"),
                        format!(
                            "gatewayFilter `{}` must declare at least one phase (`request` or `response`)",
                            filter.id
                        ),
                    ));
                }
                if let Some(fuel) = filter.max_fuel
                    && !(1_000..=PLUGIN_GATEWAY_WASM_MAX_FUEL).contains(&fuel)
                {
                    findings.push(PluginCheckFinding::error(
                        "plugin_manifest_gateway_filter_invalid",
                        Some("contributes.gatewayFilters"),
                        format!(
                            "gatewayFilter `{}` maxFuel ({fuel}) must be within 1000..={PLUGIN_GATEWAY_WASM_MAX_FUEL}",
                            filter.id
                        ),
                    ));
                }
            }
        }
        findings
    }

    /// Resolves the canonical JS bundle entry path for background / headless
    /// `agentTools`, `webhooks`, `schedules`, `hooks`, and `imChannels`.
    ///
    /// Prefers `contributes.backgroundEntry` when specified, falling back to the
    /// first `contributes.views` entry.
    pub fn resolve_js_tool_entry(&self) -> Option<&str> {
        self.contributes
            .background_entry
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.contributes
                    .views
                    .first()
                    .map(|v| v.entry.trim())
                    .filter(|s| !s.is_empty())
            })
    }

    pub fn validate_strict(&self) -> VibexResult<()> {
        let errors: Vec<PluginCheckFinding> = self
            .validate()
            .into_iter()
            .filter(|finding| finding.severity == PluginCheckSeverity::Error)
            .collect();
        if let Some(first) = errors.first() {
            return Err(VibexError::validation(
                first.code.clone(),
                first.message.clone(),
            ));
        }
        Ok(())
    }
}

/// Permission and contribution diff computed between an installed plugin
/// version and a candidate upgrade or reload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUpdateDelta {
    pub from_version: String,
    pub to_version: String,
    pub added_permissions: Vec<String>,
    pub removed_permissions: Vec<String>,
    pub added_mcp_servers: Vec<String>,
    pub removed_mcp_servers: Vec<String>,
    pub added_agent_tools: Vec<String>,
    pub removed_agent_tools: Vec<String>,
    pub added_skills: Vec<String>,
    pub removed_skills: Vec<String>,
    pub added_views: Vec<String>,
    pub removed_views: Vec<String>,
    pub added_themes: Vec<String>,
    pub removed_themes: Vec<String>,
    pub added_settings: Vec<String>,
    pub removed_settings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_webhooks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_webhooks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_schedules: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_schedules: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_im_channels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_im_channels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_cloud_assistants: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_cloud_assistants: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_gateway_filters: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_gateway_filters: Vec<String>,
    pub has_escalated_permissions: bool,
}

/// Computes the exact permission and capability diff between `current` and
/// `candidate`. Auto-updates must pause whenever `has_escalated_permissions`
/// is `true`.
pub fn compute_plugin_update_delta(
    current: &PluginManifest,
    candidate: &PluginManifest,
) -> PluginUpdateDelta {
    let diff_sets =
        |old: &BTreeSet<String>, new: &BTreeSet<String>| -> (Vec<String>, Vec<String>) {
            let added = new.difference(old).cloned().collect();
            let removed = old.difference(new).cloned().collect();
            (added, removed)
        };

    let old_perms = current.capabilities.canonical_keys();
    let new_perms = candidate.capabilities.canonical_keys();
    let (added_permissions, removed_permissions) = diff_sets(&old_perms, &new_perms);

    let mcp_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes
            .mcp_servers
            .iter()
            .map(|s| {
                format!(
                    "{}:{}:{}:{}",
                    s.id,
                    s.transport,
                    s.command.as_deref().unwrap_or_default(),
                    s.url.as_deref().unwrap_or_default()
                )
            })
            .collect()
    };
    let (added_mcp_servers, removed_mcp_servers) =
        diff_sets(&mcp_set(current), &mcp_set(candidate));

    let tool_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes
            .agent_tools
            .iter()
            .map(|t| t.name.clone())
            .collect()
    };
    let (added_agent_tools, removed_agent_tools) =
        diff_sets(&tool_set(current), &tool_set(candidate));

    let skill_set =
        |m: &PluginManifest| -> BTreeSet<String> { m.contributes.skills.iter().cloned().collect() };
    let (added_skills, removed_skills) = diff_sets(&skill_set(current), &skill_set(candidate));

    let view_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes.views.iter().map(|v| v.id.clone()).collect()
    };
    let (added_views, removed_views) = diff_sets(&view_set(current), &view_set(candidate));

    let theme_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes
            .themes
            .iter()
            .map(|t| t.path.clone())
            .collect()
    };
    let (added_themes, removed_themes) = diff_sets(&theme_set(current), &theme_set(candidate));

    let settings_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes
            .settings_schema
            .as_ref()
            .and_then(|schema| schema.get("properties"))
            .and_then(Value::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default()
    };
    let (added_settings, removed_settings) =
        diff_sets(&settings_set(current), &settings_set(candidate));

    let webhook_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes
            .webhooks
            .iter()
            .map(|w| w.id.clone())
            .collect()
    };
    let (added_webhooks, removed_webhooks) =
        diff_sets(&webhook_set(current), &webhook_set(candidate));

    let schedule_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes
            .schedules
            .iter()
            .map(|s| format!("{}:{}:{}", s.id, s.tool_name, s.interval_secs))
            .collect()
    };
    let (added_schedules, removed_schedules) =
        diff_sets(&schedule_set(current), &schedule_set(candidate));

    let im_channel_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes
            .im_channels
            .iter()
            .map(|c| format!("{}:{}", c.id, c.outbound_tool))
            .collect()
    };
    let (added_im_channels, removed_im_channels) =
        diff_sets(&im_channel_set(current), &im_channel_set(candidate));

    let cloud_assistant_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes
            .cloud_assistants
            .iter()
            .map(|c| {
                format!(
                    "{}:{:?}:{}",
                    c.id, c.execution.runtime, c.execution.send_message_tool
                )
            })
            .collect()
    };
    let (added_cloud_assistants, removed_cloud_assistants) = diff_sets(
        &cloud_assistant_set(current),
        &cloud_assistant_set(candidate),
    );

    let gateway_filter_set = |m: &PluginManifest| -> BTreeSet<String> {
        m.contributes
            .gateway_filters
            .iter()
            .map(|f| format!("{}:{}", f.id, f.wasm))
            .collect()
    };
    let (added_gateway_filters, removed_gateway_filters) =
        diff_sets(&gateway_filter_set(current), &gateway_filter_set(candidate));

    let added_background_entry = current.contributes.background_entry.is_none()
        && candidate.contributes.background_entry.is_some();

    let has_escalated_permissions = !added_permissions.is_empty()
        || !added_mcp_servers.is_empty()
        || !added_agent_tools.is_empty()
        || !added_webhooks.is_empty()
        || !added_schedules.is_empty()
        || !added_im_channels.is_empty()
        || !added_cloud_assistants.is_empty()
        || !added_gateway_filters.is_empty()
        || added_background_entry;

    PluginUpdateDelta {
        from_version: current.version.clone(),
        to_version: candidate.version.clone(),
        added_permissions,
        removed_permissions,
        added_mcp_servers,
        removed_mcp_servers,
        added_agent_tools,
        removed_agent_tools,
        added_skills,
        removed_skills,
        added_views,
        removed_views,
        added_themes,
        removed_themes,
        added_settings,
        removed_settings,
        added_webhooks,
        removed_webhooks,
        added_schedules,
        removed_schedules,
        added_im_channels,
        removed_im_channels,
        added_cloud_assistants,
        removed_cloud_assistants,
        added_gateway_filters,
        removed_gateway_filters,
        has_escalated_permissions,
    }
}

/// Durable record of an installed plugin owned by `DesktopRuntime`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPlugin {
    pub plugin_id: PluginId,
    pub slug: String,
    pub display_name: String,
    pub source_kind: PluginSourceKind,
    pub trust_tier: PluginTrustTier,
    pub category: PluginCategory,
    pub lifecycle_state: PluginLifecycleState,
    pub installed_version: String,
    #[serde(default)]
    pub pinned_version: Option<String>,
    #[serde(default)]
    pub auto_update_policy: PluginAutoUpdatePolicy,
    pub expose_tools_to_agents: bool,
    pub idle_keep_forever: bool,
    #[serde(default)]
    pub source_uri: Option<String>,
    #[serde(default)]
    pub created_by_session_id: Option<VibexSessionId>,
    pub active_content_sha256: String,
    pub manifest: PluginManifest,
    #[serde(default)]
    pub last_used_at_ms: Option<i64>,
    #[serde(default)]
    pub last_error_code: Option<String>,
    #[serde(default)]
    pub last_error_message: Option<String>,
    pub installed_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginVersionRecord {
    pub plugin_id: PluginId,
    pub version: String,
    pub content_sha256: String,
    pub install_dir: String,
    pub signature_verified: bool,
    pub manifest: PluginManifest,
    pub installed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPermissionGrant {
    pub plugin_id: PluginId,
    pub capability_key: String,
    pub granted: bool,
    pub granted_version: String,
    pub granted_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSettingEntry {
    pub plugin_id: PluginId,
    pub setting_key: String,
    pub value: Value,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSecretStatus {
    pub secret_ref_id: String,
    pub plugin_id: PluginId,
    pub setting_key: String,
    pub backend: String,
    pub setup_state: String,
    pub lookup_key: String,
    pub redacted_hint: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginAdvisory {
    pub advisory_id: String,
    pub plugin_id: PluginId,
    pub affected_version_range: String,
    pub severity: PluginAdvisorySeverity,
    pub reason: String,
    #[serde(default)]
    pub reference_url: Option<String>,
    pub fetched_at_ms: i64,
}

/// Enforcement level for an official marketplace blocklist rule.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginBlockAction {
    /// Hide matching plugins and publishers from marketplace discovery, detail,
    /// icons, theme try-on, update candidates, and refuse marketplace/remote
    /// installs and public marketplace publishing.
    #[default]
    HideFromMarket,
    /// Everything in [`Self::HideFromMarket`], plus immediately quarantine any
    /// already-installed matching plugin into `DisabledByAdvisory` and revoke
    /// its Layer 1 projections and pooled MCP workers.
    Quarantine,
}

/// Dimension of an official blocklist rule that matched a plugin or publisher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginBlockMatchKind {
    Plugin,
    Publisher,
    Repository,
}

/// Normalizes a publisher handle or plugin identifier segment for
/// case-insensitive blocklist matching (trims whitespace, strips optional
/// leading `@`, and lowercases).
pub fn normalize_plugin_blocklist_handle(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('@').trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

/// Extracts normalized `(owner, "owner/repo")` from a bare `owner/repo` string
/// or a GitHub / jsDelivr / raw.githubusercontent.com URL.
///
/// Used by official blocklist matching to prevent a banned GitHub user from
/// spoofing an unrelated `publisher` name in `vibex-plugin.json`.
pub fn extract_github_owner_and_repo(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Bare `owner/repo` shorthand (no URL scheme).
    if !trimmed.contains("://") {
        let mut parts = trimmed.trim_matches('/').split('/');
        let owner = normalize_plugin_blocklist_handle(parts.next()?)?;
        let repo_raw = parts.next()?.trim();
        let repo = repo_raw
            .strip_suffix(".git")
            .unwrap_or(repo_raw)
            .to_ascii_lowercase();
        if repo.is_empty() || parts.next().is_some() {
            return None;
        }
        return Some((owner.clone(), format!("{owner}/{repo}")));
    }

    let url = Url::parse(trimmed).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let segments: Vec<&str> = url
        .path_segments()
        .map(|s| s.filter(|seg| !seg.is_empty()).collect())
        .unwrap_or_default();

    let (owner_raw, repo_raw) = match host.as_str() {
        "github.com" | "www.github.com" | "raw.githubusercontent.com" => {
            if segments.len() < 2 {
                return None;
            }
            (segments[0], segments[1])
        }
        "cdn.jsdelivr.net" => {
            // `/gh/<owner>/<repo>@<ref>/...`
            if segments.len() < 3 || !segments[0].eq_ignore_ascii_case("gh") {
                return None;
            }
            let repo_without_ref = segments[2]
                .split_once('@')
                .map(|(r, _)| r)
                .unwrap_or(segments[2]);
            (segments[1], repo_without_ref)
        }
        _ => return None,
    };

    let owner = normalize_plugin_blocklist_handle(owner_raw)?;
    let repo = repo_raw
        .trim()
        .strip_suffix(".git")
        .unwrap_or(repo_raw.trim())
        .to_ascii_lowercase();
    if repo.is_empty() {
        return None;
    }
    Some((owner.clone(), format!("{owner}/{repo}")))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBlockedPluginRule {
    pub plugin_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub action: PluginBlockAction,
    #[serde(default)]
    pub blocked_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_url: Option<String>,
}

impl<'de> Deserialize<'de> for PluginBlockedPluginRule {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FullRule {
            plugin_id: String,
            #[serde(default)]
            reason: Option<String>,
            #[serde(default)]
            action: PluginBlockAction,
            #[serde(default)]
            blocked_at_ms: i64,
            #[serde(default)]
            reference_url: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Shorthand(String),
            Full(FullRule),
        }
        match Wire::deserialize(deserializer)? {
            Wire::Shorthand(plugin_id) => Ok(Self {
                plugin_id,
                reason: None,
                action: PluginBlockAction::HideFromMarket,
                blocked_at_ms: 0,
                reference_url: None,
            }),
            Wire::Full(r) => Ok(Self {
                plugin_id: r.plugin_id,
                reason: r.reason,
                action: r.action,
                blocked_at_ms: r.blocked_at_ms,
                reference_url: r.reference_url,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBlockedPublisherRule {
    pub publisher: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub action: PluginBlockAction,
    #[serde(default)]
    pub blocked_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_url: Option<String>,
}

impl<'de> Deserialize<'de> for PluginBlockedPublisherRule {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FullRule {
            publisher: String,
            #[serde(default)]
            reason: Option<String>,
            #[serde(default)]
            action: PluginBlockAction,
            #[serde(default)]
            blocked_at_ms: i64,
            #[serde(default)]
            reference_url: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Shorthand(String),
            Full(FullRule),
        }
        match Wire::deserialize(deserializer)? {
            Wire::Shorthand(publisher) => Ok(Self {
                publisher,
                reason: None,
                action: PluginBlockAction::HideFromMarket,
                blocked_at_ms: 0,
                reference_url: None,
            }),
            Wire::Full(r) => Ok(Self {
                publisher: r.publisher,
                reason: r.reason,
                action: r.action,
                blocked_at_ms: r.blocked_at_ms,
                reference_url: r.reference_url,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBlockedRepositoryRule {
    pub repository: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub action: PluginBlockAction,
    #[serde(default)]
    pub blocked_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_url: Option<String>,
}

impl<'de> Deserialize<'de> for PluginBlockedRepositoryRule {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FullRule {
            repository: String,
            #[serde(default)]
            reason: Option<String>,
            #[serde(default)]
            action: PluginBlockAction,
            #[serde(default)]
            blocked_at_ms: i64,
            #[serde(default)]
            reference_url: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Shorthand(String),
            Full(FullRule),
        }
        match Wire::deserialize(deserializer)? {
            Wire::Shorthand(repository) => Ok(Self {
                repository,
                reason: None,
                action: PluginBlockAction::HideFromMarket,
                blocked_at_ms: 0,
                reference_url: None,
            }),
            Wire::Full(r) => Ok(Self {
                repository: r.repository,
                reason: r.reason,
                action: r.action,
                blocked_at_ms: r.blocked_at_ms,
                reference_url: r.reference_url,
            }),
        }
    }
}

/// Official marketplace blocklist rules controlling plugin and publisher
/// visibility across Discover, Detail, Install, Update, and Public Publish.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBlocklist {
    #[serde(default, alias = "plugins")]
    pub blocked_plugins: Vec<PluginBlockedPluginRule>,
    #[serde(default, alias = "publishers")]
    pub blocked_publishers: Vec<PluginBlockedPublisherRule>,
    #[serde(default, alias = "repositories")]
    pub blocked_repositories: Vec<PluginBlockedRepositoryRule>,
}

/// Ed25519-signed standalone official blocklist document (`blocklist.v1.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBlocklistDocument {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<String>,
    #[serde(default)]
    pub generated_at_ms: i64,
    #[serde(flatten)]
    pub blocklist: PluginBlocklist,
}

/// All known identities of a candidate plugin evaluated against a
/// [`PluginBlocklist`].
#[derive(Debug, Clone, Copy)]
pub struct PluginBlockTarget<'a> {
    pub plugin_id: &'a str,
    pub publisher: Option<&'a str>,
    pub manifest_publisher: Option<&'a str>,
    pub repository_urls: &'a [&'a str],
}

/// Result returned when a plugin, publisher, or repository hits an official
/// marketplace blocklist rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginBlockMatch {
    pub kind: PluginBlockMatchKind,
    pub matched_value: String,
    pub action: PluginBlockAction,
    pub reason: String,
    pub reference_url: Option<String>,
}

impl PluginBlockMatch {
    pub fn to_error(&self, plugin_id: &str) -> VibexError {
        let scope = match self.kind {
            PluginBlockMatchKind::Plugin => format!("plugin `{}`", self.matched_value),
            PluginBlockMatchKind::Publisher => format!("publisher `{}`", self.matched_value),
            PluginBlockMatchKind::Repository => format!("repository `{}`", self.matched_value),
        };
        VibexError::permission(
            "plugin_blocked_by_blocklist",
            format!(
                "plugin `{plugin_id}` is blocked by the official Vibex marketplace blocklist ({scope}): {}",
                self.reason
            ),
        )
    }
}

impl PluginBlocklist {
    pub fn is_empty(&self) -> bool {
        self.blocked_plugins.is_empty()
            && self.blocked_publishers.is_empty()
            && self.blocked_repositories.is_empty()
    }

    /// Merges `other` into `self`, deduplicating normalized targets while
    /// keeping the strongest enforcement action (`Quarantine` > `HideFromMarket`).
    pub fn merge(&mut self, other: &PluginBlocklist) {
        for rule in &other.blocked_plugins {
            let Some(key) = normalize_plugin_blocklist_handle(&rule.plugin_id) else {
                continue;
            };
            if let Some(existing) = self.blocked_plugins.iter_mut().find(|r| {
                normalize_plugin_blocklist_handle(&r.plugin_id).as_deref() == Some(key.as_str())
            }) {
                if rule.action > existing.action {
                    existing.action = rule.action;
                }
                if existing.reason.is_none() && rule.reason.is_some() {
                    existing.reason = rule.reason.clone();
                }
                if existing.reference_url.is_none() && rule.reference_url.is_some() {
                    existing.reference_url = rule.reference_url.clone();
                }
            } else {
                self.blocked_plugins.push(rule.clone());
            }
        }

        for rule in &other.blocked_publishers {
            let Some(key) = normalize_plugin_blocklist_handle(&rule.publisher) else {
                continue;
            };
            if let Some(existing) = self.blocked_publishers.iter_mut().find(|r| {
                normalize_plugin_blocklist_handle(&r.publisher).as_deref() == Some(key.as_str())
            }) {
                if rule.action > existing.action {
                    existing.action = rule.action;
                }
                if existing.reason.is_none() && rule.reason.is_some() {
                    existing.reason = rule.reason.clone();
                }
                if existing.reference_url.is_none() && rule.reference_url.is_some() {
                    existing.reference_url = rule.reference_url.clone();
                }
            } else {
                self.blocked_publishers.push(rule.clone());
            }
        }

        for rule in &other.blocked_repositories {
            let Some((_, key)) = extract_github_owner_and_repo(&rule.repository) else {
                continue;
            };
            if let Some(existing) = self.blocked_repositories.iter_mut().find(|r| {
                extract_github_owner_and_repo(&r.repository)
                    .map(|(_, repo)| repo)
                    .as_deref()
                    == Some(key.as_str())
            }) {
                if rule.action > existing.action {
                    existing.action = rule.action;
                }
                if existing.reason.is_none() && rule.reason.is_some() {
                    existing.reason = rule.reason.clone();
                }
                if existing.reference_url.is_none() && rule.reference_url.is_some() {
                    existing.reference_url = rule.reference_url.clone();
                }
            } else {
                self.blocked_repositories.push(rule.clone());
            }
        }
    }

    /// Evaluates `target` against all plugin, publisher, and repository rules,
    /// returning the highest-severity match (`Quarantine` beats `HideFromMarket`).
    pub fn match_target(&self, target: &PluginBlockTarget<'_>) -> Option<PluginBlockMatch> {
        if self.is_empty() {
            return None;
        }
        let target_id = target.plugin_id.trim().to_ascii_lowercase();

        let mut candidate_publishers: BTreeSet<String> = BTreeSet::new();
        if let Some(pub_name) = target.publisher.and_then(normalize_plugin_blocklist_handle) {
            candidate_publishers.insert(pub_name);
        }
        if let Some(pub_name) = target
            .manifest_publisher
            .and_then(normalize_plugin_blocklist_handle)
        {
            candidate_publishers.insert(pub_name);
        }
        if let Some((id_pub, _)) = target_id.split_once('.')
            && let Some(norm) = normalize_plugin_blocklist_handle(id_pub)
        {
            candidate_publishers.insert(norm);
        }

        let mut candidate_repos: BTreeSet<String> = BTreeSet::new();
        for &raw_url in target.repository_urls {
            if let Some((owner, owner_repo)) = extract_github_owner_and_repo(raw_url) {
                candidate_publishers.insert(owner);
                candidate_repos.insert(owner_repo);
            }
        }

        let mut best: Option<PluginBlockMatch> = None;
        let mut consider = |candidate: PluginBlockMatch| {
            let replace = match &best {
                None => true,
                Some(current) => candidate.action > current.action,
            };
            if replace {
                best = Some(candidate);
            }
        };

        for rule in &self.blocked_plugins {
            let Some(pattern) = normalize_plugin_blocklist_handle(&rule.plugin_id) else {
                continue;
            };
            let matched = if let Some(prefix) = pattern.strip_suffix(".*") {
                target_id
                    .split_once('.')
                    .is_some_and(|(pub_part, _)| pub_part == prefix)
            } else {
                !target_id.is_empty() && target_id == pattern
            };
            if matched {
                consider(PluginBlockMatch {
                    kind: PluginBlockMatchKind::Plugin,
                    matched_value: pattern,
                    action: rule.action,
                    reason: rule
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("blocked by official marketplace policy")
                        .to_owned(),
                    reference_url: rule.reference_url.clone(),
                });
            }
        }

        for rule in &self.blocked_publishers {
            let Some(blocked_pub) = normalize_plugin_blocklist_handle(&rule.publisher) else {
                continue;
            };
            if candidate_publishers.contains(&blocked_pub) {
                consider(PluginBlockMatch {
                    kind: PluginBlockMatchKind::Publisher,
                    matched_value: blocked_pub,
                    action: rule.action,
                    reason: rule
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("publisher blocked by official marketplace policy")
                        .to_owned(),
                    reference_url: rule.reference_url.clone(),
                });
            }
        }

        for rule in &self.blocked_repositories {
            let Some((_, blocked_repo)) = extract_github_owner_and_repo(&rule.repository) else {
                continue;
            };
            if candidate_repos.contains(&blocked_repo) {
                consider(PluginBlockMatch {
                    kind: PluginBlockMatchKind::Repository,
                    matched_value: blocked_repo,
                    action: rule.action,
                    reason: rule
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("repository blocked by official marketplace policy")
                        .to_owned(),
                    reference_url: rule.reference_url.clone(),
                });
            }
        }

        best
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginActionLedgerEntry {
    pub idempotency_key: String,
    pub plugin_id: PluginId,
    pub action_kind: PluginActionKind,
    pub status: PluginActionStatus,
    #[serde(default)]
    pub error_code: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPublishedDraft {
    pub draft_id: String,
    pub slug: String,
    pub source_dir: String,
    pub version: String,
    pub visibility: PluginVisibility,
    pub release_notes: String,
    pub last_check: Value,
    pub updated_at_ms: i64,
}

// ---------------------------------------------------------------------------
// Backend & Remote v2 Request / Response Contracts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstalledListResponse {
    pub plugins: Vec<InstalledPlugin>,
    pub advisories: Vec<PluginAdvisory>,
    pub idle_plugin_ids: Vec<PluginId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDetailRequest {
    pub plugin_id: PluginId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDetailResponse {
    pub plugin: InstalledPlugin,
    pub versions: Vec<PluginVersionRecord>,
    pub permissions: Vec<PluginPermissionGrant>,
    pub settings: Vec<PluginSettingEntry>,
    pub secrets: Vec<PluginSecretStatus>,
    pub advisories: Vec<PluginAdvisory>,
    #[serde(default)]
    pub readme_markdown: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub readme_locales: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<PluginResolvedScreenshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_status: Option<PluginOAuthStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSetEnabledRequest {
    pub plugin_id: PluginId,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSettingsUpdateRequest {
    pub plugin_id: PluginId,
    pub values: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSecretSetRequest {
    pub plugin_id: PluginId,
    pub setting_key: String,
    #[serde(default)]
    pub plaintext_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPermissionsUpdateRequest {
    pub plugin_id: PluginId,
    pub grants: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginAutoUpdateRequest {
    pub plugin_id: PluginId,
    pub policy: PluginAutoUpdatePolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginToolsExposedRequest {
    pub plugin_id: PluginId,
    pub expose_to_agents: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBatchIdsRequest {
    pub plugin_ids: Vec<PluginId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBatchResult {
    pub succeeded: Vec<PluginId>,
    pub failed: BTreeMap<String, String>,
}

/// Compact preview color swatch (`#RRGGBB` hex colors) extracted from a theme
/// plugin's declared palette JSON for dark and light modes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginThemeSwatch {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dark: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub light: Vec<String>,
}

impl PluginThemeSwatch {
    pub fn is_empty(&self) -> bool {
        self.dark.is_empty() && self.light.is_empty()
    }
}

fn parse_swatch_hex_rgb(raw: &str) -> Option<(u8, u8, u8, String)> {
    let trimmed = raw.trim();
    // Skip alpha-slash notations like `#f3e5c3 / 14%` used for translucent borders.
    if trimmed.contains('/') {
        return None;
    }
    let hex = trimmed.strip_prefix('#')?;
    let (r, g, b) = match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            (r, g, b)
        }
        6 | 8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            (r, g, b)
        }
        _ => return None,
    };
    Some((r, g, b, format!("#{r:02x}{g:02x}{b:02x}")))
}

fn swatch_color_distance_sq(a: (u8, u8, u8), b: (u8, u8, u8)) -> i32 {
    let dr = i32::from(a.0) - i32::from(b.0);
    let dg = i32::from(a.1) - i32::from(b.1);
    let db = i32::from(a.2) - i32::from(b.2);
    dr * dr + dg * dg + db * db
}

fn extract_variant_swatch(semantic: &serde_json::Map<String, Value>) -> Vec<String> {
    let mut picked_rgb: Vec<(u8, u8, u8)> = Vec::with_capacity(5);
    let mut picked_hex: Vec<String> = Vec::with_capacity(5);

    let mut push_first = |keys: &[&str], min_dist_sq: i32| {
        for key in keys {
            let Some(val) = semantic.get(*key).and_then(Value::as_str) else {
                continue;
            };
            let Some((r, g, b, hex)) = parse_swatch_hex_rgb(val) else {
                continue;
            };
            if picked_rgb
                .iter()
                .all(|prev| swatch_color_distance_sq(*prev, (r, g, b)) >= min_dist_sq)
            {
                picked_rgb.push((r, g, b));
                picked_hex.push(hex);
                return;
            }
        }
    };

    // 1. Canvas background, 2. Elevated surface, 3. Primary brand accent
    push_first(&["background", "sidebar"], 0);
    push_first(&["secondary", "card", "sidebar", "muted", "accent"], 64);
    push_first(&["primary", "sidebar-primary"], 64);

    // 4-5. Up to two perceptually distinct supporting accents (charts / ring / warning)
    for key in ["chart-1", "chart-2", "chart-3", "ring", "warning", "accent"] {
        if picked_hex.len() >= 5 {
            break;
        }
        let Some(val) = semantic.get(key).and_then(Value::as_str) else {
            continue;
        };
        let Some((r, g, b, hex)) = parse_swatch_hex_rgb(val) else {
            continue;
        };
        if picked_rgb
            .iter()
            .all(|prev| swatch_color_distance_sq(*prev, (r, g, b)) >= 2500)
        {
            picked_rgb.push((r, g, b));
            picked_hex.push(hex);
        }
    }

    picked_hex
}

/// Extracts compact dark/light preview swatches from a `vibex-theme-file.v1`
/// JSON document (`themes[].mode` + `themes[].semanticColors`).
pub fn extract_plugin_theme_swatch(theme_json: &Value) -> Option<PluginThemeSwatch> {
    let themes = theme_json.get("themes")?.as_array()?;
    let mut swatch = PluginThemeSwatch::default();
    for entry in themes {
        let Some(semantic) = entry.get("semanticColors").and_then(Value::as_object) else {
            continue;
        };
        let mode = entry
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let colors = extract_variant_swatch(semantic);
        if colors.len() < 2 {
            continue;
        }
        if mode == "light" {
            if swatch.light.is_empty() {
                swatch.light = colors;
            }
        } else if swatch.dark.is_empty() {
            swatch.dark = colors;
        }
    }
    if swatch.is_empty() {
        None
    } else {
        Some(swatch)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMarketEntry {
    pub plugin_id: PluginId,
    pub slug: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub name_locales: BTreeMap<String, String>,
    pub publisher: String,
    pub trust_tier: PluginTrustTier,
    pub category: PluginCategory,
    pub description: String,
    #[serde(default)]
    pub description_locales: BTreeMap<String, String>,
    pub latest_version: String,
    pub compatible_version: Option<String>,
    pub min_vibex_version: String,
    #[serde(default)]
    pub repository_url: Option<String>,
    #[serde(default)]
    pub homepage_url: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    pub stars: u64,
    pub downloads: u64,
    pub has_native_ui: bool,
    pub has_themes: bool,
    pub has_mcp_servers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_swatch: Option<PluginThemeSwatch>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMarketVersionInfo {
    pub version: String,
    pub min_vibex_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nsh_runtime_version: Option<String>,
    pub download_url: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub published_at_ms: i64,
    pub compatible: bool,
    pub withdrawn: bool,
    #[serde(default)]
    pub release_notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMarketDetailRequest {
    pub plugin_id: PluginId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMarketDetail {
    pub entry: PluginMarketEntry,
    pub manifest: PluginManifest,
    pub versions: Vec<PluginMarketVersionInfo>,
    pub advisories: Vec<PluginAdvisory>,
    #[serde(default)]
    pub readme_markdown: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub readme_locales: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<PluginResolvedScreenshot>,
}

/// Authoritative sort order for marketplace catalog discovery results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginMarketSortOrder {
    #[default]
    Popular,
    RecentlyUpdated,
    Newest,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMarketSearchRequest {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub category: Option<PluginCategory>,
    #[serde(default)]
    pub trust_tier: Option<PluginTrustTier>,
    /// Optional multi-tier trust filter (e.g. `[Official, Verified]`).
    /// When non-empty, entries match if their `trust_tier` is in `trust_tiers`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trust_tiers: Vec<PluginTrustTier>,
    #[serde(default)]
    pub publisher: Option<String>,
    /// Server-side sort order applied across all matching entries before
    /// pagination slicing.
    #[serde(default)]
    pub sort: PluginMarketSortOrder,
    #[serde(default)]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub cursor: Option<String>,
    /// When true, bypasses the in-memory marketplace catalog cache and forces
    /// a fresh signed catalog fetch from configured endpoints.
    #[serde(default)]
    pub force_refresh: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMarketSearchResponse {
    pub entries: Vec<PluginMarketEntry>,
    pub total_matches: usize,
    pub has_more: bool,
    #[serde(default)]
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub catalog_generated_at_ms: Option<i64>,
    pub catalog_stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallInspectRequest {
    pub plugin_id: Option<PluginId>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub source_uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallPlan {
    pub manifest: PluginManifest,
    pub source_kind: PluginSourceKind,
    pub trust_tier: PluginTrustTier,
    pub requested_permissions: Vec<String>,
    #[serde(default)]
    pub update_delta: Option<PluginUpdateDelta>,
    pub advisories: Vec<PluginAdvisory>,
    pub compatible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallRequest {
    pub plugin_id: Option<PluginId>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub source_uri: Option<String>,
    #[serde(default)]
    pub approved_permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUpdateCandidate {
    pub plugin_id: PluginId,
    pub current_version: String,
    pub target_version: String,
    pub market_latest_version: String,
    pub delta: PluginUpdateDelta,
    pub auto_eligible: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUpdateCheckResponse {
    pub candidates: Vec<PluginUpdateCandidate>,
    pub blocked_by_advisory: Vec<PluginAdvisory>,
    pub checked_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUpdateRequest {
    pub plugin_id: PluginId,
    #[serde(default)]
    pub target_version: Option<String>,
    pub approved_new_permissions: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSwitchVersionRequest {
    pub plugin_id: PluginId,
    pub target_version: String,
    pub approved_new_permissions: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPinVersionRequest {
    pub plugin_id: PluginId,
    /// `Some(version)` pins; `None` resumes following compatible updates.
    #[serde(default)]
    pub pinned_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUninstallRequest {
    pub plugin_id: PluginId,
    #[serde(default)]
    pub purge_settings: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginLocalCheckRequest {
    pub directory: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCheckReport {
    pub valid: bool,
    #[serde(default)]
    pub manifest: Option<PluginManifest>,
    pub file_count: usize,
    pub total_bytes: u64,
    pub findings: Vec<PluginCheckFinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginLocalAttachRequest {
    pub directory: String,
    #[serde(default)]
    pub created_by_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub approved_permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginThemePreviewRequest {
    pub plugin_id: PluginId,
    #[serde(default)]
    pub version: Option<String>,
    pub theme_slug: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginThemePreviewPayload {
    pub plugin_id: PluginId,
    pub theme_id: String,
    pub theme_json: String,
    /// Local directory containing resolved Theme Pack v2 visual assets
    /// (wallpapers, SVG icon overrides, decorations) staged for live try-on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_dir: Option<String>,
    /// Theme Pack v2 contribution metadata paired with `theme_json` so live
    /// try-on renders wallpapers, decorations, effects, and icon overrides
    /// before installation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contribution: Option<PluginThemeContribution>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPublisherAccount {
    pub provider: String,
    pub handle: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    pub connected_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPublisherDeviceAuthChallenge {
    pub device_code_id: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval_secs: u64,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPublisherDeviceAuthPollRequest {
    pub device_code_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPublisherDeviceAuthStatus {
    pub state: PluginPublisherDeviceAuthState,
    #[serde(default)]
    pub account: Option<PluginPublisherAccount>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedPluginSummary {
    pub plugin_id: PluginId,
    pub slug: String,
    pub name: String,
    pub category: PluginCategory,
    pub visibility: PluginVisibility,
    pub latest_version: String,
    pub repository_url: String,
    pub stars: u64,
    pub downloads: u64,
    pub indexed: bool,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedPluginVersion {
    pub plugin_id: PluginId,
    pub version: String,
    pub visibility: PluginVisibility,
    pub repository_url: String,
    pub release_url: String,
    #[serde(default)]
    pub registry_pr_url: Option<String>,
    pub sha256: String,
    pub published_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedPluginsResponse {
    #[serde(default)]
    pub account: Option<PluginPublisherAccount>,
    pub plugins: Vec<PublishedPluginSummary>,
    pub drafts: Vec<PluginPublishedDraft>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPublishRequest {
    pub source_dir: String,
    pub visibility: PluginVisibility,
    pub release_notes: String,
    #[serde(default)]
    pub submit_registry_pr: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginVisibilityRequest {
    pub plugin_id: PluginId,
    pub visibility: PluginVisibility,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginWithdrawVersionRequest {
    pub plugin_id: PluginId,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiBundleRequest {
    pub plugin_id: PluginId,
    pub version: String,
    pub entry: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiBundleBytes {
    pub plugin_id: PluginId,
    pub version: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

// ---------------------------------------------------------------------------
/// Maximum raw byte size of a `.vbxpkg` archive uploaded over Remote v2 (16 MiB).
pub const PLUGIN_ARCHIVE_UPLOAD_MAX_BYTES: usize = 16 * 1024 * 1024;

/// Starter template kinds offered in the `Create with AI` starter dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginStarterTemplate {
    #[serde(alias = "native-ui")]
    NativeUi,
    Theme,
    #[serde(alias = "connectors")]
    Connector,
    #[serde(alias = "cloud-assistant")]
    CloudAssistant,
    #[serde(alias = "mcp-bundle")]
    McpBundle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginScaffoldRequest {
    pub template: PluginStarterTemplate,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub publisher: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub target_parent_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginScaffoldResult {
    pub directory: String,
    pub plugin_id: PluginId,
    pub manifest: PluginManifest,
    pub check_report: PluginCheckReport,
    pub starter_prompt: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallArchiveBytesRequest {
    pub file_name: String,
    pub archive_base64: String,
    #[serde(default)]
    pub approved_permissions: Vec<String>,
}

impl std::fmt::Debug for PluginInstallArchiveBytesRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PluginInstallArchiveBytesRequest")
            .field("file_name", &self.file_name)
            .field("archive_base64_len", &self.archive_base64.len())
            .field("approved_permissions", &self.approved_permissions)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEnabledThemePayload {
    pub plugin_id: PluginId,
    pub plugin_slug: String,
    pub version: String,
    pub theme_json: String,
    pub contribution: PluginThemeContribution,
}

/// Public OAuth parameters resolved by the authority so a remote client can
/// drive browser sign-in locally without ever receiving the host `client_secret`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginOAuthConnectParams {
    pub plugin_id: PluginId,
    pub client_id: String,
    pub oauth: PluginOAuthContribution,
}

/// Callback parameters sent back to the authority so it performs the token
/// exchange with its keychain-stored `client_secret` and persists tokens locally.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginOAuthCodeExchangeRequest {
    pub plugin_id: PluginId,
    pub code: String,
    pub redirect_uri: String,
    #[serde(default)]
    pub pkce_verifier: Option<String>,
}

impl std::fmt::Debug for PluginOAuthCodeExchangeRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PluginOAuthCodeExchangeRequest")
            .field("plugin_id", &self.plugin_id)
            .field("code", &"<redacted>")
            .field("redirect_uri", &self.redirect_uri)
            .field(
                "pkce_verifier",
                &self.pkce_verifier.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

// Remote v2 Plugin RPC Envelope
// ---------------------------------------------------------------------------

/// Matches `host` against an exact hostname or a safe leading-wildcard pattern
/// (`*.example.com`).
///
/// Security guards:
/// - Bare `*`, mid-label wildcards (`api.*.com`), and TLD-only wildcards such
///   as `*.com` (suffix without `.`) are rejected.
/// - `*.example.com` matches `api.example.com` and `a.b.example.com`, but never
///   bare `example.com` or suffix-spoofed `evilexample.com`.
pub fn plugin_http_host_matches_pattern(pattern: &str, host: &str) -> bool {
    let pat = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    let target = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if pat.is_empty() || target.is_empty() {
        return false;
    }
    if let Some(suffix) = pat.strip_prefix("*.") {
        if suffix.is_empty() || !suffix.contains('.') || suffix.contains('*') {
            return false;
        }
        return target.len() > suffix.len() + 1
            && target.ends_with(suffix)
            && target.as_bytes()[target.len() - suffix.len() - 1] == b'.';
    }
    if pat.contains('*') {
        return false;
    }
    pat == target
}

/// Host-proxied, secret-injected HTTP request invoked by a sandboxed plugin
/// when driving a remote authority.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginProxyHttpRequest {
    pub plugin_id: PluginId,
    pub url: String,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub body: Option<serde_json::Value>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

/// Structured HTTP response returned by [`PluginProxyHttpRequest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginProxyHttpResponse {
    pub status: u16,
    pub ok: bool,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    #[serde(default)]
    pub json: Option<serde_json::Value>,
}

/// Read one persisted key from a plugin's authority-side KV store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginKvGetRequest {
    pub plugin_id: PluginId,
    pub key: String,
}

/// Persist one JSON value in a plugin's authority-side KV store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginKvSetRequest {
    pub plugin_id: PluginId,
    pub key: String,
    pub value: serde_json::Value,
}

/// Delete one key from a plugin's authority-side KV store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginKvDeleteRequest {
    pub plugin_id: PluginId,
    pub key: String,
}

/// List persisted keys in a plugin's authority-side KV store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginKvListRequest {
    pub plugin_id: PluginId,
    #[serde(default)]
    pub prefix: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginKvListResponse {
    pub keys: Vec<String>,
}

/// One installed plugin whose lifecycle state changed during startup
/// compatibility reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCompatibilityTransition {
    pub plugin_id: PluginId,
    pub installed_version: String,
    pub previous_state: PluginLifecycleState,
    pub next_state: PluginLifecycleState,
    pub error_code: Option<String>,
    pub message: Option<String>,
}

/// Summary returned by startup compatibility reconciliation across all
/// installed plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCompatibilityReconcileReport {
    pub checked_count: usize,
    pub marked_incompatible: Vec<PluginCompatibilityTransition>,
    pub recovered_compatible: Vec<PluginCompatibilityTransition>,
}

/// Execution isolation mode applied to plugin-contributed `stdio` MCP servers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginStdioSandboxMode {
    /// Automatically apply OS-level sandbox (`sandbox-exec` on macOS, `bwrap`
    /// on Linux) when available, always scrubbing sensitive host env vars.
    #[default]
    Auto,
    /// Require OS-level sandbox; fail closed if the host lacks a supported backend.
    Required,
    /// Scrub sensitive host env vars only (for explicitly trusted plugins).
    EnvScrubOnly,
}

/// Device-code OAuth 2.0 challenge returned when a connector plugin uses
/// `grantFlow: "device_code"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginOAuthDeviceAuthStart {
    pub plugin_id: PluginId,
    pub device_code_id: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_uri_complete: Option<String>,
    pub interval_secs: u64,
    pub expires_at_ms: i64,
}

/// Inbound HTTP webhook request routed to a plugin's declared
/// `contributes.webhooks` endpoint (`POST /webhooks/plugins/<slug>/<hook_id>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginWebhookIngestRequest {
    pub plugin_slug: String,
    pub hook_id: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// Structured outcome returned after verifying and dispatching an inbound
/// plugin webhook delivery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginWebhookIngestResponse {
    pub accepted: bool,
    pub duplicate: bool,
    pub plugin_id: PluginId,
    pub hook_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler_result: Option<Value>,
}

/// Authority-executed MCP `tools/call` invocation scoped strictly to one of a
/// plugin's own declared `contributes.mcpServers` entries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCallOwnMcpToolRequest {
    pub plugin_id: PluginId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    pub tool_name: String,
    #[serde(default)]
    pub arguments: Value,
}

/// Typed Remote v2 plugin operations routed over `RemoteAgentRequest::PluginRpc`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RemotePluginAction {
    ListInstalled,
    GetDetail {
        request: PluginDetailRequest,
    },
    SetEnabled {
        request: PluginSetEnabledRequest,
        idempotency_key: Option<String>,
    },
    SetSettings {
        request: PluginSettingsUpdateRequest,
        idempotency_key: Option<String>,
    },
    SetSecret {
        request: PluginSecretSetRequest,
        idempotency_key: Option<String>,
    },
    SetPermissions {
        request: PluginPermissionsUpdateRequest,
        idempotency_key: Option<String>,
    },
    SetAutoUpdate {
        request: PluginAutoUpdateRequest,
        idempotency_key: Option<String>,
    },
    SetToolsExposed {
        request: PluginToolsExposedRequest,
        idempotency_key: Option<String>,
    },
    MarkKept {
        request: PluginBatchIdsRequest,
        idempotency_key: Option<String>,
    },
    BatchDisable {
        request: PluginBatchIdsRequest,
        idempotency_key: Option<String>,
    },
    BatchUninstall {
        request: PluginBatchIdsRequest,
        idempotency_key: Option<String>,
    },
    SearchMarket {
        request: PluginMarketSearchRequest,
    },
    GetMarketDetail {
        request: PluginMarketDetailRequest,
    },
    GetMarketIcon {
        plugin_id: PluginId,
    },
    InspectInstall {
        request: PluginInstallInspectRequest,
    },
    Install {
        request: PluginInstallRequest,
        idempotency_key: Option<String>,
    },
    CheckUpdates,
    Update {
        request: PluginUpdateRequest,
        idempotency_key: Option<String>,
    },
    SwitchVersion {
        request: PluginSwitchVersionRequest,
        idempotency_key: Option<String>,
    },
    PinVersion {
        request: PluginPinVersionRequest,
        idempotency_key: Option<String>,
    },
    Uninstall {
        request: PluginUninstallRequest,
        idempotency_key: Option<String>,
    },
    CheckLocal {
        request: PluginLocalCheckRequest,
    },
    AttachLocal {
        request: PluginLocalAttachRequest,
        idempotency_key: Option<String>,
    },
    PreviewTheme {
        request: PluginThemePreviewRequest,
    },
    GetPublisherAccount,
    StartPublisherDeviceAuth,
    PollPublisherDeviceAuth {
        request: PluginPublisherDeviceAuthPollRequest,
    },
    SignOutPublisher {
        idempotency_key: Option<String>,
    },
    ListMyPublished,
    Publish {
        request: PluginPublishRequest,
        idempotency_key: Option<String>,
    },
    SetPublishedVisibility {
        request: PluginVisibilityRequest,
        idempotency_key: Option<String>,
    },
    WithdrawPublishedVersion {
        request: PluginWithdrawVersionRequest,
        idempotency_key: Option<String>,
    },
    FetchUiBundle {
        request: PluginUiBundleRequest,
    },
    ScaffoldPlugin {
        request: PluginScaffoldRequest,
        idempotency_key: Option<String>,
    },
    InstallArchiveBytes {
        request: PluginInstallArchiveBytesRequest,
        idempotency_key: Option<String>,
    },
    ListEnabledThemes,
    GetOAuthStatus {
        plugin_id: PluginId,
    },
    PrepareOAuthConnect {
        plugin_id: PluginId,
    },
    ExchangeOAuthCode {
        request: PluginOAuthCodeExchangeRequest,
        idempotency_key: Option<String>,
    },
    ConnectOAuthClientCredentials {
        plugin_id: PluginId,
        idempotency_key: Option<String>,
    },
    StartOAuthDeviceFlow {
        plugin_id: PluginId,
    },
    PollOAuthDeviceFlow {
        device_code_id: String,
    },
    ClearOAuthTokens {
        plugin_id: PluginId,
        idempotency_key: Option<String>,
    },
    ProxyHttpRequest {
        request: PluginProxyHttpRequest,
    },
    KvGet {
        request: PluginKvGetRequest,
    },
    KvSet {
        request: PluginKvSetRequest,
    },
    KvDelete {
        request: PluginKvDeleteRequest,
    },
    KvList {
        request: PluginKvListRequest,
    },
    TouchLastUsed {
        plugin_id: PluginId,
    },
    CallOwnMcpTool {
        request: PluginCallOwnMcpToolRequest,
    },
}

impl RemotePluginAction {
    pub const fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::ListInstalled
                | Self::GetDetail { .. }
                | Self::SearchMarket { .. }
                | Self::GetMarketDetail { .. }
                | Self::GetMarketIcon { .. }
                | Self::InspectInstall { .. }
                | Self::PreviewTheme { .. }
                | Self::GetPublisherAccount
                | Self::ListMyPublished
                | Self::FetchUiBundle { .. }
                | Self::ListEnabledThemes
                | Self::GetOAuthStatus { .. }
                | Self::PrepareOAuthConnect { .. }
                | Self::KvGet { .. }
                | Self::KvList { .. }
        )
    }

    pub const fn is_mutation(&self) -> bool {
        !self.is_read_only()
    }
}

/// Wire-safe invalidation payload broadcast on the `provider` domain channel
/// (and emitted on `DesktopEvent`) whenever authoritative plugin state changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemotePluginChangedEvent {
    /// Installed catalog, lifecycle state, permissions, advisories, or active
    /// version changed; shells should re-sync plugin slots and management state.
    CatalogChanged,
    /// Settings or keychain secret values changed for `plugin_id`; live mounted
    /// views should receive a `settings.changed` host event.
    SettingsChanged {
        #[serde(rename = "pluginId")]
        plugin_id: PluginId,
    },
}

/// Authenticated Remote v2 plugin RPC payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePluginRpcRequest {
    pub auth: crate::RemoteAuthProof,
    pub request: RemotePluginAction,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_manifest() -> PluginManifest {
        PluginManifest {
            schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            api_version: Some("1".to_owned()),
            id: PluginId::parse("acme.api-workbench").unwrap(),
            slug: "api-workbench".to_owned(),
            name: "API Workbench".to_owned(),
            name_locales: BTreeMap::new(),
            version: "1.0.0".to_owned(),
            min_vibex_version: "0.2.0".to_owned(),
            nsh_runtime_version: None,
            publisher: "acme".to_owned(),
            license: "MIT".to_owned(),
            description: "Native HTTP and GraphQL inspector".to_owned(),
            description_locales: BTreeMap::new(),
            readme_locales: BTreeMap::new(),
            screenshots: Vec::new(),
            category: PluginCategory::NativeUi,
            tags: vec!["http".to_owned()],
            icon: Some("assets/icon.svg".to_owned()),
            icon_light: None,
            icon_dark: None,
            homepage: Some("https://example.org/api-workbench".to_owned()),
            repository: Some("https://github.com/acme/vibex-plugin-api-workbench".to_owned()),
            contributes: PluginContributes {
                views: vec![PluginViewContribution {
                    id: "inspector".to_owned(),
                    title: "API Workbench".to_owned(),
                    slot: PluginSlotKind::RightRail,
                    entry: "ui/bundle.js".to_owned(),
                    icon: None,
                    icon_light: None,
                    icon_dark: None,
                    supports_compact_mobile: true,
                }],
                settings_schema: Some(json!({
                    "type": "object",
                    "properties": {
                        "timeoutMs": { "type": "integer" }
                    }
                })),
                ..Default::default()
            },
            capabilities: PluginCapabilities {
                workspace: vec!["read".to_owned()],
                storage: true,
                ..Default::default()
            },
        }
    }

    #[test]
    fn plugin_id_validates_format_and_disallows_double_hyphens() {
        let id = PluginId::parse("acme.api-workbench").expect("valid plugin id");
        assert_eq!(id.publisher(), "acme");
        assert_eq!(id.slug(), "api-workbench");

        assert!(PluginId::parse("no-dot").is_err());
        assert!(PluginId::parse("a.b.c").is_err());
        assert!(PluginId::parse("Acme.lower").is_err());
        assert!(PluginId::parse("acme.bad--slug").is_err());
        assert!(PluginId::parse("acme.-leading").is_err());
    }

    #[test]
    fn public_https_url_rejects_userinfo_http_and_private_hosts() {
        assert!(is_valid_plugin_public_https_url(
            "https://github.com/vibex-ai/vibex-plugins"
        ));
        assert!(!is_valid_plugin_public_https_url("http://github.com/a/b"));
        assert!(!is_valid_plugin_public_https_url(
            "https://trusted.com@evil.example/path"
        ));
        assert!(!is_valid_plugin_public_https_url("https://127.0.0.1/api"));
        assert!(!is_valid_plugin_public_https_url("https://localhost/api"));
        assert!(!is_valid_plugin_public_https_url("https://192.168.1.5/x"));
    }

    #[test]
    fn manifest_validation_catches_bad_paths_versions_and_urls() {
        let valid = sample_manifest();
        assert!(valid.validate().is_empty());
        assert!(valid.validate_strict().is_ok());

        let mut broken = sample_manifest();
        broken.schema_version = "wrong.v9".to_owned();
        broken.version = "not-semver".to_owned();
        broken.icon = Some("../escape.svg".to_owned());
        broken.homepage = Some("https://user:pass@example.org".to_owned());

        let codes: BTreeSet<String> = broken.validate().into_iter().map(|f| f.code).collect();
        assert!(codes.contains("plugin_manifest_schema_unsupported"));
        assert!(codes.contains("plugin_manifest_version_invalid"));
        assert!(codes.contains("plugin_manifest_icon_path_invalid"));
        assert!(codes.contains("plugin_url_rejected"));
        assert!(broken.validate_strict().is_err());
    }

    #[test]
    fn update_delta_detects_permission_and_mcp_escalation() {
        let current = sample_manifest();
        let mut patch = sample_manifest();
        patch.version = "1.0.1".to_owned();
        let clean_delta = compute_plugin_update_delta(&current, &patch);
        assert!(!clean_delta.has_escalated_permissions);
        assert!(clean_delta.added_permissions.is_empty());

        let mut escalated = sample_manifest();
        escalated.version = "1.1.0".to_owned();
        escalated.capabilities.workspace.push("write".to_owned());
        escalated
            .contributes
            .agent_tools
            .push(PluginAgentToolContribution {
                name: "run_request".to_owned(),
                description: "Run an API request".to_owned(),
                input_schema: json!({ "type": "object" }),
            });

        let delta = compute_plugin_update_delta(&current, &escalated);
        assert!(delta.has_escalated_permissions);
        assert_eq!(delta.added_permissions, vec!["workspace.write"]);
        assert_eq!(delta.added_agent_tools, vec!["run_request"]);
    }

    #[test]
    fn remote_plugin_action_classifies_check_local_and_check_updates_as_mutations() {
        assert!(RemotePluginAction::ListInstalled.is_read_only());
        assert!(!RemotePluginAction::ListInstalled.is_mutation());
        assert!(
            RemotePluginAction::FetchUiBundle {
                request: PluginUiBundleRequest {
                    plugin_id: PluginId::parse("acme.demo").unwrap(),
                    version: "1.0.0".to_owned(),
                    entry: "ui/bundle.js".to_owned(),
                },
            }
            .is_read_only()
        );

        // `CheckLocal` probes host filesystem paths and `CheckUpdates` writes
        // advisories and quarantines plugins; neither is read-only.
        let check_local = RemotePluginAction::CheckLocal {
            request: PluginLocalCheckRequest {
                directory: "/tmp/example".to_owned(),
            },
        };
        assert!(!check_local.is_read_only());
        assert!(check_local.is_mutation());
        assert!(!RemotePluginAction::CheckUpdates.is_read_only());
        assert!(RemotePluginAction::CheckUpdates.is_mutation());
        assert!(
            RemotePluginAction::AttachLocal {
                request: PluginLocalAttachRequest {
                    directory: "/tmp/example".to_owned(),
                    created_by_session_id: None,
                    approved_permissions: Vec::new(),
                },
                idempotency_key: None,
            }
            .is_mutation()
        );
    }

    #[test]
    fn remote_plugin_changed_event_json_roundtrips() {
        let catalog = RemotePluginChangedEvent::CatalogChanged;
        let val = serde_json::to_value(&catalog).expect("serialize catalog");
        assert_eq!(val["kind"], "catalog_changed");
        assert_eq!(
            serde_json::from_value::<RemotePluginChangedEvent>(val).unwrap(),
            catalog
        );

        let settings = RemotePluginChangedEvent::SettingsChanged {
            plugin_id: PluginId::parse("acme.demo").unwrap(),
        };
        let val = serde_json::to_value(&settings).expect("serialize settings");
        assert_eq!(val["kind"], "settings_changed");
        assert_eq!(val["pluginId"], "acme.demo");
        assert_eq!(
            serde_json::from_value::<RemotePluginChangedEvent>(val).unwrap(),
            settings
        );
    }

    #[test]
    fn extract_plugin_theme_swatch_picks_distinct_dark_and_light_colors() {
        let doc = serde_json::json!({
            "schemaVersion": "vibex-theme-file.v1",
            "themes": [
                {
                    "id": "aurora-dark",
                    "mode": "dark",
                    "semanticColors": {
                        "background": "#070c14",
                        "secondary": "#162438",
                        "primary": "#2dd4bf",
                        "chart-1": "#2dd4bf",
                        "chart-2": "#38bdf8",
                        "chart-3": "#a78bfa",
                        "border": "#a0d4ff / 12%"
                    }
                },
                {
                    "id": "aurora-light",
                    "mode": "light",
                    "semanticColors": {
                        "background": "#f5f9fc",
                        "secondary": "#e4f0f7",
                        "primary": "#0d9488",
                        "chart-1": "#0d9488",
                        "chart-2": "#0284c7",
                        "chart-3": "#7c3aed"
                    }
                }
            ]
        });
        let swatch = extract_plugin_theme_swatch(&doc).expect("swatch should extract");
        assert_eq!(
            swatch.dark,
            vec!["#070c14", "#162438", "#2dd4bf", "#38bdf8", "#a78bfa"]
        );
        assert_eq!(
            swatch.light,
            vec!["#f5f9fc", "#e4f0f7", "#0d9488", "#0284c7", "#7c3aed"]
        );
    }

    #[test]
    fn plugin_http_host_matches_pattern_handles_exact_and_safe_wildcards() {
        assert!(plugin_http_host_matches_pattern(
            "api.github.com",
            "API.GITHUB.COM"
        ));
        assert!(plugin_http_host_matches_pattern(
            "*.github.com",
            "api.github.com"
        ));
        assert!(plugin_http_host_matches_pattern(
            "*.github.com",
            "uploads.api.github.com"
        ));
        assert!(!plugin_http_host_matches_pattern(
            "*.github.com",
            "github.com"
        ));
        assert!(!plugin_http_host_matches_pattern(
            "*.github.com",
            "evilgithub.com"
        ));
        assert!(!plugin_http_host_matches_pattern("*.com", "api.com"));
        assert!(!plugin_http_host_matches_pattern("*", "api.github.com"));
    }

    #[test]
    fn remote_plugin_action_classifies_kv_proxy_and_touch_last_used() {
        let pid = PluginId::parse("acme.demo").unwrap();
        assert!(
            RemotePluginAction::KvGet {
                request: PluginKvGetRequest {
                    plugin_id: pid.clone(),
                    key: "k".to_owned(),
                },
            }
            .is_read_only()
        );
        assert!(
            RemotePluginAction::KvList {
                request: PluginKvListRequest {
                    plugin_id: pid.clone(),
                    prefix: None,
                },
            }
            .is_read_only()
        );
        assert!(
            RemotePluginAction::KvSet {
                request: PluginKvSetRequest {
                    plugin_id: pid.clone(),
                    key: "k".to_owned(),
                    value: serde_json::json!(1),
                },
            }
            .is_mutation()
        );
        assert!(
            RemotePluginAction::KvDelete {
                request: PluginKvDeleteRequest {
                    plugin_id: pid.clone(),
                    key: "k".to_owned(),
                },
            }
            .is_mutation()
        );
        assert!(
            RemotePluginAction::ProxyHttpRequest {
                request: PluginProxyHttpRequest {
                    plugin_id: pid.clone(),
                    url: "https://api.github.com/user".to_owned(),
                    method: Some("GET".to_owned()),
                    headers: BTreeMap::new(),
                    body: None,
                    timeout_ms: None,
                },
            }
            .is_mutation()
        );
        assert!(
            RemotePluginAction::TouchLastUsed {
                plugin_id: pid.clone(),
            }
            .is_mutation()
        );
        assert!(
            RemotePluginAction::CallOwnMcpTool {
                request: PluginCallOwnMcpToolRequest {
                    plugin_id: pid,
                    server_id: Some("runner".to_owned()),
                    tool_name: "ping".to_owned(),
                    arguments: serde_json::json!({}),
                },
            }
            .is_mutation()
        );
        let mut caps = PluginCapabilities::default();
        caps.forge.push("read".to_owned());
        assert!(caps.canonical_keys().contains("forge.read"));
    }

    #[test]
    fn nsh_runtime_version_supports_floor_and_explicit_semver_ranges() {
        // Bare SemVer is a minimum feature baseline so JS source plugins survive
        // routine `nsh` upgrades (`0.11 -> 0.12 -> 1.0`).
        assert!(is_nsh_runtime_version_compatible(None, "0.11.0"));
        assert!(is_nsh_runtime_version_compatible(Some("0.11.0"), "0.11.0"));
        assert!(is_nsh_runtime_version_compatible(Some("0.11.0"), "0.11.2"));
        assert!(is_nsh_runtime_version_compatible(Some("0.11.0"), "0.12.0"));
        assert!(is_nsh_runtime_version_compatible(Some("0.11.0"), "1.0.0"));
        assert!(!is_nsh_runtime_version_compatible(Some("0.12.0"), "0.11.0"));

        // Explicit SemVer ranges with upper bounds remain enforced strictly.
        assert!(is_nsh_runtime_version_compatible(
            Some(">=0.11.0, <0.13.0"),
            "0.12.0"
        ));
        assert!(!is_nsh_runtime_version_compatible(
            Some(">=0.11.0, <0.12.0"),
            "0.12.0"
        ));
        assert!(!is_nsh_runtime_version_compatible(
            Some("^0.11.0"),
            "0.12.0"
        ));
        assert!(!is_nsh_runtime_version_compatible(
            Some("=0.11.0"),
            "0.11.1"
        ));
    }

    #[test]
    fn plugin_api_version_matches_major_minor_and_ranges() {
        assert!(is_plugin_api_version_compatible(None, "1.0.0"));
        assert!(is_plugin_api_version_compatible(Some("1"), "1.0.0"));
        assert!(is_plugin_api_version_compatible(Some("1"), "1.4.2"));
        assert!(is_plugin_api_version_compatible(Some("1.0"), "1.2.0"));
        assert!(is_plugin_api_version_compatible(Some("1.0.0"), "1.2.0"));
        assert!(is_plugin_api_version_compatible(Some("^1.0"), "1.3.0"));
        assert!(!is_plugin_api_version_compatible(Some("2"), "1.0.0"));
        assert!(!is_plugin_api_version_compatible(Some("1.2"), "1.0.0"));
        assert!(!is_plugin_api_version_compatible(Some("invalid"), "1.0.0"));
    }

    #[test]
    fn blocklist_matches_plugins_publishers_spoofed_github_owners_and_repos() {
        let doc: PluginBlocklistDocument = serde_json::from_value(serde_json::json!({
            "schemaVersion": PLUGIN_BLOCKLIST_SCHEMA_VERSION,
            "generatedAtMs": 1_766_700_000_000i64,
            "blockedPlugins": [
                "evil.trojan-panel",
                {
                    "pluginId": "bad-actor.key-stealer",
                    "reason": "Steals credentials",
                    "action": "quarantine"
                }
            ],
            "blockedPublishers": [
                "@Shady-User",
                {
                    "publisher": "spam-org",
                    "reason": "Abusive listings",
                    "action": "hide_from_market"
                }
            ],
            "blockedRepositories": [
                "https://github.com/SharedOrg/Hijacked-Plugin.git"
            ]
        }))
        .expect("deserialize mixed shorthand and full blocklist rules");

        // 1. Exact plugin ID match (shorthand defaults to HideFromMarket).
        let m1 = doc
            .blocklist
            .match_target(&PluginBlockTarget {
                plugin_id: "evil.trojan-panel",
                publisher: Some("evil"),
                manifest_publisher: Some("evil"),
                repository_urls: &[],
            })
            .expect("exact plugin match");
        assert_eq!(m1.kind, PluginBlockMatchKind::Plugin);
        assert_eq!(m1.action, PluginBlockAction::HideFromMarket);

        // 2. Spoofed manifest publisher caught via GitHub repository owner!
        let m2 = doc
            .blocklist
            .match_target(&PluginBlockTarget {
                plugin_id: "innocent.looks-safe",
                publisher: Some("innocent"),
                manifest_publisher: Some("innocent"),
                repository_urls: &["https://github.com/shady-user/vibex-plugin-fake"],
            })
            .expect("spoofed publisher caught via repo owner");
        assert_eq!(m2.kind, PluginBlockMatchKind::Publisher);
        assert_eq!(m2.matched_value, "shady-user");

        // 3. jsDelivr CDN URL caught by blockedRepositories rule.
        let m3 = doc
            .blocklist
            .match_target(&PluginBlockTarget {
                plugin_id: "shared.helper",
                publisher: Some("shared"),
                manifest_publisher: Some("shared"),
                repository_urls: &[
                    "https://cdn.jsdelivr.net/gh/sharedorg/hijacked-plugin@v1.0.0/README.md",
                ],
            })
            .expect("repo match via jsDelivr mirror URL");
        assert_eq!(m3.kind, PluginBlockMatchKind::Repository);
        assert_eq!(m3.matched_value, "sharedorg/hijacked-plugin");

        // 4. Strongest action (`Quarantine`) wins over `HideFromMarket` when both match.
        let mut merged = doc.blocklist.clone();
        merged.merge(&PluginBlocklist {
            blocked_publishers: vec![PluginBlockedPublisherRule {
                publisher: "bad-actor".to_owned(),
                reason: Some("Hidden".to_owned()),
                action: PluginBlockAction::HideFromMarket,
                blocked_at_ms: 0,
                reference_url: None,
            }],
            ..Default::default()
        });
        let m4 = merged
            .match_target(&PluginBlockTarget {
                plugin_id: "bad-actor.key-stealer",
                publisher: Some("bad-actor"),
                manifest_publisher: Some("bad-actor"),
                repository_urls: &[],
            })
            .expect("quarantine precedence");
        assert_eq!(m4.action, PluginBlockAction::Quarantine);
        assert_eq!(
            m4.to_error("bad-actor.key-stealer").code,
            "plugin_blocked_by_blocklist"
        );

        // 5. Clean plugin does not match.
        assert!(
            merged
                .match_target(&PluginBlockTarget {
                    plugin_id: "acme.clean-tool",
                    publisher: Some("acme"),
                    manifest_publisher: Some("acme"),
                    repository_urls: &["https://github.com/acme/vibex-plugin-clean-tool"],
                })
                .is_none()
        );
    }

    #[test]
    fn plugin_category_serializes_connector_and_other_and_accepts_connectors_alias() {
        assert_eq!(
            serde_json::to_value(PluginCategory::Connector).unwrap(),
            serde_json::json!("connector")
        );
        assert_eq!(
            serde_json::to_value(PluginCategory::Other).unwrap(),
            serde_json::json!("other")
        );
        assert_eq!(
            serde_json::from_value::<PluginCategory>(serde_json::json!("connector")).unwrap(),
            PluginCategory::Connector
        );
        assert_eq!(
            serde_json::from_value::<PluginCategory>(serde_json::json!("connectors")).unwrap(),
            PluginCategory::Connector
        );
        assert_eq!(
            serde_json::from_value::<PluginCategory>(serde_json::json!("other")).unwrap(),
            PluginCategory::Other
        );
        assert_eq!(
            serde_json::from_value::<PluginCategory>(serde_json::json!("future_category")).unwrap(),
            PluginCategory::Other
        );
        assert_eq!(
            serde_json::to_value(PluginStarterTemplate::Connector).unwrap(),
            serde_json::json!("connector")
        );
        assert_eq!(
            serde_json::from_value::<PluginStarterTemplate>(serde_json::json!("connector"))
                .unwrap(),
            PluginStarterTemplate::Connector
        );
        assert_eq!(
            serde_json::from_value::<PluginStarterTemplate>(serde_json::json!("connectors"))
                .unwrap(),
            PluginStarterTemplate::Connector
        );
        assert_eq!(
            serde_json::from_value::<PluginStarterTemplate>(serde_json::json!("native-ui"))
                .unwrap(),
            PluginStarterTemplate::NativeUi
        );
        assert_eq!(
            serde_json::from_value::<PluginStarterTemplate>(serde_json::json!("mcp-bundle"))
                .unwrap(),
            PluginStarterTemplate::McpBundle
        );
    }

    #[test]
    fn private_host_rules_allow_lan_and_block_cloud_metadata_ssrf() {
        assert!(is_cloud_metadata_host("169.254.169.254"));
        assert!(is_cloud_metadata_host("100.100.100.200"));
        assert!(is_cloud_metadata_host("metadata.google.internal"));
        assert!(is_cloud_metadata_host("[fd00:ec2::254]"));
        assert!(!is_cloud_metadata_host("10.0.1.20"));
        assert!(!is_cloud_metadata_host("jira.corp.internal"));

        assert!(is_valid_plugin_private_host_pattern("jira.corp.internal"));
        assert!(is_valid_plugin_private_host_pattern("10.0.0.0/8"));
        assert!(is_valid_plugin_private_host_pattern("127.0.0.1:11434"));
        assert!(is_valid_plugin_private_host_pattern("${setting:base_url}"));
        assert!(!is_valid_plugin_private_host_pattern("*"));
        assert!(!is_valid_plugin_private_host_pattern("169.254.169.254"));
        assert!(!is_valid_plugin_private_host_pattern("169.254.0.0/16"));

        assert!(plugin_private_host_matches_pattern(
            "10.0.0.0/8",
            "10.24.3.5",
            Some(8080)
        ));
        assert!(plugin_private_host_matches_pattern(
            "127.0.0.1:11434",
            "127.0.0.1",
            Some(11434)
        ));
        assert!(!plugin_private_host_matches_pattern(
            "127.0.0.1:11434",
            "127.0.0.1",
            Some(8080)
        ));
        assert!(!plugin_private_host_matches_pattern(
            "169.254.169.254",
            "169.254.169.254",
            Some(80)
        ));
        assert!(is_valid_plugin_private_url(
            "http://10.0.0.5:8080/api",
            true
        ));
        assert!(!is_valid_plugin_private_url(
            "http://10.0.0.5:8080/api",
            false
        ));
        assert!(!is_valid_plugin_private_url(
            "http://169.254.169.254/latest/meta-data/",
            true
        ));
    }

    #[test]
    fn manifest_validates_oauth_modes_webhooks_schedules_and_im_channels() {
        let mut manifest = sample_manifest();
        manifest.contributes.oauth = Some(PluginOAuthContribution {
            provider_name: "Notion".to_owned(),
            authorize_url: "https://api.notion.com/v1/oauth/authorize".to_owned(),
            token_url: "https://api.notion.com/v1/oauth/token".to_owned(),
            redirect_mode: PluginOAuthRedirectMode::LoopbackFixed,
            redirect_ports: vec![39120, 39121],
            redirect_path: Some("/oauth/callback".to_owned()),
            token_auth_method: Some("basic".to_owned()),
            ..Default::default()
        });
        manifest
            .contributes
            .webhooks
            .push(PluginWebhookContribution {
                id: "issue-events".to_owned(),
                description: "Linear webhook".to_owned(),
                auth_kind: PluginWebhookAuthKind::HmacSha256,
                signature_header: Some("linear-signature".to_owned()),
                secret_setting: "webhook_secret".to_owned(),
                delivery_id_header: Some("linear-delivery".to_owned()),
                event_type_header: Some("linear-event".to_owned()),
                handler_tool: Some("handle_webhook".to_owned()),
            });
        manifest
            .contributes
            .schedules
            .push(PluginScheduleContribution {
                id: "sync-issues".to_owned(),
                description: "Poll every 5 minutes".to_owned(),
                interval_secs: 300,
                tool_name: "sync_issues".to_owned(),
                arguments: json!({}),
                enabled_by_default: false,
            });
        manifest
            .contributes
            .im_channels
            .push(PluginImChannelContribution {
                id: "slack".to_owned(),
                display_name: "Slack".to_owned(),
                outbound_tool: "slack_send".to_owned(),
                probe_tool: Some("slack_probe".to_owned()),
                webhook_id: Some("issue-events".to_owned()),
                supports_markdown: true,
                supports_threads: true,
            });
        manifest
            .capabilities
            .network
            .private_hosts
            .push("jira.corp.internal".to_owned());
        manifest.capabilities.network.allow_insecure_http = true;

        let errors: Vec<_> = manifest
            .validate()
            .into_iter()
            .filter(|f| f.severity == PluginCheckSeverity::Error)
            .collect();
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");

        let keys = manifest.capabilities.canonical_keys();
        assert!(keys.contains("network.private_host:jira.corp.internal"));
        assert!(keys.contains("network.private_http_insecure"));

        let base = sample_manifest();
        let delta = compute_plugin_update_delta(&base, &manifest);
        assert!(delta.has_escalated_permissions);
        assert_eq!(delta.added_webhooks, vec!["issue-events"]);
        assert_eq!(delta.added_schedules.len(), 1);
        assert_eq!(delta.added_im_channels.len(), 1);

        let raw = serde_json::to_string(&manifest).expect("serialize");
        let parsed = parse_plugin_manifest_compat(&raw).expect("compat parse");
        assert_eq!(parsed.id, manifest.id);
    }

    #[test]
    fn cloud_assistant_contribution_validates_and_triggers_permission_delta() {
        let mut manifest = sample_manifest();
        manifest.contributes.agent_tools.extend([
            PluginAgentToolContribution {
                name: "ca_verify".to_owned(),
                description: "Verify account".to_owned(),
                input_schema: json!({}),
            },
            PluginAgentToolContribution {
                name: "ca_read".to_owned(),
                description: "Read conversation".to_owned(),
                input_schema: json!({}),
            },
            PluginAgentToolContribution {
                name: "ca_send".to_owned(),
                description: "Send message".to_owned(),
                input_schema: json!({}),
            },
        ]);
        manifest
            .contributes
            .cloud_assistants
            .push(PluginCloudAssistantContribution {
                id: "acme-assistant".to_owned(),
                display_name: "Acme Cloud".to_owned(),
                description: "Acme hosted assistant".to_owned(),
                icon: Some("assets/acme.svg".to_owned()),
                auth: PluginCloudAssistantAuthConfig {
                    kind: crate::CloudAssistantAuthKind::ApiKey,
                    oauth_ref: None,
                    key_header: Some("x-acme-key".to_owned()),
                    account_help_url: Some("https://acme.example.com/keys".to_owned()),
                    service_home_url: Some("https://acme.example.com/app".to_owned()),
                },
                capabilities: crate::CloudAssistantCapabilities {
                    list_conversations: true,
                    approvals: true,
                    ..Default::default()
                },
                poll_profile: crate::CloudAssistantPollProfile::default(),
                execution: PluginCloudAssistantExecution {
                    runtime: PluginCloudAssistantExecutionKind::PluginTool,
                    mcp_server_id: None,
                    verify_account_tool: "ca_verify".to_owned(),
                    list_conversations_tool: None,
                    read_conversation_tool: "ca_read".to_owned(),
                    send_message_tool: "ca_send".to_owned(),
                    cancel_turn_tool: None,
                    resolve_approval_tool: None,
                    check_asleep_tool: None,
                    download_attachment_tool: None,
                },
            });

        assert!(manifest.validate_strict().is_ok());
        let cid = manifest.contributes.cloud_assistants[0]
            .connector_id(&manifest.id)
            .expect("connector id");
        assert_eq!(
            cid.plugin_parts(),
            Some((manifest.id.as_str(), "acme-assistant"))
        );

        let base = sample_manifest();
        let delta = compute_plugin_update_delta(&base, &manifest);
        assert!(delta.has_escalated_permissions);
        assert_eq!(delta.added_cloud_assistants.len(), 1);

        // OAuth connector without contributes.oauth fails strict validation.
        manifest.contributes.cloud_assistants[0].auth.kind =
            crate::CloudAssistantAuthKind::OAuthPkce;
        assert!(manifest.validate_strict().is_err());

        // MCP runtime without matching mcp_server_id fails strict validation.
        manifest.contributes.cloud_assistants[0].auth.kind = crate::CloudAssistantAuthKind::ApiKey;
        manifest.contributes.cloud_assistants[0].execution.runtime =
            PluginCloudAssistantExecutionKind::McpServer;
        assert!(manifest.validate_strict().is_err());
    }
}
