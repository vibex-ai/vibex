//! Structured SSH failure cards.
//!
//! OpenSSH reports failures as text, and provisioning wraps that text in
//! several layers. This module maps the stable error codes to one actionable
//! card shape so the UI can offer the right next step instead of a bare
//! "connection failed". It never executes a recovery action itself.

use super::error::SshFailure;
use crate::locale;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshDiagnosticKind {
    MissingClient,
    MissingSshd,
    RemoteLoginDisabled,
    Authentication,
    HostKeyUnknown,
    HostKeyChanged,
    ConnectionRefused,
    Timeout,
    Dns,
    Permission,
    Disk,
    Glibc,
    Port,
    Start,
    Version,
    Tunnel,
    Pairing,
    Upgrade,
    /// The WSL transport itself: `wsl.exe` is missing, cannot start, or cannot
    /// list the distros. None of the SSH cards fit, and sending a WSL reader to
    /// "install an SSH server" is the wrong next step entirely.
    Wsl,
    Unknown,
}

impl SshDiagnosticKind {
    pub const fn code(self) -> &'static str {
        match self {
            Self::MissingClient => "missing_client",
            Self::MissingSshd => "missing_sshd",
            Self::RemoteLoginDisabled => "remote_login_disabled",
            Self::Authentication => "authentication",
            Self::HostKeyUnknown => "host_key_unknown",
            Self::HostKeyChanged => "host_key_changed",
            Self::ConnectionRefused => "connection_refused",
            Self::Timeout => "timeout",
            Self::Dns => "dns",
            Self::Permission => "permission",
            Self::Disk => "disk",
            Self::Glibc => "glibc",
            Self::Port => "port",
            Self::Start => "start",
            Self::Version => "version",
            Self::Tunnel => "tunnel",
            Self::Pairing => "pairing",
            Self::Upgrade => "upgrade",
            Self::Wsl => "wsl",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshDiagnosticAction {
    Retry,
    InstallClient,
    BootstrapSshd,
    EnableRemoteLogin,
    ReviewHostKey,
    CheckPermissions,
    CheckDisk,
    UpdateRuntime,
    UpdateVibex,
    CopyDiagnostics,
    CopyLogCommand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshDiagnostic {
    pub kind: SshDiagnosticKind,
    pub code: String,
    pub message: String,
    pub actions: Vec<SshDiagnosticAction>,
    pub host_key_fingerprints: Vec<String>,
    /// Short recovery instructions specific to the classified error.
    pub guidance: Option<String>,
    pub diagnostics: String,
    pub log_command: Option<String>,
}

/// Maps a stable code and its remote stderr tail to one card. `host_alias` and
/// `log_path` are optional because some failures happen before a profile is
/// resolved; when present they become part of the copyable diagnostics.
pub fn diagnose(
    code: &str,
    message: &str,
    stderr_tail: &str,
    host_alias: Option<&str>,
    log_path: Option<&str>,
) -> SshDiagnostic {
    diagnose_with_platform(code, message, stderr_tail, host_alias, log_path, None)
}

/// Like [`diagnose`], but uses a known remote OS to disambiguate a refused
/// connection. On macOS a closed port usually means Remote Login is off, while
/// on Linux it usually means sshd is not installed/running.
pub fn diagnose_with_platform(
    code: &str,
    message: &str,
    stderr_tail: &str,
    host_alias: Option<&str>,
    log_path: Option<&str>,
    remote_os: Option<&str>,
) -> SshDiagnostic {
    let kind = classify_with_platform(code, remote_os);
    let host_key_fingerprints = fingerprints(stderr_tail);
    let mut actions = match kind {
        SshDiagnosticKind::MissingClient => vec![
            SshDiagnosticAction::InstallClient,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::MissingSshd | SshDiagnosticKind::ConnectionRefused => vec![
            SshDiagnosticAction::BootstrapSshd,
            SshDiagnosticAction::Retry,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::RemoteLoginDisabled => vec![
            SshDiagnosticAction::EnableRemoteLogin,
            SshDiagnosticAction::Retry,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::Authentication => vec![
            SshDiagnosticAction::Retry,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::HostKeyUnknown | SshDiagnosticKind::HostKeyChanged => vec![
            SshDiagnosticAction::ReviewHostKey,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::Permission => vec![
            SshDiagnosticAction::CheckPermissions,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::Disk => vec![
            SshDiagnosticAction::CheckDisk,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::Glibc => vec![
            SshDiagnosticAction::UpdateRuntime,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::Port => vec![
            SshDiagnosticAction::Retry,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::Start
        | SshDiagnosticKind::Tunnel
        | SshDiagnosticKind::Pairing
        | SshDiagnosticKind::Wsl
        | SshDiagnosticKind::Unknown => vec![
            SshDiagnosticAction::Retry,
            SshDiagnosticAction::CopyDiagnostics,
            SshDiagnosticAction::CopyLogCommand,
        ],
        SshDiagnosticKind::Version => vec![
            SshDiagnosticAction::UpdateRuntime,
            SshDiagnosticAction::UpdateVibex,
            SshDiagnosticAction::CopyDiagnostics,
        ],
        SshDiagnosticKind::Upgrade => vec![
            SshDiagnosticAction::Retry,
            SshDiagnosticAction::CopyDiagnostics,
            SshDiagnosticAction::CopyLogCommand,
        ],
        SshDiagnosticKind::Timeout | SshDiagnosticKind::Dns => vec![
            SshDiagnosticAction::Retry,
            SshDiagnosticAction::CopyDiagnostics,
        ],
    };
    actions.dedup();

    // A refused connection to a host whose OS is not known yet (the first
    // connection) is as likely a Mac with Remote Login off as a Linux host
    // without sshd, so the card offers both ways forward.
    let os_unknown_refusal = code == "ssh_connection_refused" && remote_os.is_none();
    if os_unknown_refusal {
        actions.insert(1, SshDiagnosticAction::EnableRemoteLogin);
    }
    let guidance = match kind {
        _ if os_unknown_refusal => Some(locale::text(
            "Nothing accepted the SSH connection. On Linux, install and start an SSH server, or bootstrap it from the provider console. On a Mac, turn on System Settings → General → Sharing → Remote Login, or run `sudo systemsetup -setremotelogin on`.",
            "SSH 连接被拒绝。Linux 主机请安装并启动 SSH 服务，或通过云厂商控制台初始化；Mac 请开启 系统设置 → 通用 → 共享 → 远程登录，或运行 `sudo systemsetup -setremotelogin on`。",
            "SSH 連線被拒絕。Linux 主機請安裝並啟動 SSH 服務，或透過雲端供應商主控台初始化；Mac 請開啟 系統設定 → 一般 → 共享 → 遠端登入，或執行 `sudo systemsetup -setremotelogin on`。",
        )),
        SshDiagnosticKind::RemoteLoginDisabled => Some(locale::text(
            "On the Mac, open System Settings → General → Sharing → Remote Login, or run `sudo systemsetup -setremotelogin on`.",
            "在 Mac 上打开 系统设置 → 通用 → 共享 → 远程登录，或运行 `sudo systemsetup -setremotelogin on`。",
            "在 Mac 上開啟 系統設定 → 一般 → 共享 → 遠端登入，或執行 `sudo systemsetup -setremotelogin on`。",
        )),
        SshDiagnosticKind::MissingClient => Some(locale::text(
            "Install OpenSSH: `sudo apt install openssh-client` on Debian/Ubuntu, or `brew install openssh` on macOS.",
            "安装 OpenSSH：Debian/Ubuntu 运行 `sudo apt install openssh-client`，macOS 运行 `brew install openssh`。",
            "安裝 OpenSSH：Debian/Ubuntu 執行 `sudo apt install openssh-client`，macOS 執行 `brew install openssh`。",
        )),
        SshDiagnosticKind::MissingSshd | SshDiagnosticKind::ConnectionRefused => Some(locale::text(
            "Install and start an SSH server, or use the provider console to bootstrap it.",
            "安装并启动 SSH 服务，或通过云厂商控制台初始化。",
            "安裝並啟動 SSH 服務，或透過雲端供應商主控台初始化。",
        )),
        SshDiagnosticKind::Disk => Some(locale::text(
            "Free space under the remote home or install root, then retry.",
            "清理远端主目录或安装目录所在磁盘的空间，然后重试。",
            "清理遠端主目錄或安裝目錄所在磁碟的空間，然後重試。",
        )),
        SshDiagnosticKind::Permission => Some(locale::text(
            "Check ownership and write permission on the remote home and install root.",
            "检查远端主目录和安装目录的所有者与写权限。",
            "檢查遠端主目錄與安裝目錄的擁有者與寫入權限。",
        )),
        SshDiagnosticKind::Port => Some(locale::text(
            "Free the runtime port or retry so the next free port is selected.",
            "释放运行时端口，或重试以自动选择下一个空闲端口。",
            "釋放執行階段連接埠，或重試以自動選擇下一個空閒連接埠。",
        )),
        SshDiagnosticKind::Start if code == "ssh_runtime_home_locked" => Some(locale::text(
            "The selected runtime data directory is currently locked by another Vibex process on the remote host (for example, the remote Vibex desktop app). Quit Vibex on the remote host, or edit this connection to use another data directory, then retry.",
            "所选的运行时数据目录正被远端主机上的另一个 Vibex 进程（例如远端桌面端）占用。请先退出远端主机上的 Vibex，或在连接设置中改用其他数据目录后重试。",
            "所選的執行階段資料目錄正被遠端主機上的另一個 Vibex 處理程序（例如遠端桌面端）佔用。請先結束遠端主機上的 Vibex，或在連線設定中改用其他資料目錄後重試。",
        )),
        SshDiagnosticKind::Glibc => Some(locale::text(
            "The remote host's glibc is too old or missing for this server binary. Upgrade the remote OS/glibc or install a compatible Vibex server build.",
            "远端主机的 glibc 版本过低或缺失，无法运行当前服务端二进制。请升级远端系统/glibc，或使用兼容的 Vibex 服务端构建。",
            "遠端主機的 glibc 版本過舊或缺失，無法執行目前伺服器二進位檔。請升級遠端系統/glibc，或使用相容的 Vibex 伺服器建置。",
        )),
        SshDiagnosticKind::Wsl => Some(locale::text(
            "Vibex reaches WSL through `wsl.exe`, not SSH, so an sshd or a key is not the problem. Run `wsl --update` and `wsl -l -v` in a terminal: no distro listed means WSL itself is not installed or registered yet. Then retry; if the distro list works but the runtime does not start, reopen the dialog.",
            "Vibex 通过 `wsl.exe` 访问 WSL，不走 SSH，因此问题不在 sshd 或密钥。请在终端运行 `wsl --update` 和 `wsl -l -v`：列不出任何发行版说明 WSL 本身尚未安装或注册。然后重试；若发行版列表正常但运行时仍无法启动，请重新打开该对话框。",
            "Vibex 透過 `wsl.exe` 存取 WSL，不走 SSH，因此問題不在 sshd 或金鑰。請在終端機執行 `wsl --update` 和 `wsl -l -v`：列不出任何發行版表示 WSL 本身尚未安裝或註冊。然後重試；若發行版清單正常但執行階段仍無法啟動，請重新開啟該對話方塊。",
        )),
        _ => None,
    }
    .map(str::to_string);
    let log_command = log_path.zip(host_alias).map(|(path, alias)| {
        if kind == SshDiagnosticKind::Wsl {
            format!("wsl.exe -d {alias} -- tail -n 200 '{path}'")
        } else {
            format!("ssh {alias} 'tail -n 200 {path}'")
        }
    });
    let mut diagnostics = format!("code: {code}\nmessage: {message}\n");
    if let Some(alias) = host_alias {
        diagnostics.push_str(&format!("host: {alias}\n"));
    }
    if let Some(path) = log_path {
        diagnostics.push_str(&format!("log: {path}\n"));
    }
    if !host_key_fingerprints.is_empty() {
        diagnostics.push_str(&format!(
            "host-key-fingerprints: {}\n",
            host_key_fingerprints.join(", ")
        ));
    }
    if !stderr_tail.is_empty() {
        diagnostics.push_str("stderr:\n");
        diagnostics.push_str(stderr_tail);
        if !stderr_tail.ends_with('\n') {
            diagnostics.push('\n');
        }
    }
    if let Some(command) = &log_command {
        diagnostics.push_str(&format!("log-command: {command}\n"));
    }

    SshDiagnostic {
        kind,
        code: code.to_string(),
        message: message.to_string(),
        actions,
        host_key_fingerprints,
        guidance,
        diagnostics,
        log_command,
    }
}

pub fn classify_with_platform(code: &str, remote_os: Option<&str>) -> SshDiagnosticKind {
    if code == "ssh_connection_refused" && remote_os.is_some_and(is_macos) {
        return SshDiagnosticKind::RemoteLoginDisabled;
    }
    classify(code)
}

fn is_macos(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "macos" | "mac" | "osx" | "darwin"
    )
}

pub fn classify(code: &str) -> SshDiagnosticKind {
    match code {
        "ssh_client_missing" | "ssh_spawn_failed" => SshDiagnosticKind::MissingClient,
        "ssh_auth_failed" | "ssh_auth_passphrase_required" => SshDiagnosticKind::Authentication,
        "ssh_host_key_unknown" => SshDiagnosticKind::HostKeyUnknown,
        "ssh_host_key_changed" => SshDiagnosticKind::HostKeyChanged,
        "ssh_connection_refused" => SshDiagnosticKind::MissingSshd,
        "ssh_timeout" => SshDiagnosticKind::Timeout,
        "ssh_dns_failed" => SshDiagnosticKind::Dns,
        "ssh_permission_denied" | "ssh_environment_home_not_writable" => {
            SshDiagnosticKind::Permission
        }
        "ssh_environment_disk_low" => SshDiagnosticKind::Disk,
        "ssh_environment_glibc_too_old" | "ssh_environment_missing_glibc" => {
            SshDiagnosticKind::Glibc
        }
        "ssh_environment_port_busy" | "ssh_launch_port_invalid" => SshDiagnosticKind::Port,
        "ssh_launch_failed"
        | "ssh_launch_unexpected"
        | "ssh_runtime_start_failed"
        | "ssh_runtime_health_timeout"
        | "ssh_runtime_port_conflict"
        | "ssh_runtime_home_locked"
        | "ssh_runtime_still_running" => SshDiagnosticKind::Start,
        "ssh_upgrade_incompatible" | "ssh_environment_arch_unsupported" => {
            SshDiagnosticKind::Version
        }
        code if code.starts_with("ssh_tunnel") => SshDiagnosticKind::Tunnel,
        code if code.starts_with("ssh_pairing") || code.starts_with("remote_") => {
            SshDiagnosticKind::Pairing
        }
        code if code.starts_with("ssh_upgrade") => SshDiagnosticKind::Upgrade,
        code if code.starts_with("ssh_install_") || code.starts_with("ssh_uninstall_") => {
            SshDiagnosticKind::Start
        }
        // Every WSL code names the same transport, so one card covers the
        // missing exe, a spawn that failed, a list that never answered and one
        // that exited non-zero. Falling through to Unknown used to offer
        // "install an SSH server" for a runtime that has no SSH hop at all.
        code if code.starts_with("wsl_") => SshDiagnosticKind::Wsl,
        _ => SshDiagnosticKind::Unknown,
    }
}

/// OpenSSH prints host fingerprints as `SHA256:<base64>` tokens. Keep them in
/// order and dedupe; a changed-key message normally carries old and new.
fn fingerprints(stderr: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for token in stderr.split_whitespace() {
        let token = token.trim_matches(|character: char| {
            matches!(character, '(' | ')' | ',' | '.' | ';' | ':' | '\'' | '"')
        });
        if token.starts_with("SHA256:") && !found.iter().any(|value| value == token) {
            found.push(token.to_string());
        }
    }
    found
}

/// Convenience for a classified `SshFailure`.
pub fn diagnose_failure(
    failure: &SshFailure,
    host_alias: Option<&str>,
    log_path: Option<&str>,
) -> SshDiagnostic {
    diagnose(
        failure.code(),
        &failure.message,
        &failure.stderr_tail,
        host_alias,
        log_path,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authentication_offers_retry_and_copy() {
        let card = diagnose(
            "ssh_auth_failed",
            "SSH authentication failed",
            "",
            None,
            None,
        );
        assert_eq!(card.kind, SshDiagnosticKind::Authentication);
        assert!(card.actions.contains(&SshDiagnosticAction::Retry));
        assert!(card.actions.contains(&SshDiagnosticAction::CopyDiagnostics));
        assert!(card.diagnostics.contains("ssh_auth_failed"));
    }

    #[test]
    fn a_changed_host_key_extracts_both_fingerprints() {
        let stderr = "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\n\
Old key fingerprint is SHA256:oldOldOldOldOld.\n\
New key fingerprint is SHA256:newNewNewNewNew.\n";
        let card = diagnose(
            "ssh_host_key_changed",
            "the host key changed since the last connection",
            stderr,
            Some("build-box"),
            Some("/home/dev/.local/state/vibex/server/server.log"),
        );
        assert_eq!(card.kind, SshDiagnosticKind::HostKeyChanged);
        assert_eq!(card.host_key_fingerprints.len(), 2);
        assert!(card.host_key_fingerprints[0].starts_with("SHA256:old"));
        assert!(card.diagnostics.contains("host: build-box"));
        assert!(
            card.log_command
                .as_deref()
                .unwrap()
                .contains("ssh build-box")
        );
    }

    #[test]
    fn disk_permission_and_client_errors_get_specific_actions() {
        assert!(
            diagnose("ssh_environment_disk_low", "low disk", "", None, None)
                .actions
                .contains(&SshDiagnosticAction::CheckDisk)
        );
        assert!(
            diagnose(
                "ssh_environment_home_not_writable",
                "read-only",
                "",
                None,
                None
            )
            .actions
            .contains(&SshDiagnosticAction::CheckPermissions)
        );
        assert!(
            diagnose("ssh_client_missing", "no ssh", "", None, None)
                .actions
                .contains(&SshDiagnosticAction::InstallClient)
        );
    }

    #[test]
    fn connection_refused_points_at_bootstrap_and_retry() {
        let card = diagnose("ssh_connection_refused", "refused", "", None, None);
        assert_eq!(card.kind, SshDiagnosticKind::MissingSshd);
        assert!(card.actions.contains(&SshDiagnosticAction::BootstrapSshd));
        assert!(card.actions.contains(&SshDiagnosticAction::Retry));
    }

    #[test]
    fn a_known_macos_host_classifies_a_refused_connection_as_remote_login() {
        let card = diagnose_with_platform(
            "ssh_connection_refused",
            "refused",
            "",
            Some("mac-mini"),
            None,
            Some("macOS"),
        );
        assert_eq!(card.kind, SshDiagnosticKind::RemoteLoginDisabled);
        assert!(
            card.actions
                .contains(&SshDiagnosticAction::EnableRemoteLogin)
        );
        assert!(!card.actions.contains(&SshDiagnosticAction::BootstrapSshd));

        let linux = diagnose_with_platform(
            "ssh_connection_refused",
            "refused",
            "",
            Some("build-box"),
            None,
            Some("linux"),
        );
        assert_eq!(linux.kind, SshDiagnosticKind::MissingSshd);
        assert!(
            !linux
                .actions
                .contains(&SshDiagnosticAction::EnableRemoteLogin),
            "a known Linux host is not pointed at Remote Login"
        );
    }

    #[test]
    fn a_refusal_before_the_os_is_known_offers_sshd_and_remote_login() {
        let card = diagnose(
            "ssh_connection_refused",
            "refused",
            "",
            Some("new-box"),
            None,
        );
        assert_eq!(card.kind, SshDiagnosticKind::MissingSshd);
        assert_eq!(
            card.actions[..3],
            [
                SshDiagnosticAction::BootstrapSshd,
                SshDiagnosticAction::EnableRemoteLogin,
                SshDiagnosticAction::Retry,
            ]
        );
        // The command is the same in every locale, so this holds whichever
        // locale another test left the process in.
        let guidance = card.guidance.expect("the card explains both cases");
        assert!(guidance.contains("SSH"));
        assert!(guidance.contains("sudo systemsetup -setremotelogin on"));
    }

    #[test]
    fn unknown_codes_still_have_a_retry_and_log_escape_hatch() {
        let card = diagnose("something_new", "unexpected", "detail", None, None);
        assert_eq!(card.kind, SshDiagnosticKind::Unknown);
        assert!(card.actions.contains(&SshDiagnosticAction::Retry));
        assert!(card.actions.contains(&SshDiagnosticAction::CopyLogCommand));
    }

    /// A WSL failure is not an SSH failure, and the card must not pretend it is.
    ///
    /// Every `wsl_*` code used to fall through to `Unknown`, which offers Retry
    /// and a log command but no explanation — and the nearest advice in the
    /// product was the SSH cards' "install an SSH server", for a transport that
    /// has no SSH hop at all.
    #[test]
    fn wsl_failures_get_their_own_card_and_never_ssh_advice() {
        for code in [
            "wsl_missing",
            "wsl_list_spawn_failed",
            "wsl_exec_failed",
            "wsl_list_timeout",
            "wsl_exec_refused",
            "wsl_probe_invalid",
        ] {
            let card = diagnose(code, "wsl.exe could not list distros", "", None, None);
            assert_eq!(
                card.kind,
                SshDiagnosticKind::Wsl,
                "{code} must classify as the WSL transport"
            );
            assert_eq!(card.kind.code(), "wsl");
            assert!(card.actions.contains(&SshDiagnosticAction::Retry));
            assert!(
                !card.actions.contains(&SshDiagnosticAction::BootstrapSshd),
                "{code} must not offer to install an SSH server"
            );
            assert!(
                !card.actions.contains(&SshDiagnosticAction::InstallClient),
                "{code} must not offer to install an SSH client"
            );
            let guidance = card.guidance.expect("the card explains the WSL transport");
            assert!(guidance.contains("wsl.exe") || guidance.contains("wsl --"));
            assert!(guidance.contains("wsl -l -v"));
        }
    }

    #[test]
    fn an_authentication_card_keeps_the_openssh_sentence_in_its_diagnostics() {
        let card = diagnose(
            "ssh_auth_failed",
            "SSH authentication failed: dev@10.0.0.5: Permission denied (publickey).",
            "Load key \"/home/dev/.ssh/id_ed25519\": incorrect passphrase supplied to decrypt private key",
            Some("build-box"),
            None,
        );
        assert_eq!(card.kind, SshDiagnosticKind::Authentication);
        assert!(card.diagnostics.contains("incorrect passphrase"));
        assert!(card.diagnostics.contains("host: build-box"));
    }

    #[test]
    fn glibc_diagnostic_provides_recovery_guidance() {
        let card = diagnose(
            "ssh_environment_glibc_too_old",
            "glibc 2.28 is older than required",
            "",
            Some("legacy-box"),
            None,
        );
        assert_eq!(card.kind, SshDiagnosticKind::Glibc);
        assert!(
            card.guidance
                .as_deref()
                .is_some_and(|g| g.contains("glibc"))
        );
    }

    #[test]
    fn wsl_diagnostic_formats_wsl_log_command_instead_of_ssh() {
        let card = diagnose(
            "wsl_exec_failed",
            "wsl runtime failed",
            "",
            Some("Ubuntu-24.04"),
            Some("/home/dev/.local/state/vibex/server/server.log"),
        );
        assert_eq!(card.kind, SshDiagnosticKind::Wsl);
        let cmd = card.log_command.expect("wsl log command should be built");
        assert!(cmd.starts_with("wsl.exe -d Ubuntu-24.04 -- tail -n 200 "));
        assert!(!cmd.starts_with("ssh "));
    }

    #[test]
    fn home_locked_diagnostic_classifies_as_start_with_guidance() {
        let card = diagnose(
            "ssh_runtime_home_locked",
            "the selected remote runtime data directory is already in use",
            "",
            Some("mac"),
            Some("/Users/dev/.local/state/vibex/server/server.log"),
        );
        assert_eq!(card.kind, SshDiagnosticKind::Start);
        assert!(card.guidance.as_deref().is_some_and(|g| !g.is_empty()));
        assert!(card.actions.contains(&SshDiagnosticAction::Retry));
    }
}
