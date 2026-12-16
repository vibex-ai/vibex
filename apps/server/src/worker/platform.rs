//! The operating-system seam of the compute worker.
//!
//! The protocol and the job manifest name no OS primitive; everything that
//! differs between a Linux, macOS, or (later) Windows worker sits behind
//! [`WorkerPlatform`] and the `process`/`jobfs` modules. Process-tree spawn
//! and teardown exist for Unix only: a native Windows worker answers status
//! but refuses jobs (`compute_platform_unsupported`) until Phase 4.

use std::path::{Path, PathBuf};

/// What the worker needs to know about the host it runs on.
pub trait WorkerPlatform: Send + Sync {
    /// `std::env::consts::OS`-style name: `linux`, `macos`, `windows`.
    fn os(&self) -> String;
    /// `std::env::consts::ARCH`-style name: `x86_64`, `aarch64`.
    fn arch(&self) -> String;
    /// Shells a `command` string can run with, in preference order.
    fn shells(&self) -> Vec<String>;
    /// Logical CPUs, when the host reports them.
    fn cpus(&self) -> Option<u32>;
    /// Why this host cannot run jobs, if it cannot. Jobs need Unix process
    /// groups; native Windows workers come later (run the worker under WSL2).
    fn jobs_unsupported_reason(&self) -> Option<String> {
        (!cfg!(unix)).then(|| vibex_core::compute_codes::PLATFORM_UNSUPPORTED.to_string())
    }
}

/// The platform this process is running on.
#[derive(Debug, Clone, Copy, Default)]
pub struct HostPlatform;

impl WorkerPlatform for HostPlatform {
    fn os(&self) -> String {
        std::env::consts::OS.to_string()
    }

    fn arch(&self) -> String {
        std::env::consts::ARCH.to_string()
    }

    fn shells(&self) -> Vec<String> {
        let search_path = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
            .unwrap_or_default();
        available_shells(cfg!(windows), &search_path)
    }

    fn cpus(&self) -> Option<u32> {
        std::thread::available_parallelism()
            .ok()
            .and_then(|count| u32::try_from(count.get()).ok())
    }
}

/// The shells this host offers, probing `search_path` for each candidate.
///
/// POSIX hosts always offer `sh` (it is what `sh -c` resolves to even when
/// `PATH` is unusual); Windows hosts always offer `cmd`. Other shells are
/// listed only when an executable of that name is on the path.
fn available_shells(windows: bool, search_path: &[PathBuf]) -> Vec<String> {
    let (always, probed): (&str, &[&str]) = if windows {
        ("cmd", &["pwsh", "powershell"])
    } else {
        ("sh", &["bash", "zsh"])
    };
    let mut shells = Vec::new();
    if windows {
        shells.extend(
            probed
                .iter()
                .filter(|name| on_search_path(name, windows, search_path))
                .map(|name| (*name).to_string()),
        );
        shells.push(always.to_string());
    } else {
        shells.push(always.to_string());
        shells.extend(
            probed
                .iter()
                .filter(|name| on_search_path(name, windows, search_path))
                .map(|name| (*name).to_string()),
        );
    }
    shells
}

fn on_search_path(name: &str, windows: bool, search_path: &[PathBuf]) -> bool {
    search_path
        .iter()
        .any(|directory| is_executable_file(&executable_path(directory, name, windows)))
}

fn executable_path(directory: &Path, name: &str, windows: bool) -> PathBuf {
    if windows {
        directory.join(format!("{name}.exe"))
    } else {
        directory.join(name)
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "vibex-worker-platform-{label}-{}-{}",
            std::process::id(),
            vibex_core::unix_timestamp_ms()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn touch_executable(path: &Path) {
        std::fs::write(path, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn posix_hosts_always_offer_sh_and_list_probed_shells_in_order() {
        let bin = scratch_dir("posix");
        assert_eq!(
            available_shells(false, std::slice::from_ref(&bin)),
            vec!["sh"]
        );
        touch_executable(&bin.join("zsh"));
        touch_executable(&bin.join("bash"));
        assert_eq!(
            available_shells(false, std::slice::from_ref(&bin)),
            vec!["sh", "bash", "zsh"]
        );
        let _ = std::fs::remove_dir_all(bin);
    }

    #[test]
    fn windows_hosts_prefer_powershell_and_always_offer_cmd() {
        let bin = scratch_dir("windows");
        assert_eq!(
            available_shells(true, std::slice::from_ref(&bin)),
            vec!["cmd"]
        );
        touch_executable(&bin.join("pwsh.exe"));
        assert_eq!(
            available_shells(true, std::slice::from_ref(&bin)),
            vec!["pwsh", "cmd"]
        );
        let _ = std::fs::remove_dir_all(bin);
    }

    #[test]
    fn host_platform_reports_the_compiled_target() {
        let host = HostPlatform;
        assert_eq!(host.os(), std::env::consts::OS);
        assert_eq!(host.arch(), std::env::consts::ARCH);
        assert!(!host.shells().is_empty());
        assert!(host.cpus().is_some_and(|cpus| cpus > 0));
    }
}
