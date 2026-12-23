//! Project Port transfer contracts (#46 Phase 2).
//!
//! A runtime that advertises [`REMOTE_CAPABILITY_PROJECT_PORT_V1`] can pack
//! one of its projects into a Workspace Snapshot
//! ([`crate::workspace_snapshot`]) on request and serve the snapshot's
//! manifest and parts in bounded, individually hashed chunks. The receiving
//! side pulls only what it has not verified yet, so a transfer resumes after a
//! disconnect or a restart of either side.
//!
//! The flow is `ExportStart` → poll `ExportStatus` until `ready` → download
//! the manifest (pseudo part [`PROJECT_PORT_MANIFEST_PART_ID`]) and then every
//! part chunk by chunk → `Release`. A transfer id is bound to the device and
//! grant revision that started it; every other caller gets
//! `snapshot_transfer_scope_denied`.
//!
//! Move mode (#46 Phase 3, [`REMOTE_CAPABILITY_PROJECT_PORT_MOVE_V1`]) adds
//! two finishing steps once the receiver verified the files and imported the
//! sessions: each source session is archived only if its timeline still ends
//! where the export saw it ([`ProjectPortArchiveSessionRequest`]), and the
//! source project gets a reversible "moved" marker
//! ([`ProjectPortSetMovedRequest`]). Nothing on the source is deleted.
//!
//! See `docs/specs/runtime/workspace-snapshot-compute-port.md` §11 and §12.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{VibexError, VibexResult};
use crate::ids::{ProjectId, VibexSessionId};
use crate::workspace_snapshot::{
    SnapshotSelection, WORKSPACE_SNAPSHOT_CHUNK_BYTES, WORKSPACE_SNAPSHOT_MAX_MANIFEST_BYTES,
};

/// Advertised by a runtime whose gateway answers the Project Port RPCs.
/// A client never sends them to a runtime without it.
pub const REMOTE_CAPABILITY_PROJECT_PORT_V1: &str = "project_port.v1";

/// Advertised by a runtime that can finish a Project Port in move mode: it
/// archives a ported session only while its timeline is unchanged and keeps a
/// "moved" marker on the project. A client offers move mode only to a source
/// that advertises it; copying needs only [`REMOTE_CAPABILITY_PROJECT_PORT_V1`].
pub const REMOTE_CAPABILITY_PROJECT_PORT_MOVE_V1: &str = "project_port.move.v1";

/// Longest runtime label a "moved" marker keeps, in characters.
pub const PROJECT_PORT_MOVED_LABEL_MAX_CHARS: usize = 128;

/// Part id under which the manifest JSON is downloaded. Real part ids are
/// `git-bundle` and `blob-pack-NNNN`, so this never collides; a manifest that
/// lists a part with this id is rejected.
pub const PROJECT_PORT_MANIFEST_PART_ID: &str = "manifest";

/// Most chunks a receiver keeps in flight per transfer. Three E2EE-encoded
/// 512 KiB chunks (~0.95 MiB each) stay below the Relay's 4 MiB
/// per-connection queue together with ordinary traffic.
pub const PROJECT_PORT_MAX_CHUNKS_IN_FLIGHT: usize = 3;

/// A transfer nobody read from for this long expires on the source.
pub const PROJECT_PORT_IDLE_TTL_MS: i64 = 15 * 60 * 1000;
/// A transfer expires this long after it started, whatever its activity.
pub const PROJECT_PORT_MAX_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// Exports one device may have open (packing or ready) at once.
pub const PROJECT_PORT_MAX_EXPORTS_PER_DEVICE: usize = 2;
/// Exports one runtime packs or serves at once, across devices.
pub const PROJECT_PORT_MAX_EXPORTS: usize = 4;

/// Validates a transfer id: a UUID, so it can name a staging directory.
pub fn validate_transfer_id(transfer_id: &str) -> VibexResult<()> {
    if uuid::Uuid::parse_str(transfer_id).is_ok_and(|id| id.hyphenated().to_string() == transfer_id)
    {
        Ok(())
    } else {
        Err(VibexError::validation(
            "snapshot_transfer_id_invalid",
            "project port transfer id must be a lowercase hyphenated UUID",
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPortExportStartRequest {
    pub project_id: ProjectId,
    #[serde(default)]
    pub selection: SnapshotSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPortTransferRequest {
    pub transfer_id: String,
}

impl ProjectPortTransferRequest {
    pub fn validate(&self) -> VibexResult<()> {
        validate_transfer_id(&self.transfer_id)
    }
}

/// Where an export stands on the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectPortExportState {
    /// The snapshot is being packed; poll again.
    Packing,
    /// The manifest and every part can be downloaded.
    Ready,
    /// Packing failed; `error` says why. The transfer holds nothing.
    Failed,
    /// A state this build does not know (newer source).
    #[serde(other)]
    Unknown,
}

/// Geometry of one downloadable part (or the manifest pseudo part).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPortPartInfo {
    pub part_id: String,
    pub sha256: String,
    pub size: u64,
    pub chunk_bytes: u64,
    pub chunk_count: u64,
}

impl ProjectPortPartInfo {
    /// Rejects manifest geometry a receiver must never act on: oversized
    /// manifests, chunk sizes above the JSON transport chunk, and chunk counts
    /// that do not match the size.
    pub fn validate_manifest_part(&self) -> VibexResult<()> {
        if self.part_id != PROJECT_PORT_MANIFEST_PART_ID {
            return Err(VibexError::validation(
                "snapshot_manifest_invalid",
                "project port manifest part id is unexpected",
            )
            .with_diagnostic("partId", self.part_id.clone()));
        }
        if self.size == 0 || self.size > WORKSPACE_SNAPSHOT_MAX_MANIFEST_BYTES {
            return Err(VibexError::validation(
                "snapshot_limit_exceeded",
                "project port manifest is empty or too large",
            )
            .with_diagnostic("limit", "manifest_bytes"));
        }
        validate_chunk_geometry(&self.part_id, self.size, self.chunk_bytes, self.chunk_count)
    }
}

/// Every chunk but the last is exactly `chunk_bytes`; the transport chunk is
/// at most [`WORKSPACE_SNAPSHOT_CHUNK_BYTES`].
pub fn validate_chunk_geometry(
    part_id: &str,
    size: u64,
    chunk_bytes: u64,
    chunk_count: u64,
) -> VibexResult<()> {
    let expected = size.div_ceil(chunk_bytes.max(1)).max(1);
    if chunk_bytes == 0 || chunk_bytes > WORKSPACE_SNAPSHOT_CHUNK_BYTES || chunk_count != expected {
        return Err(VibexError::validation(
            "snapshot_manifest_invalid",
            "workspace snapshot part chunk geometry is invalid",
        )
        .with_diagnostic("partId", part_id.to_string()));
    }
    Ok(())
}

/// Byte length of chunk `index` of a part with this geometry.
pub fn expected_chunk_len(size: u64, chunk_bytes: u64, index: u64) -> u64 {
    let start = index.saturating_mul(chunk_bytes);
    size.saturating_sub(start).min(chunk_bytes)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPortTransferError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPortTransferStatus {
    pub transfer_id: String,
    pub state: ProjectPortExportState,
    /// Set once `state` is `ready`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    /// Set once `state` is `ready`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_part: Option<ProjectPortPartInfo>,
    /// Set when `state` is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ProjectPortTransferError>,
    /// When the transfer expires if nobody touches it again.
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPortChunkRequest {
    pub transfer_id: String,
    pub part_id: String,
    pub chunk_index: u64,
}

impl ProjectPortChunkRequest {
    pub fn validate(&self) -> VibexResult<()> {
        validate_transfer_id(&self.transfer_id)?;
        let valid = !self.part_id.is_empty()
            && self.part_id.len() <= 64
            && self
                .part_id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if !valid {
            return Err(VibexError::validation(
                "snapshot_manifest_invalid",
                "workspace snapshot part id is invalid",
            ));
        }
        Ok(())
    }
}

/// One chunk of a part. `sha256` is the hash of the decoded bytes, so the
/// receiver verifies every chunk before it writes it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPortChunk {
    pub transfer_id: String,
    pub part_id: String,
    pub chunk_index: u64,
    pub chunk_count: u64,
    pub sha256: String,
    pub data_base64: String,
}

impl fmt::Debug for ProjectPortChunk {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProjectPortChunk")
            .field("transfer_id", &self.transfer_id)
            .field("part_id", &self.part_id)
            .field("chunk_index", &self.chunk_index)
            .field("chunk_count", &self.chunk_count)
            .field("sha256", &self.sha256)
            .field("data_base64_len", &self.data_base64.len())
            .finish()
    }
}

/// Archives one source session of a moved project, but only while its
/// timeline still ends at `expected_end_sequence`, the end the export recorded
/// (`ExportedCloneSession::timeline_end_sequence`). A session that gained an
/// item since, or is running a turn, stays active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPortArchiveSessionRequest {
    pub session_id: VibexSessionId,
    pub expected_end_sequence: i64,
}

impl ProjectPortArchiveSessionRequest {
    pub fn validate(&self) -> VibexResult<()> {
        if self.expected_end_sequence < 0 {
            return Err(VibexError::validation(
                "port_end_sequence_invalid",
                "the expected timeline end must not be negative",
            ));
        }
        Ok(())
    }
}

/// What archiving one source session of a move did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectPortArchiveOutcome {
    /// The timeline was unchanged; the session is archived now.
    Archived,
    /// The session was archived already (a finalisation that is run again
    /// after a crash, or the user archived it meanwhile).
    AlreadyArchived,
    /// The timeline gained items since the export (`port_source_changed`):
    /// the session stays active, its copy on the receiver is kept.
    SourceChanged,
    /// A turn is running or waiting for input: the session stays active.
    Busy,
    /// The session is gone or deleted on the source.
    NotFound,
    /// An outcome this build does not know (newer source).
    #[serde(other)]
    Unknown,
}

impl ProjectPortArchiveOutcome {
    /// Whether the session is archived on the source now.
    pub fn is_archived(self) -> bool {
        matches!(self, Self::Archived | Self::AlreadyArchived)
    }

    /// Whether running the finalisation again cannot change this outcome, so
    /// it is recorded and never retried.
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

/// Sets or clears a project's "moved" marker. `moved_to` names the receiving
/// runtime as the user knows it; `None` clears the marker, which shows the
/// project in the default sidebar again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPortSetMovedRequest {
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
}

impl ProjectPortSetMovedRequest {
    /// Trims the label and rejects an empty, overlong or control-character
    /// one; returns the label to store.
    pub fn validated_label(&self) -> VibexResult<Option<String>> {
        let Some(label) = self.moved_to.as_deref() else {
            return Ok(None);
        };
        let label = label.trim();
        if label.is_empty()
            || label.chars().count() > PROJECT_PORT_MOVED_LABEL_MAX_CHARS
            || label.chars().any(char::is_control)
        {
            return Err(VibexError::validation(
                "port_moved_label_invalid",
                "the moved-to label must be 1 to 128 printable characters",
            ));
        }
        Ok(Some(label.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_ids_must_be_canonical_uuids() {
        assert!(validate_transfer_id("6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21").is_ok());
        for bad in [
            "",
            "../etc",
            "6F1C1F5E-2B0A-4C3E-9A7D-0F6F1F0B8E21",
            "6f1c1f5e2b0a4c3e9a7d0f6f1f0b8e21",
            "{6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21}",
        ] {
            assert_eq!(
                validate_transfer_id(bad).unwrap_err().code,
                "snapshot_transfer_id_invalid",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn manifest_part_geometry_is_bounded() {
        let good = ProjectPortPartInfo {
            part_id: PROJECT_PORT_MANIFEST_PART_ID.to_string(),
            sha256: "00".repeat(32),
            size: WORKSPACE_SNAPSHOT_CHUNK_BYTES + 1,
            chunk_bytes: WORKSPACE_SNAPSHOT_CHUNK_BYTES,
            chunk_count: 2,
        };
        assert!(good.validate_manifest_part().is_ok());
        let huge = ProjectPortPartInfo {
            size: WORKSPACE_SNAPSHOT_MAX_MANIFEST_BYTES + 1,
            chunk_count: (WORKSPACE_SNAPSHOT_MAX_MANIFEST_BYTES + 1)
                .div_ceil(WORKSPACE_SNAPSHOT_CHUNK_BYTES),
            ..good.clone()
        };
        assert_eq!(
            huge.validate_manifest_part().unwrap_err().code,
            "snapshot_limit_exceeded"
        );
        let big_chunks = ProjectPortPartInfo {
            chunk_bytes: WORKSPACE_SNAPSHOT_CHUNK_BYTES * 4,
            chunk_count: 1,
            ..good.clone()
        };
        assert_eq!(
            big_chunks.validate_manifest_part().unwrap_err().code,
            "snapshot_manifest_invalid"
        );
        let wrong_count = ProjectPortPartInfo {
            chunk_count: 7,
            ..good
        };
        assert!(wrong_count.validate_manifest_part().is_err());
    }

    #[test]
    fn chunk_lengths_follow_the_geometry() {
        assert_eq!(expected_chunk_len(10, 4, 0), 4);
        assert_eq!(expected_chunk_len(10, 4, 2), 2);
        assert_eq!(expected_chunk_len(10, 4, 3), 0);
        assert_eq!(expected_chunk_len(0, 4, 0), 0);
    }

    #[test]
    fn unknown_export_states_decode_and_chunk_debug_hides_data() {
        let state: ProjectPortExportState = serde_json::from_str("\"resuming\"").unwrap();
        assert_eq!(state, ProjectPortExportState::Unknown);
        let chunk = ProjectPortChunk {
            transfer_id: "t".to_string(),
            part_id: "git-bundle".to_string(),
            chunk_index: 0,
            chunk_count: 1,
            sha256: "ab".to_string(),
            data_base64: "c2VjcmV0".to_string(),
        };
        let debug = format!("{chunk:?}");
        assert!(!debug.contains("c2VjcmV0"));
        let json = serde_json::to_value(&chunk).unwrap();
        assert_eq!(json["dataBase64"], "c2VjcmV0");
        assert_eq!(json["chunkIndex"], 0);
    }

    #[test]
    fn chunk_requests_reject_path_like_part_ids() {
        let request = |part_id: &str| ProjectPortChunkRequest {
            transfer_id: "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21".to_string(),
            part_id: part_id.to_string(),
            chunk_index: 0,
        };
        assert!(request("blob-pack-0001").validate().is_ok());
        assert!(request(PROJECT_PORT_MANIFEST_PART_ID).validate().is_ok());
        for bad in ["", "../manifest", "Parts", "a/b", "a.b"] {
            assert!(request(bad).validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn move_requests_validate_and_unknown_outcomes_decode() {
        let archive = ProjectPortArchiveSessionRequest {
            session_id: VibexSessionId::new(),
            expected_end_sequence: 0,
        };
        assert!(archive.validate().is_ok());
        let negative = ProjectPortArchiveSessionRequest {
            expected_end_sequence: -1,
            ..archive.clone()
        };
        assert_eq!(
            negative.validate().unwrap_err().code,
            "port_end_sequence_invalid"
        );
        let json = serde_json::to_value(&archive).unwrap();
        assert_eq!(json["expectedEndSequence"], 0);

        let outcome: ProjectPortArchiveOutcome =
            serde_json::from_str("\"archived_elsewhere\"").unwrap();
        assert_eq!(outcome, ProjectPortArchiveOutcome::Unknown);
        assert!(!outcome.is_final() && !outcome.is_archived());
        assert!(ProjectPortArchiveOutcome::AlreadyArchived.is_archived());
        assert!(!ProjectPortArchiveOutcome::SourceChanged.is_archived());
        assert_eq!(
            serde_json::to_value(ProjectPortArchiveOutcome::SourceChanged).unwrap(),
            "source_changed"
        );

        let set = |moved_to: Option<&str>| ProjectPortSetMovedRequest {
            project_id: ProjectId::new(),
            moved_to: moved_to.map(str::to_string),
        };
        assert_eq!(set(None).validated_label().unwrap(), None);
        assert_eq!(
            set(Some("  Build box ")).validated_label().unwrap(),
            Some("Build box".to_string())
        );
        for bad in [
            "",
            "   ",
            "a\nb",
            &"x".repeat(PROJECT_PORT_MOVED_LABEL_MAX_CHARS + 1),
        ] {
            assert_eq!(
                set(Some(bad)).validated_label().unwrap_err().code,
                "port_moved_label_invalid",
                "{bad:?}"
            );
        }
        // Clearing the marker sends no label at all.
        assert!(
            serde_json::to_value(set(None))
                .unwrap()
                .get("movedTo")
                .is_none()
        );
    }
}
