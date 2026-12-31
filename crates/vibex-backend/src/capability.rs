use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub const BACKEND_CAPABILITY_SCHEMA_VERSION: &str = "vibex-backend-capabilities.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendOperation {
    AgentTeamRead,
    AgentTeamMutate,
    AgentSessionAccess,
    AgentSendMessageWithMentions,
    AgentTeamPresentation,
    AgentListSessions,
    AgentCreateSession,
    AgentOpenSession,
    AgentFetchTimeline,
    AgentFetchTimelineItem,
    AgentGetTimelineDisplaySettings,
    AgentGetComposerDraft,
    AgentSendMessage,
    AgentContinueTurn,
    AgentInterrupt,
    AgentResolveApproval,
    AgentRespondElicitation,
    AgentManageSession,
    /// Pausing, resuming, or clearing the goal a session is working toward.
    AgentGoalControl,
    AgentForkSession,
    AgentSwitchRuntime,
    AgentAuthRead,
    AgentAuthManage,
    AgentSidebarOrganizationRead,
    AgentSidebarOrganizationMutate,
    AgentToolPreferences,
    AgentLocalHistory,
    WorkspaceList,
    WorkspaceOpen,
    /// The backend can resolve a root for a session that has no project, which
    /// is what lets a client start one without pointing at a checkout. It is an
    /// authority-side answer: the directory belongs to the machine that runs
    /// the Agent, and the client only learns the path.
    WorkspaceTemporarySessionRoot,
    /// The backend can list directories of the authority host, which is what
    /// lets a paired client pick a project root that exists where the Agent
    /// runs. Native backends browse locally instead and do not report it.
    WorkspaceBrowseDirectories,
    WorkspaceDelete,
    FileTree,
    FileSearch,
    FileRead,
    FileWrite,
    FileWriteBytes,
    FileMove,
    FileDelete,
    FileCreateDirectory,
    FileCopy,
    GitStatus,
    GitDiff,
    GitStage,
    GitUnstage,
    GitCommit,
    GitHistory,
    GitCommitDetail,
    GitBranchList,
    GitBranchMutate,
    GitApplyPatch,
    GitRevert,
    GitRemoteAction,
    GitStashRead,
    GitStashMutate,
    GitWorktreeRead,
    GitWorktreeCreate,
    GitWorktreeLifecycleMutate,
    GitWorktreeRenameBranch,
    TerminalList,
    TerminalCreate,
    TerminalAttach,
    TerminalInput,
    TerminalResize,
    TerminalClose,
    // Browser domain: the embedded browser is a tool panel backed by the
    // system Chromium-family install through CDP.
    BrowserAvailability,
    BrowserSessionList,
    BrowserSessionOpen,
    BrowserSessionSnapshot,
    BrowserTabCreate,
    BrowserTabClose,
    BrowserTabSelect,
    BrowserFrameSubscribe,
    BrowserInput,
    BrowserViewport,
    BrowserDialogResolve,
    PhoneRead,
    PhoneControl,
    PhoneStream,
    ComputerRead,
    ComputerControl,
    ComputerStream,
    OfficeRead,
    OfficeMutate,
    ManagementAgents,
    ManagementProfiles,
    ManagementProfileSelect,
    ManagementProviderProjectionRead,
    ManagementProviderProjectionMutate,
    ManagementProviderSecretMutate,
    ManagementProviderDisplayOrderRead,
    ManagementProviderDisplayOrderMutate,
    ManagementProviderProfileTest,
    ManagementProviderModelFetch,
    ManagementCapabilityRead,
    ManagementCapabilityProbe,
    ManagementMcpRead,
    ManagementMcpMutate,
    ManagementSkillsRead,
    ManagementSkillsMutate,
    ManagementPromptsRead,
    ManagementPromptsMutate,
    ManagementHooksRead,
    ManagementHooksMutate,
    ManagementScheduledRead,
    ManagementScheduledMutate,
    ManagementAutomationRead,
    ManagementAutomationMutate,
    ManagementRuntimeProbeRead,
    ManagementRuntimeProbeMutate,
    ManagementHealth,
    ManagementRelay,
    ManagementHelperAi,
    ManagementImChannels,
    ManagementComputeWorkers,
    ManagementModelRoutes,
    ManagementStorage,
    ManagementNetworkProxy,
    ManagementAgentUpdates,
    DevicePairing,
    /// The runtime can advertise itself on the local network and hold the
    /// pairing requests a device on that network sends. A runtime without it
    /// pairs by offer alone, which needs a camera on the other side.
    DeviceLanPairing,
    /// The runtime can open a local-network window that brings its own listener
    /// and handshake, so it does not need a published Direct route first.
    ///
    /// Separate from [`Self::DeviceLanPairing`] because the preconditions
    /// differ: a runtime that publishes nothing can still pair a phone over the
    /// local network this way, and a client that only knew the Direct-backed
    /// window would hide a row that would have worked.
    DeviceZeroConfigLanPairing,
    DeviceList,
    /// Reads which publishing methods behind pairing are up, degraded, or off.
    ///
    /// Deliberately separate from [`Self::DevicePairing`], and advertised even
    /// when no route is published: the read is how a client learns there is
    /// nothing to pair with, so a runtime that can pair nothing is exactly the
    /// one that has to answer it.
    DevicePairingPublications,
    /// Full remote access & connectivity control (Tailscale Serve, Direct,
    /// Relay publication, local clients listener, and relay quota probe).
    DeviceConnectivity,
    DeviceRevoke,
    /// Names a paired device, or the runtime itself.
    ///
    /// Its own operation because it is its own decision: an operator who may
    /// revoke a device is not automatically the one who decides what a runtime
    /// calls itself in every other client's list.
    DeviceRename,
    /// Returns a revoked device to service, with the grant it already holds.
    DeviceRestore,
    /// Forgets a paired device. Destructive, and not the same decision as
    /// revoking one: the record goes away rather than turning inactive.
    DeviceDelete,
    DeviceAudit,
    /// Authority-local recovery: diagnostic export and database backup.
    RecoveryDiagnosticsExport,
    RecoveryBackupCreate,
    RecoveryBackupInspect,
    RecoveryBackupRestore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityAvailability {
    Available,
    Degraded,
    Offline,
    RequiresPermission,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainCapabilities {
    pub availability: CapabilityAvailability,
    pub operations: BTreeSet<BackendOperation>,
    /// Operations the authority supports but this client's grant does not
    /// permit. Keeping them separate lets a client report "permission
    /// required" instead of claiming the operation is unsupported.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub permission_required: BTreeSet<BackendOperation>,
}

impl DomainCapabilities {
    pub fn available(operations: impl IntoIterator<Item = BackendOperation>) -> Self {
        Self {
            availability: CapabilityAvailability::Available,
            operations: operations.into_iter().collect(),
            permission_required: BTreeSet::new(),
        }
    }

    pub fn unavailable() -> Self {
        Self {
            availability: CapabilityAvailability::Unsupported,
            operations: BTreeSet::new(),
            permission_required: BTreeSet::new(),
        }
    }

    pub fn supports(&self, operation: BackendOperation) -> bool {
        self.availability == CapabilityAvailability::Available
            && self.operations.contains(&operation)
    }

    /// True when the authority recognizes `operation` but the paired device's
    /// permission level denies it.
    pub fn requires_permission(&self, operation: BackendOperation) -> bool {
        self.permission_required.contains(&operation)
    }
}

impl Default for DomainCapabilities {
    /// A domain that was never reported is unsupported, so a payload written
    /// before the domain existed never claims operations the authority may not
    /// have.
    fn default() -> Self {
        Self::unavailable()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendCapabilitySnapshot {
    pub schema_version: String,
    pub revision: u64,
    pub agent: DomainCapabilities,
    pub workspace: DomainCapabilities,
    pub file: DomainCapabilities,
    pub git: DomainCapabilities,
    pub terminal: DomainCapabilities,
    #[serde(default)]
    pub browser: DomainCapabilities,
    #[serde(default)]
    pub phone: DomainCapabilities,
    #[serde(default)]
    pub computer: DomainCapabilities,
    #[serde(default)]
    pub office: DomainCapabilities,
    pub management: DomainCapabilities,
    pub device: DomainCapabilities,
}

impl BackendCapabilitySnapshot {
    pub fn disconnected_v1() -> Self {
        let mut snapshot = Self::desktop_native_v1();
        snapshot.revision = 0;
        for domain in [
            &mut snapshot.agent,
            &mut snapshot.workspace,
            &mut snapshot.file,
            &mut snapshot.git,
            &mut snapshot.terminal,
            &mut snapshot.management,
            &mut snapshot.device,
        ] {
            domain.availability = CapabilityAvailability::Offline;
        }
        snapshot.browser = DomainCapabilities::unavailable();
        snapshot.phone = DomainCapabilities::unavailable();
        snapshot.computer = DomainCapabilities::unavailable();
        snapshot.office = DomainCapabilities::unavailable();
        snapshot
    }

    pub fn desktop_native_v1() -> Self {
        use BackendOperation::*;
        Self {
            schema_version: BACKEND_CAPABILITY_SCHEMA_VERSION.to_string(),
            revision: 1,
            agent: DomainCapabilities::available([
                AgentTeamRead,
                AgentTeamMutate,
                AgentSessionAccess,
                AgentSendMessageWithMentions,
                AgentTeamPresentation,
                AgentListSessions,
                AgentCreateSession,
                AgentOpenSession,
                AgentFetchTimeline,
                AgentFetchTimelineItem,
                AgentGetTimelineDisplaySettings,
                AgentGetComposerDraft,
                AgentSendMessage,
                AgentContinueTurn,
                AgentInterrupt,
                AgentResolveApproval,
                AgentRespondElicitation,
                AgentManageSession,
                AgentForkSession,
                AgentSwitchRuntime,
                AgentAuthRead,
                AgentAuthManage,
                AgentToolPreferences,
                AgentLocalHistory,
            ]),
            workspace: DomainCapabilities::available([
                WorkspaceList,
                WorkspaceOpen,
                WorkspaceTemporarySessionRoot,
                WorkspaceDelete,
            ]),
            file: DomainCapabilities::available([
                FileTree,
                FileSearch,
                FileRead,
                FileWrite,
                FileWriteBytes,
                FileMove,
                FileDelete,
                FileCreateDirectory,
                FileCopy,
            ]),
            git: DomainCapabilities::available([
                GitStatus,
                GitDiff,
                GitStage,
                GitUnstage,
                GitCommit,
                GitHistory,
                GitCommitDetail,
                GitBranchList,
                GitBranchMutate,
                GitApplyPatch,
                GitRevert,
                GitRemoteAction,
                GitStashRead,
                GitStashMutate,
                GitWorktreeRead,
                GitWorktreeCreate,
                GitWorktreeLifecycleMutate,
                GitWorktreeRenameBranch,
            ]),
            terminal: DomainCapabilities::available([
                TerminalList,
                TerminalCreate,
                TerminalAttach,
                TerminalInput,
                TerminalResize,
                TerminalClose,
            ]),
            browser: DomainCapabilities::available([
                BrowserAvailability,
                BrowserSessionList,
                BrowserSessionOpen,
                BrowserSessionSnapshot,
                BrowserTabCreate,
                BrowserTabClose,
                BrowserTabSelect,
                BrowserFrameSubscribe,
                BrowserInput,
                BrowserViewport,
                BrowserDialogResolve,
            ]),
            phone: DomainCapabilities::available([PhoneRead, PhoneControl, PhoneStream]),
            computer: DomainCapabilities::available([
                ComputerRead,
                ComputerControl,
                ComputerStream,
            ]),
            office: DomainCapabilities::available([OfficeRead, OfficeMutate]),
            management: DomainCapabilities::available([
                ManagementAgents,
                ManagementProfiles,
                ManagementProfileSelect,
                ManagementProviderProjectionRead,
                ManagementProviderProjectionMutate,
                ManagementProviderSecretMutate,
                ManagementProviderDisplayOrderRead,
                ManagementProviderDisplayOrderMutate,
                ManagementProviderProfileTest,
                ManagementProviderModelFetch,
                ManagementCapabilityRead,
                ManagementCapabilityProbe,
                ManagementMcpRead,
                ManagementMcpMutate,
                ManagementSkillsRead,
                ManagementSkillsMutate,
                ManagementPromptsRead,
                ManagementPromptsMutate,
                ManagementHooksRead,
                ManagementHooksMutate,
                ManagementScheduledRead,
                ManagementScheduledMutate,
                ManagementAutomationRead,
                ManagementAutomationMutate,
                ManagementRuntimeProbeRead,
                ManagementRuntimeProbeMutate,
                ManagementHealth,
                ManagementRelay,
                ManagementHelperAi,
                ManagementImChannels,
                ManagementComputeWorkers,
                ManagementModelRoutes,
                ManagementStorage,
                ManagementNetworkProxy,
                ManagementAgentUpdates,
            ]),
            device: DomainCapabilities::available([
                DevicePairing,
                DeviceLanPairing,
                DeviceZeroConfigLanPairing,
                DeviceList,
                DevicePairingPublications,
                DeviceConnectivity,
                DeviceRevoke,
                DeviceRename,
                DeviceRestore,
                DeviceDelete,
                DeviceAudit,
                RecoveryDiagnosticsExport,
                RecoveryBackupCreate,
                RecoveryBackupInspect,
                RecoveryBackupRestore,
            ]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_snapshot_exposes_eight_separate_domains() {
        let snapshot = BackendCapabilitySnapshot::desktop_native_v1();
        assert_eq!(snapshot.schema_version, BACKEND_CAPABILITY_SCHEMA_VERSION);
        assert!(
            snapshot
                .agent
                .supports(BackendOperation::AgentFetchTimeline)
        );
        assert!(snapshot.file.supports(BackendOperation::FileWrite));
        assert!(snapshot.device.supports(BackendOperation::DevicePairing));
        assert!(snapshot.git.supports(BackendOperation::GitWorktreeCreate));
        assert!(
            snapshot
                .git
                .supports(BackendOperation::GitWorktreeLifecycleMutate)
        );
        assert!(
            snapshot
                .browser
                .supports(BackendOperation::BrowserFrameSubscribe)
        );
        assert!(!snapshot.git.supports(BackendOperation::TerminalCreate));
        assert!(!snapshot.browser.supports(BackendOperation::TerminalCreate));
    }

    #[test]
    fn browser_domain_is_unsupported_while_disconnected_and_available_natively() {
        let native = BackendCapabilitySnapshot::desktop_native_v1();
        assert_eq!(
            native.browser.availability,
            CapabilityAvailability::Available
        );
        assert!(
            native
                .browser
                .supports(BackendOperation::BrowserSessionOpen)
        );
        assert!(native.browser.supports(BackendOperation::BrowserInput));

        let disconnected = BackendCapabilitySnapshot::disconnected_v1();
        assert_eq!(
            disconnected.browser.availability,
            CapabilityAvailability::Unsupported
        );
        assert!(
            !disconnected
                .browser
                .supports(BackendOperation::BrowserInput)
        );
        assert!(disconnected.browser.operations.is_empty());
        // Legacy payloads written before the browser domain existed decode with
        // the domain reported as unsupported rather than failing.
        let mut legacy_payload = serde_json::to_value(&native).expect("snapshot converts to JSON");
        legacy_payload
            .as_object_mut()
            .expect("snapshot is a JSON object")
            .remove("browser");
        let legacy: BackendCapabilitySnapshot =
            serde_json::from_value(legacy_payload).expect("legacy payloads still decode");
        assert_eq!(
            legacy.browser.availability,
            CapabilityAvailability::Unsupported
        );
    }

    #[test]
    fn capability_snapshot_round_trips_as_a_remote_safe_contract() {
        let snapshot = BackendCapabilitySnapshot::desktop_native_v1();
        let encoded = serde_json::to_string(&snapshot).expect("capability snapshot serializes");
        let decoded: BackendCapabilitySnapshot =
            serde_json::from_str(&encoded).expect("capability snapshot deserializes");

        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn permission_required_operations_stay_out_of_the_allowed_set() {
        let mut domain = DomainCapabilities::available([BackendOperation::FileRead]);
        domain
            .permission_required
            .insert(BackendOperation::FileWrite);

        assert!(domain.supports(BackendOperation::FileRead));
        assert!(!domain.supports(BackendOperation::FileWrite));
        assert!(domain.requires_permission(BackendOperation::FileWrite));
        assert!(!domain.requires_permission(BackendOperation::FileRead));

        let encoded = serde_json::to_string(&domain).expect("domain serializes");
        assert!(encoded.contains("permissionRequired"));
        let decoded: DomainCapabilities =
            serde_json::from_str(&encoded).expect("domain deserializes");
        assert_eq!(decoded, domain);

        let legacy: DomainCapabilities =
            serde_json::from_str(r#"{"availability":"available","operations":["file_read"]}"#)
                .expect("legacy payloads without the field still decode");
        assert!(legacy.permission_required.is_empty());
    }
}
