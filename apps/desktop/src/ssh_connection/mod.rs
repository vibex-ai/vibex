//! SSH connection profiles and their on-disk store.
//!
//! The profile is deliberately local to the desktop: it names the host, the
//! user, and the ports, but never carries a private key, password, pairing
//! code, or auth token.

pub mod artifact;
pub mod bootstrap;
pub mod command;
pub mod compat;
pub mod config;
pub mod console;
pub mod dev_artifact;
pub mod diagnostics;
pub mod effects;
pub mod environment;
pub mod error;
pub mod homes;
pub mod host_key;
pub mod install;
pub mod launch;
pub mod launchd;
pub mod pairing;
pub mod profile;
pub mod provisioning;
pub mod provisioning_run;
pub mod reconnect;
pub mod service;
pub mod supervisor;
#[cfg(test)]
mod test_support;
pub mod tunnel;
pub mod uninstall;
pub mod upgrade;
pub mod wsl;
pub mod wsl_profile;
pub mod wsl_provision;

pub use artifact::{
    ArtifactError, LocalArtifact, download_server_artifact, download_server_artifact_for_os,
    normalized_server_os, select_server_artifact, select_server_artifact_for_os, verify_file,
};
pub use command::{SshCommand, SshDestination, SshOutput};
pub use config::{
    SshDiscovery, SshEffectiveConfig, SshHostEntry, default_ssh_config_path,
    discover_default_hosts, discover_hosts, resolve_effective, resolve_effective_default,
};
pub use dev_artifact::DevArtifactError;
pub use effects::{SshProvisioningEffects, UploadProgressTracker};
pub use environment::{
    EnvironmentError, EnvironmentWarning, GlibcVersion, MIN_FREE_KB, MIN_GLIBC, PortState,
    RemoteArch, RemoteEnvironment, parse_probe_output, probe, probe_script,
};
pub use error::{SshFailure, SshFailureKind};
pub use host_key::{default_known_hosts_path, known_hosts_contains};
pub use install::{INSTALL_SCRIPT, InstallError, InstallOutcome, install_artifact};
pub use launch::{LaunchConfig, LaunchError, LaunchState, StartOutcome, start, write_env};
pub use pairing::{
    PAIRING_CODE_SCRIPT, PAIRING_SCHEMA_VERSION, PairingError, PairingOutcome, PairingPayload,
    claim_and_register, fetch_pairing_code, parse_pairing_payload,
};
pub use profile::{
    SCHEMA_VERSION, STORE_FILE_NAME, SshConnectionProfile, SshMacOsLifecycle, SshProfileStore,
    SshRuntimeChannel, SshUpgradePolicy,
};
pub use provisioning::{
    ProvisioningBegin, ProvisioningControlError, ProvisioningCoordinator, ProvisioningEvent,
    ProvisioningFailure, ProvisioningMachine, ProvisioningProgress, ProvisioningSnapshot,
    ProvisioningStatus, ProvisioningStep, ProvisioningUpdate,
};
pub use provisioning_run::{
    ProvisioningEffectError, ProvisioningEffects, ProvisioningRunOutcome, RunCancellation,
    run_provisioning, run_provisioning_with_updates,
};
pub use reconnect::{
    ReconnectBackoff, ReconnectContext, ReconnectError, ReconnectFailureAction, ReconnectPlan,
    ReconnectReason, ReconnectStage, failure_action,
};
pub use service::{ProvisioningService, ProvisioningServiceError, ProvisioningServiceEvent};
pub use supervisor::{
    DEFAULT_REMOTE_PORT, MAX_PORT_ATTEMPTS, PORT_SCRIPT, RemoteHomeConflictPolicy,
    RemoteHomeGateway, RemoteHomeInspection, RemoteHomeYieldOutcome, ServerStatus, StopOutcome,
    SupervisorError, candidate_remote_ports, ensure_remote_local_gateway, ensure_started,
    ensure_stopped, inspect_remote_home, parse_status, select_free_port, status, stop,
    takeover_remote_home,
};
pub use tunnel::{
    TunnelBackoff, TunnelError, TunnelProcess, TunnelSpec, TunnelState, TunnelSupervisor,
    select_local_port,
};
