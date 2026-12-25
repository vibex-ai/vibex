//! Forge CLI integration and platform-neutral provider registry (`vibex-forge`).

pub mod cli_runner;
pub mod error;
pub mod forgejo;
pub mod github;
pub mod github_app;
pub mod gitlab;
pub mod provider;
pub mod rate_limit;
pub mod redaction;
pub mod remote;

use std::sync::Arc;

use vibex_core::ForgeKind;

pub use cli_runner::{CliOutput, CliRequest, CliRunner, MockCliRunner, TokioCliRunner};
pub use error::{ForgeError, ForgeResult};
pub use forgejo::ForgejoForgeProvider;
pub use github::{GhForgeProvider, MIN_GH_VERSION};
pub use github_app::{
    GitHubAppClient, GitHubAppInstallationInfo, GitHubAppMetadata, GitHubAppTokenCache,
    MintedInstallationToken, StewardGitEnvSpec, build_steward_git_identity_env,
    decode_pem_rsa_key_pair, format_git_credential_helper_command, github_api_base_url,
    github_app_noreply_email, parse_github_credential_repo_path,
    read_git_remote_url_from_workspace, sign_github_app_jwt,
};
pub use gitlab::GlabForgeProvider;
pub use provider::{
    ChangeRequestProvider, CiRunProvider, ForgeCallContext, ForgeProvider, ForgeRegistry,
    IssueProvider, ProjectBoardProvider, ReleaseProvider, RemoteWriteOutcome,
};
pub use rate_limit::{RateLimitBreaker, detect_rate_limit_signal};
pub use redaction::{
    DEFAULT_LOG_TAIL_MAX_BYTES, OP_MARKER_PREFIX, OP_MARKER_SUFFIX, RedactionResult,
    append_op_marker, build_op_marker, classify_ci_failure, ensure_closes_issue, extract_op_marker,
    redact_and_tail_log, redact_text,
};
pub use remote::{
    discover_repo_conventions, infer_forge_kind, match_codeowners, normalize_forge_host,
    parse_git_remote_v, parse_remote_url, read_default_ssh_config, resolve_ssh_hostname,
    select_preferred_remote,
};

/// Builds a `ForgeRegistry` populated with GitHub (`gh`), GitLab (`glab`),
/// Forgejo (`tea`), and Gitea (`tea`) providers sharing one runner and rate-limit breaker.
pub fn build_default_registry(
    runner: Arc<dyn CliRunner>,
    breaker: Arc<RateLimitBreaker>,
) -> ForgeRegistry {
    let mut registry = ForgeRegistry::new();
    registry.register(Arc::new(GhForgeProvider::new(
        runner.clone(),
        breaker.clone(),
    )));
    registry.register(Arc::new(GlabForgeProvider::new(
        runner.clone(),
        breaker.clone(),
    )));
    registry.register(Arc::new(ForgejoForgeProvider::new(
        ForgeKind::Forgejo,
        runner.clone(),
        breaker.clone(),
    )));
    registry.register(Arc::new(ForgejoForgeProvider::new(
        ForgeKind::Gitea,
        runner,
        breaker,
    )));
    registry
}
