//! Shared runtime storage usage and cleanup contracts.
//!
//! Used by both local `DesktopRuntime` and Remote v2 clients so Settings › Data
//! & Diagnostics operates identically on local and remote authorities.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsage {
    pub database_bytes: u64,
    pub session_bytes: u64,
    pub terminal_bytes: u64,
    pub attachment_bytes: u64,
    pub diagnostic_bytes: u64,
    pub agent_installation_bytes: u64,
    pub other_bytes: u64,
}

impl StorageUsage {
    pub const fn total_bytes(self) -> u64 {
        self.database_bytes
            .saturating_add(self.session_bytes)
            .saturating_add(self.terminal_bytes)
            .saturating_add(self.attachment_bytes)
            .saturating_add(self.diagnostic_bytes)
            .saturating_add(self.agent_installation_bytes)
            .saturating_add(self.other_bytes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageCleanupKind {
    SessionsAndAttachments,
    Terminals,
    Diagnostics,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanupReport {
    pub removed_records: u64,
    pub removed_files: u64,
    pub reclaimed_bytes: u64,
}
