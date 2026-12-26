//! Shared runtime outbound network-proxy configuration and probe contracts.
//!
//! Proxy URLs may carry authenticated credentials (`user:pass@host:port`), so
//! [`RuntimeNetworkProxyConfig`] redacts `proxy_url` in `Debug` output and all
//! proxy RPCs are classified as non-read-only for BREACH safety.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeNetworkProxyMode {
    #[default]
    System,
    Direct,
    Custom,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeNetworkProxyConfig {
    #[serde(default)]
    pub mode: RuntimeNetworkProxyMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub bypass: String,
}

impl fmt::Debug for RuntimeNetworkProxyConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeNetworkProxyConfig")
            .field("mode", &self.mode)
            .field("proxy_url", &self.proxy_url.as_ref().map(|_| "<redacted>"))
            .field("bypass_len", &self.bypass.len())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeNetworkProxyTestResult {
    pub latency_ms: u64,
}
