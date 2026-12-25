//! Debug and unsigned preview local server artifact override.
//!
//! Provisioning normally resolves the headless runtime through the signed
//! release manifest, which needs `VIBEX_UPDATE_PUBLIC_KEY` embedded at compile
//! time. Only the release workflow injects that key, so a `dev:desktop` or
//! locally built `preview` desktop answers every provisioning attempt with
//! `app_update_verification_key_unavailable` and the Remote instances feature
//! cannot be exercised while developing or testing preview builds.
//!
//! A debug build or an unsigned preview build therefore accepts a locally built
//! tarball instead:
//!
//! ```text
//! VIBEX_DEV_SERVER_ARTIFACT=target/dev-server-artifacts/vibex-server-0.1.9-linux-x86_64.tar.gz
//! ```
//!
//! The file is the same shape the release ships — a gzipped tar whose only
//! top-level entry is `vibex-server` — so the remote install script and the
//! upgrade transaction run unmodified. Its size and SHA-256 are computed from
//! the file, which is what the installer verifies; there is no signature to
//! check because the artifact never left this machine.
//!
//! RC, Stable, and any signed build carrying `VIBEX_UPDATE_PUBLIC_KEY` compile
//! this override out: `from_environment` always answers `None` there, so a
//! signed or official release desktop can only ever follow the signed manifest.

use std::cmp::Ordering;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use semver::Version;
use sha2::{Digest as _, Sha256};

use super::artifact::{LocalArtifact, normalized_server_os};
use super::environment::RemoteArch;

/// Path to a locally built `vibex-server` tarball, or a directory containing
/// per-target tarballs (`vibex-server-<version>-<os>-<arch>.tar.gz`).
pub const ARTIFACT_ENV: &str = "VIBEX_DEV_SERVER_ARTIFACT";
/// Version to install this tarball as, when the file name does not carry one.
pub const VERSION_ENV: &str = "VIBEX_DEV_SERVER_VERSION";
/// The WSL-only spelling this hook shipped with, kept working.
const LEGACY_ARTIFACT_ENV: &str = "VIBEX_WSL_E2E_ARTIFACT";
const LEGACY_VERSION_ENV: &str = "VIBEX_WSL_E2E_VERSION";
const CHANNEL_ENV: &str = "VIBEX_CHANNEL";
const TARBALL_PREFIX: &str = "vibex-server-";
const MAX_VERSION_CHARS: usize = 64;
pub(super) const MAX_SERVER_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;

/// Opens a local server artifact tarball once (`O_NONBLOCK` on Linux/macOS,
/// allowing symlinks to regular build artifacts while rejecting directories
/// and FIFOs) and bounds reads to `max_bytes`.
pub(super) fn read_server_tarball_bounded(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let path_meta = fs::metadata(path)?;
    if !path_meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "server artifact is not a regular file",
        ));
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0004);
    }

    let file = match options.open(path) {
        Ok(file) => file,
        #[cfg(target_os = "linux")]
        Err(error) if error.raw_os_error() == Some(libc::EISDIR) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "server artifact is not a regular file",
            ));
        }
        #[cfg(target_os = "macos")]
        Err(error) if error.raw_os_error() == Some(21) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "server artifact is not a regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::IsADirectory => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "server artifact is not a regular file",
            ));
        }
        Err(error) => return Err(error),
    };

    let fd_meta = file.metadata()?;
    if !fd_meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "server artifact is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (fd_meta.dev(), fd_meta.ino()) != (path_meta.dev(), path_meta.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "server artifact changed during open",
            ));
        }
    }
    if fd_meta.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("server artifact exceeds maximum size of {max_bytes} bytes"),
        ));
    }

    let initial_cap =
        usize::try_from(fd_meta.len().min(max_bytes).min(4 * 1024 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if (bytes.len() as u64) > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("server artifact exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    Ok(bytes)
}

pub(super) fn read_server_tarball(path: &Path) -> io::Result<Vec<u8>> {
    read_server_tarball_bounded(path, MAX_SERVER_ARTIFACT_BYTES)
}

const fn eq_ignore_ascii_case(left: &str, right: &str) -> bool {
    let left = left.as_bytes();
    let right = right.as_bytes();
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if !left[index].eq_ignore_ascii_case(&right[index]) {
            return false;
        }
        index += 1;
    }
    true
}

const fn has_verification_key(update_public_key: Option<&str>) -> bool {
    match update_public_key {
        Some(key) => !key.trim_ascii().is_empty(),
        None => false,
    }
}

/// Whether a build with these compile-time parameters may accept a local
/// server tarball override.
///
/// Debug builds always allow it, and unsigned preview builds (packaged with
/// `VIBEX_CHANNEL=preview` or unpackaged local `--release` builds without an
/// embedded verification key) allow it too. RC, Stable, and any signed release
/// carrying `VIBEX_UPDATE_PUBLIC_KEY` compile the override out so the signed
/// manifest remains the only authority.
const fn allows_compile_time_override(
    debug_assertions: bool,
    packaged_channel: Option<&str>,
    update_public_key: Option<&str>,
) -> bool {
    if debug_assertions {
        return true;
    }
    if has_verification_key(update_public_key) {
        return false;
    }
    match packaged_channel {
        None => true,
        Some(channel) => eq_ignore_ascii_case(channel.trim_ascii(), "preview"),
    }
}

const ALLOW_LOCAL_ARTIFACT_OVERRIDE: bool = allows_compile_time_override(
    cfg!(debug_assertions),
    option_env!("VIBEX_CHANNEL"),
    option_env!("VIBEX_UPDATE_PUBLIC_KEY"),
);

/// Full policy check including the runtime `VIBEX_CHANNEL` variable when an
/// unpackaged `--release` binary was built without a compile-time channel.
fn allows_override(
    debug_assertions: bool,
    packaged_channel: Option<&str>,
    runtime_channel: Option<&str>,
    update_public_key: Option<&str>,
) -> bool {
    if !allows_compile_time_override(debug_assertions, packaged_channel, update_public_key) {
        return false;
    }
    if debug_assertions || packaged_channel.is_some() {
        return true;
    }
    match runtime_channel
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None => true,
        Some(channel) => channel.eq_ignore_ascii_case("preview"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevArtifactError {
    pub code: &'static str,
    pub message: String,
}

impl DevArtifactError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for DevArtifactError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for DevArtifactError {}

/// The artifact a debug or unsigned preview build should install, when one was
/// requested.
///
/// `os` is the remote host's OS (`linux`, `macos`, or `Darwin`); `arch` is the
/// remote CPU architecture. `fallback_version` is the desktop's own version,
/// used when neither the environment nor the file name names one. RC, Stable,
/// and signed builds carrying `VIBEX_UPDATE_PUBLIC_KEY` never read the override
/// and always answer `Ok(None)`.
pub fn from_environment(
    os: &str,
    arch: RemoteArch,
    fallback_version: &str,
) -> Result<Option<LocalArtifact>, DevArtifactError> {
    if !ALLOW_LOCAL_ARTIFACT_OVERRIDE {
        return Ok(None);
    }
    if !allows_override(
        cfg!(debug_assertions),
        option_env!("VIBEX_CHANNEL"),
        environment_value(CHANNEL_ENV).as_deref(),
        option_env!("VIBEX_UPDATE_PUBLIC_KEY"),
    ) {
        return Ok(None);
    }
    resolve(
        environment_value(ARTIFACT_ENV),
        environment_value(VERSION_ENV),
        environment_value(LEGACY_ARTIFACT_ENV),
        environment_value(LEGACY_VERSION_ENV),
        fallback_version,
        os,
        arch,
    )
}

/// The resolution rule, with the environment already read.
///
/// Split out so "no variable set means the signed manifest" and the legacy
/// alias are both testable: a test that set process environment variables would
/// race every other test in this binary.
fn resolve(
    artifact: Option<String>,
    version: Option<String>,
    legacy_artifact: Option<String>,
    legacy_version: Option<String>,
    fallback_version: &str,
    os: &str,
    arch: RemoteArch,
) -> Result<Option<LocalArtifact>, DevArtifactError> {
    let Some(path) = artifact.or(legacy_artifact) else {
        return Ok(None);
    };
    let version = version.or(legacy_version);
    from_path(
        Path::new(&path),
        version.as_deref(),
        fallback_version,
        os,
        arch,
    )
    .map(Some)
}

/// Builds a [`LocalArtifact`] from a tarball file or directory on disk,
/// validating that the target OS and architecture match the remote host before
/// computing its digest.
///
/// Split from [`from_environment`] so the resolution rules are testable
/// without touching the process environment.
pub fn from_path(
    path: &Path,
    version: Option<&str>,
    fallback_version: &str,
    os: &str,
    arch: RemoteArch,
) -> Result<LocalArtifact, DevArtifactError> {
    let target_os = normalized_server_os(os);
    let metadata = fs::metadata(path).map_err(|error| {
        DevArtifactError::new(
            "ssh_dev_artifact_unreadable",
            format!(
                "{ARTIFACT_ENV} could not be read at {}: {error}",
                path.display()
            ),
        )
    })?;
    if metadata.is_dir() {
        let selected = select_from_directory(path, version, target_os, arch)?;
        return from_file(&selected, version, fallback_version, target_os, arch);
    }
    from_file(path, version, fallback_version, target_os, arch)
}

fn from_file(
    path: &Path,
    version: Option<&str>,
    fallback_version: &str,
    target_os: &'static str,
    arch: RemoteArch,
) -> Result<LocalArtifact, DevArtifactError> {
    validate_file_target(path, target_os, arch)?;
    let bytes = read_server_tarball(path).map_err(|error| {
        DevArtifactError::new(
            "ssh_dev_artifact_unreadable",
            format!(
                "{ARTIFACT_ENV} could not be read at {}: {error}",
                path.display()
            ),
        )
    })?;
    if bytes.is_empty() {
        return Err(DevArtifactError::new(
            "ssh_dev_artifact_empty",
            format!("{ARTIFACT_ENV} names an empty file"),
        ));
    }
    let version = resolve_version(path, version, fallback_version)?;
    Ok(LocalArtifact {
        path: path.to_path_buf(),
        version,
        arch,
        size: bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(&bytes)),
    })
}

fn validate_file_target(
    path: &Path,
    target_os: &'static str,
    target_arch: RemoteArch,
) -> Result<(), DevArtifactError> {
    let Some(parsed) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(parse_file_name)
    else {
        return Ok(());
    };
    let os_mismatch = parsed.os.is_some_and(|file_os| file_os != target_os);
    let arch_mismatch = parsed.arch != target_arch;
    if !os_mismatch && !arch_mismatch {
        return Ok(());
    }
    let found_target = match parsed.os {
        Some(file_os) => format_target(file_os, parsed.arch),
        None => parsed.arch.as_str().to_string(),
    };
    let expected_target = format_target(target_os, target_arch);
    Err(DevArtifactError::new(
        "ssh_dev_artifact_target_mismatch",
        format!(
            "{ARTIFACT_ENV} points to a {found_target} tarball ({}), but the remote host requires {expected_target}; provide a matching tarball or point {ARTIFACT_ENV} to a directory containing per-target tarballs",
            path.display(),
        ),
    ))
}

fn select_from_directory(
    dir: &Path,
    explicit_version: Option<&str>,
    target_os: &'static str,
    target_arch: RemoteArch,
) -> Result<PathBuf, DevArtifactError> {
    let wanted_version = explicit_version
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let entries = fs::read_dir(dir).map_err(|error| {
        DevArtifactError::new(
            "ssh_dev_artifact_unreadable",
            format!(
                "{ARTIFACT_ENV} directory could not be read at {}: {error}",
                dir.display()
            ),
        )
    })?;
    let mut candidates: Vec<(bool, ParsedFileName, String, PathBuf)> = Vec::new();
    let mut found_names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        let Some(parsed) = parse_file_name(&name) else {
            continue;
        };
        found_names.push(name.clone());
        if parsed.arch != target_arch {
            continue;
        }
        let exact_os = match parsed.os {
            Some(file_os) if file_os == target_os => true,
            None if target_os == "linux" => false,
            _ => continue,
        };
        if let Some(wanted) = wanted_version
            && parsed.version != wanted
        {
            continue;
        }
        candidates.push((exact_os, parsed, name, path));
    }
    candidates.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| compare_versions(&right.1.version, &left.1.version))
            .then_with(|| right.2.cmp(&left.2))
    });
    if let Some((_, _, _, path)) = candidates.into_iter().next() {
        return Ok(path);
    }
    found_names.sort();
    let expected_target = format_target(target_os, target_arch);
    let version_suffix = wanted_version
        .map(|value| format!(" version {value}"))
        .unwrap_or_default();
    let found_summary = if found_names.is_empty() {
        "no vibex-server tarballs found".to_string()
    } else {
        format!("found: {}", found_names.join(", "))
    };
    Err(DevArtifactError::new(
        "ssh_dev_artifact_target_mismatch",
        format!(
            "{ARTIFACT_ENV} directory {} has no server tarball for {expected_target}{version_suffix} ({found_summary})",
            dir.display(),
        ),
    ))
}

fn compare_versions(left: &str, right: &str) -> Ordering {
    match (Version::parse(left), Version::parse(right)) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        (Ok(_), Err(_)) => Ordering::Greater,
        (Err(_), Ok(_)) => Ordering::Less,
        (Err(_), Err(_)) => left.cmp(right),
    }
}

fn format_target(os: &str, arch: RemoteArch) -> String {
    let arch_name = match (os, arch) {
        ("macos", RemoteArch::Aarch64) => "arm64",
        (_, RemoteArch::Aarch64) => "aarch64",
        (_, RemoteArch::X86_64) => "x86_64",
    };
    format!("{os}/{arch_name}")
}

/// Precedence: explicit override, then the file name, then the build version.
///
/// The file name is the packaged shape (`vibex-server-<version>-linux-<arch>.tar.gz`
/// or the WSL cache's `vibex-server-<version>-<arch>.tar.gz`), so pointing the
/// variable at a tarball is normally enough.
fn resolve_version(
    path: &Path,
    explicit: Option<&str>,
    fallback_version: &str,
) -> Result<String, DevArtifactError> {
    let candidate = explicit
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(parse_file_name)
                .map(|parsed| parsed.version)
        })
        .unwrap_or_else(|| fallback_version.to_string());
    if !is_safe_version(&candidate) {
        return Err(DevArtifactError::new(
            "ssh_dev_artifact_version_invalid",
            format!("{VERSION_ENV} is not a version the installer accepts: {candidate:?}"),
        ));
    }
    Ok(candidate)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedFileName {
    version: String,
    os: Option<&'static str>,
    arch: RemoteArch,
}

/// `vibex-server-<version>-<os>-<arch>.tar.gz` and
/// `vibex-server-<version>-<arch>.tar.gz` both name their version and target in
/// the file name; the release tarball and the WSL cache file are the two shapes.
fn parse_file_name(name: &str) -> Option<ParsedFileName> {
    let rest = name.strip_prefix(TARBALL_PREFIX)?;
    let rest = rest
        .strip_suffix(".tar.gz")
        .or_else(|| rest.strip_suffix(".tgz"))?;
    let (before_arch, arch_token) = rest.rsplit_once('-')?;
    let arch = parse_arch_token(arch_token)?;
    let (version, os) =
        if let Some(stripped) = strip_suffix_ignore_ascii_case(before_arch, "-linux") {
            (stripped, Some("linux"))
        } else if let Some(stripped) = strip_suffix_ignore_ascii_case(before_arch, "-macos")
            .or_else(|| strip_suffix_ignore_ascii_case(before_arch, "-darwin"))
        {
            (stripped, Some("macos"))
        } else {
            (before_arch, None)
        };
    if version.is_empty() {
        return None;
    }
    Some(ParsedFileName {
        version: version.to_string(),
        os,
        arch,
    })
}

fn parse_arch_token(token: &str) -> Option<RemoteArch> {
    if token.eq_ignore_ascii_case("x86_64") || token.eq_ignore_ascii_case("amd64") {
        Some(RemoteArch::X86_64)
    } else if token.eq_ignore_ascii_case("aarch64") || token.eq_ignore_ascii_case("arm64") {
        Some(RemoteArch::Aarch64)
    } else {
        None
    }
}

fn strip_suffix_ignore_ascii_case<'a>(value: &'a str, suffix: &str) -> Option<&'a str> {
    let prefix_len = value.len().checked_sub(suffix.len())?;
    let (prefix, tail) = value.split_at_checked(prefix_len)?;
    tail.eq_ignore_ascii_case(suffix).then_some(prefix)
}

fn is_safe_version(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_VERSION_CHARS
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
}

fn environment_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_artifact(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_tarball_on_disk_becomes_a_verifiable_local_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_artifact(
            dir.path(),
            "vibex-server-0.1.9-linux-x86_64.tar.gz",
            b"tarball",
        );

        let artifact = from_path(&path, None, "0.1.9", "linux", RemoteArch::X86_64).unwrap();

        assert_eq!(artifact.path, path);
        assert_eq!(artifact.version, "0.1.9");
        assert_eq!(artifact.size, 7);
        assert_eq!(
            artifact.sha256,
            format!("{:x}", Sha256::digest(b"tarball")),
            "the installer verifies this digest, so it has to describe the bytes"
        );
        assert_eq!(artifact.arch, RemoteArch::X86_64);
    }

    #[test]
    fn the_version_comes_from_the_file_name_when_nothing_overrides_it() {
        let dir = tempfile::tempdir().unwrap();
        for (name, os, arch, expected) in [
            (
                "vibex-server-0.2.0-linux-aarch64.tar.gz",
                "linux",
                RemoteArch::Aarch64,
                "0.2.0",
            ),
            (
                "vibex-server-0.1.0-rc.8-linux-x86_64.tar.gz",
                "linux",
                RemoteArch::X86_64,
                "0.1.0-rc.8",
            ),
            (
                "vibex-server-0.1.0-rc.8-x86_64.tar.gz",
                "linux",
                RemoteArch::X86_64,
                "0.1.0-rc.8",
            ),
            (
                "vibex-server-0.1.9-macos-arm64.tar.gz",
                "macos",
                RemoteArch::Aarch64,
                "0.1.9",
            ),
            (
                "vibex-server-0.1.10-macos-aarch64.tar.gz",
                "Darwin",
                RemoteArch::Aarch64,
                "0.1.10",
            ),
        ] {
            let path = write_artifact(dir.path(), name, b"tarball");
            let artifact = from_path(&path, None, "9.9.9", os, arch).unwrap();
            assert_eq!(artifact.version, expected, "{name} should name {expected}");
        }
    }

    #[test]
    fn an_explicit_version_wins_over_the_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_artifact(
            dir.path(),
            "vibex-server-0.1.9-linux-x86_64.tar.gz",
            b"tarball",
        );

        let artifact =
            from_path(&path, Some("0.2.0"), "0.1.9", "linux", RemoteArch::X86_64).unwrap();

        assert_eq!(artifact.version, "0.2.0");
    }

    #[test]
    fn a_renamed_tarball_falls_back_to_the_build_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_artifact(dir.path(), "vibex-server.tar.gz", b"tarball");

        let artifact = from_path(&path, None, "0.1.9", "linux", RemoteArch::X86_64).unwrap();

        assert_eq!(artifact.version, "0.1.9");
    }

    #[test]
    fn an_unusable_version_is_rejected_before_the_install_starts() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_artifact(
            dir.path(),
            "vibex-server-0.1.9-linux-x86_64.tar.gz",
            b"tarball",
        );

        let error = from_path(
            &path,
            Some("../escape"),
            "0.1.9",
            "linux",
            RemoteArch::X86_64,
        )
        .unwrap_err();

        assert_eq!(error.code, "ssh_dev_artifact_version_invalid");
    }

    #[test]
    fn a_missing_file_names_the_variable_that_pointed_at_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent.tar.gz");

        let error = from_path(&path, None, "0.1.9", "linux", RemoteArch::X86_64).unwrap_err();

        assert_eq!(error.code, "ssh_dev_artifact_unreadable");
        assert!(
            error.message.contains(ARTIFACT_ENV),
            "the message has to name the variable so the reader knows what to fix: {}",
            error.message
        );
    }

    #[test]
    fn an_empty_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_artifact(dir.path(), "vibex-server-0.1.9-linux-x86_64.tar.gz", b"");

        let error = from_path(&path, None, "0.1.9", "linux", RemoteArch::X86_64).unwrap_err();

        assert_eq!(error.code, "ssh_dev_artifact_empty");
    }

    #[test]
    fn a_tarball_for_the_wrong_os_or_arch_is_refused_before_upload() {
        let dir = tempfile::tempdir().unwrap();
        let linux_x86 = write_artifact(
            dir.path(),
            "vibex-server-0.1.10-linux-x86_64.tar.gz",
            b"tarball",
        );

        let mac_error =
            from_path(&linux_x86, None, "0.1.10", "Darwin", RemoteArch::Aarch64).unwrap_err();
        assert_eq!(mac_error.code, "ssh_dev_artifact_target_mismatch");
        assert!(
            mac_error.message.contains("linux/x86_64") && mac_error.message.contains("macos/arm64"),
            "the mismatch error should name both the tarball and remote targets: {}",
            mac_error.message
        );

        let arch_error =
            from_path(&linux_x86, None, "0.1.10", "linux", RemoteArch::Aarch64).unwrap_err();
        assert_eq!(arch_error.code, "ssh_dev_artifact_target_mismatch");
        assert!(
            arch_error.message.contains("linux/x86_64")
                && arch_error.message.contains("linux/aarch64"),
            "{}",
            arch_error.message
        );

        let mac_arm = write_artifact(
            dir.path(),
            "vibex-server-0.1.10-macos-arm64.tar.gz",
            b"tarball",
        );
        let linux_error =
            from_path(&mac_arm, None, "0.1.10", "linux", RemoteArch::Aarch64).unwrap_err();
        assert_eq!(linux_error.code, "ssh_dev_artifact_target_mismatch");
        assert!(
            linux_error.message.contains("macos/arm64")
                && linux_error.message.contains("linux/aarch64"),
            "{}",
            linux_error.message
        );
    }

    #[test]
    fn a_directory_selects_the_matching_target_and_highest_version() {
        let dir = tempfile::tempdir().unwrap();
        let linux_x86 = write_artifact(
            dir.path(),
            "vibex-server-0.1.10-linux-x86_64.tar.gz",
            b"linux-new",
        );
        write_artifact(
            dir.path(),
            "vibex-server-0.1.9-linux-x86_64.tar.gz",
            b"linux-old",
        );
        let mac_arm = write_artifact(
            dir.path(),
            "vibex-server-0.1.10-macos-arm64.tar.gz",
            b"mac-arm",
        );

        let selected_linux =
            from_path(dir.path(), None, "0.1.10", "linux", RemoteArch::X86_64).unwrap();
        assert_eq!(selected_linux.path, linux_x86);
        assert_eq!(selected_linux.version, "0.1.10");

        let selected_mac =
            from_path(dir.path(), None, "0.1.10", "Darwin", RemoteArch::Aarch64).unwrap();
        assert_eq!(selected_mac.path, mac_arm);
        assert_eq!(selected_mac.version, "0.1.10");

        let selected_pinned = from_path(
            dir.path(),
            Some("0.1.9"),
            "0.1.10",
            "linux",
            RemoteArch::X86_64,
        )
        .unwrap();
        assert_eq!(selected_pinned.version, "0.1.9");

        let missing =
            from_path(dir.path(), None, "0.1.10", "macos", RemoteArch::X86_64).unwrap_err();
        assert_eq!(missing.code, "ssh_dev_artifact_target_mismatch");
        assert!(
            missing.message.contains("macos/x86_64"),
            "{}",
            missing.message
        );
    }

    #[test]
    fn the_environment_names_are_the_documented_ones() {
        assert_eq!(ARTIFACT_ENV, "VIBEX_DEV_SERVER_ARTIFACT");
        assert_eq!(VERSION_ENV, "VIBEX_DEV_SERVER_VERSION");
    }

    #[test]
    fn no_variable_set_means_the_signed_manifest() {
        let resolved =
            resolve(None, None, None, None, "0.1.9", "linux", RemoteArch::X86_64).unwrap();

        assert!(
            resolved.is_none(),
            "an unset override must leave the release path untouched"
        );
    }

    #[test]
    fn the_wsl_spelling_still_resolves_the_same_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_artifact(
            dir.path(),
            "vibex-server-0.1.0-rc.8-linux-x86_64.tar.gz",
            b"tar",
        );

        let resolved = resolve(
            None,
            None,
            Some(path.display().to_string()),
            Some("0.1.0-rc.8".to_string()),
            "0.1.9",
            "linux",
            RemoteArch::X86_64,
        )
        .unwrap()
        .expect("the legacy variable still points at an artifact");

        assert_eq!(resolved.version, "0.1.0-rc.8");
        assert_eq!(resolved.sha256.len(), 64);
    }

    #[test]
    fn the_documented_variable_wins_over_the_legacy_one() {
        let dir = tempfile::tempdir().unwrap();
        let documented =
            write_artifact(dir.path(), "vibex-server-0.2.0-linux-x86_64.tar.gz", b"new");
        let legacy = write_artifact(
            dir.path(),
            "vibex-server-0.1.0-rc.8-linux-x86_64.tar.gz",
            b"old",
        );

        let resolved = resolve(
            Some(documented.display().to_string()),
            None,
            Some(legacy.display().to_string()),
            None,
            "0.1.9",
            "linux",
            RemoteArch::X86_64,
        )
        .unwrap()
        .unwrap();

        assert_eq!(resolved.path, documented);
        assert_eq!(resolved.version, "0.2.0");
    }

    #[test]
    fn debug_and_unsigned_preview_builds_allow_the_local_override() {
        assert!(allows_compile_time_override(true, None, None));
        assert!(allows_compile_time_override(
            true,
            Some("stable"),
            Some("key")
        ));
        assert!(allows_compile_time_override(false, Some("preview"), None));
        assert!(allows_compile_time_override(false, Some(" PREVIEW "), None));
        assert!(allows_compile_time_override(
            false,
            Some("preview"),
            Some("  ")
        ));
        assert!(allows_compile_time_override(false, None, None));

        assert!(allows_override(false, Some("preview"), None, None));
        assert!(allows_override(
            false,
            Some("preview"),
            Some("preview"),
            None
        ));
        assert!(allows_override(false, None, None, None));
        assert!(allows_override(false, None, Some("preview"), None));
        assert!(allows_override(false, None, Some("  "), None));
    }

    #[test]
    fn rc_stable_and_signed_release_builds_never_allow_the_local_override() {
        assert!(!allows_compile_time_override(false, Some("rc"), None));
        assert!(!allows_compile_time_override(false, Some("stable"), None));
        assert!(!allows_compile_time_override(false, Some("RC"), None));
        assert!(!allows_compile_time_override(false, Some("STABLE"), None));
        assert!(!allows_compile_time_override(false, Some("nightly"), None));
        assert!(!allows_compile_time_override(
            false,
            Some("preview"),
            Some("dGVzdC1wdWJsaWMta2V5")
        ));
        assert!(!allows_compile_time_override(
            false,
            None,
            Some("dGVzdC1wdWJsaWMta2V5")
        ));

        assert!(!allows_override(false, Some("rc"), Some("preview"), None));
        assert!(!allows_override(
            false,
            Some("stable"),
            Some("preview"),
            None
        ));
        assert!(!allows_override(
            false,
            Some("preview"),
            Some("preview"),
            Some("dGVzdC1wdWJsaWMta2V5")
        ));
        assert!(!allows_override(false, None, Some("rc"), None));
        assert!(!allows_override(false, None, Some("stable"), None));
    }

    #[test]
    fn tarball_reader_bounds_size_allows_regular_symlinks_and_rejects_dirs_and_fifos() {
        let dir = tempfile::tempdir().unwrap();
        let regular = write_artifact(
            dir.path(),
            "vibex-server-0.1.9-linux-x86_64.tar.gz",
            b"tarball-payload",
        );

        assert_eq!(read_server_tarball(&regular).unwrap(), b"tarball-payload");
        assert!(read_server_tarball_bounded(&regular, 4).is_err());

        // Directory is rejected by the bounded tarball reader.
        let subdir = dir.path().join("subdir.tar.gz");
        fs::create_dir(&subdir).unwrap();
        assert!(read_server_tarball(&subdir).is_err());

        // Oversized (> 512 MiB) sparse tarball is rejected without slurping.
        let huge = dir
            .path()
            .join("vibex-server-0.1.9-linux-x86_64-huge.tar.gz");
        let huge_file = fs::File::create(&huge).unwrap();
        huge_file.set_len(MAX_SERVER_ARTIFACT_BYTES + 1).unwrap();
        assert!(read_server_tarball(&huge).is_err());
        let err = from_path(&huge, None, "0.1.9", "linux", RemoteArch::X86_64).unwrap_err();
        assert_eq!(err.code, "ssh_dev_artifact_unreadable");

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            use std::process::Command;

            // Symlink to a regular build artifact MUST succeed.
            let link = dir
                .path()
                .join("vibex-server-0.1.9-linux-x86_64-link.tar.gz");
            symlink(&regular, &link).unwrap();
            let artifact = from_path(&link, None, "0.1.9", "linux", RemoteArch::X86_64).unwrap();
            assert_eq!(artifact.size, b"tarball-payload".len() as u64);

            // FIFO must be rejected immediately without blocking.
            let fifo = dir.path().join("vibex-server-0.1.9-linux-x86_64.fifo");
            assert!(
                Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(read_server_tarball(&fifo).is_err());
            let err = from_path(&fifo, None, "0.1.9", "linux", RemoteArch::X86_64).unwrap_err();
            assert_eq!(err.code, "ssh_dev_artifact_unreadable");
        }
    }
}
