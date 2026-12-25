//! Materializes `@openma/deepseek-harness-acp`'s standalone `@deepseek-ai/dsh`
//! runtime during managed installation.
//!
//! `@openma/deepseek-harness-acp` 0.4.43+ moved its `dsh-runtime.tgz` archive
//! out of `vendor/` into the companion npm package
//! `@openma/deepseek-harness-acp-runtime` and expects `--prefetch-runtime` to
//! download and unpack it into `dsh-acp`'s cache directory. Upstream invokes
//! `tar.x(..., { strict: true })` without filtering `SymbolicLink` entries, and
//! `dsh-runtime.tgz` contains POSIX symlinks under `node_modules/.bin/*`. On
//! Windows without elevation or Developer Mode, creating those symlinks fails
//! with `EPERM`, aborting managed installation with `agent_npm_setup_failed`.
//! Upstream's Node `fetch()` also bypasses Vibex's configured system/custom
//! network proxy.
//!
//! Materializing the runtime through [`AgentInstallService`] downloads the
//! pinned runtime package via Vibex's proxy-aware cached HTTP client, verifies
//! both npm SRI integrity and the pinned archive SHA-256, unpacks regular files
//! and directories while skipping symlinks (using extended-length paths on
//! Windows), installs optional platform-matched native packages best-effort,
//! and drops the `.dsh-acp-runtime` marker so `--prefetch-runtime` and
//! subsequent adapter launches reuse the cache immediately.

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use base64::Engine as _;
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha384, Sha512};
use vibex_core::{AgentManagedInstallActivity, AgentManagedInstallStage, VibexError, VibexResult};

use super::{
    AgentInstallService, DEEPSEEK_HARNESS_ACP_PACKAGE, DOWNLOAD_MAX_BYTES, ExtractProgressCallback,
    InstallProgressReporter, NPM_REGISTRY_BASE_URL, StagingGuard, TEMP_COUNTER,
    extract_tar_gz_strip, extract_tar_gz_with_progress, open_archive, package_directory,
    remove_path, safe_relative_path, sha256_file, storage_error,
    validate_canonical_npm_tarball_source, validate_npm_version, validate_safe_segment,
    validate_sha256, write_private_file,
};

const DEFAULT_RUNTIME_PACKAGE: &str = "@openma/deepseek-harness-acp-runtime";
const RUNTIME_MARKER: &str = ".dsh-acp-runtime";
const EXTERNAL_PACKAGE_STRIP_COMPONENTS: usize = 1;
const MAX_DEEPSEEK_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_DEEPSEEK_PACK_DECOMPRESSED_BYTES: u64 = DOWNLOAD_MAX_BYTES * 2 + 16 * 1024 * 1024;
const MAX_DEEPSEEK_PACK_ARCHIVE_ENTRIES: usize = 4_096;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeepSeekHarnessRuntimeMetadata {
    archive: String,
    dsh: String,
    sha256: String,
    #[serde(default)]
    runtime_package: Option<DeepSeekHarnessRuntimePackage>,
    #[serde(default)]
    external_packages: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct DeepSeekHarnessRuntimePackage {
    name: String,
    version: String,
}

#[derive(Debug, Clone, Deserialize)]
struct DeepSeekHarnessExternalPackage {
    version: String,
    #[serde(default)]
    integrity: Option<String>,
    #[serde(default)]
    os: Option<Vec<String>>,
    #[serde(default)]
    cpu: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct DeepSeekHarnessEmbeddedManifest {
    dsh: Option<String>,
    sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MinimalPackageManifest {
    version: Option<String>,
}

impl AgentInstallService {
    /// Pre-materializes `@openma/deepseek-harness-acp`'s pinned standalone
    /// runtime when `vendor/runtime.json` is present.
    ///
    /// If a future adapter release removes `vendor/runtime.json`, this returns
    /// `Ok(())` so `run_trusted_npm_setup` can fall back to the adapter's own
    /// `--prefetch-runtime` command.
    pub(super) async fn prepare_deepseek_harness_runtime(
        &self,
        staging: &Path,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<()> {
        let package_root = package_directory(staging, DEEPSEEK_HARNESS_ACP_PACKAGE)?;
        let metadata_path = package_root.join("vendor").join("runtime.json");
        if !metadata_path.is_file() {
            return Ok(());
        }

        let metadata = read_runtime_metadata(&metadata_path)?;
        let archive_rel =
            safe_relative_path(&metadata.archive, "DeepSeek Harness runtime archive")?;
        validate_safe_segment(&metadata.dsh, "DeepSeek Harness runtime version")?;
        let expected_sha256 = validate_sha256(&metadata.sha256)?;

        let cache_root = deepseek_harness_cache_root()?;
        let dir_name = runtime_cache_dir_name(&metadata.dsh, &expected_sha256);
        let target = cache_root.join(&dir_name);
        if is_runtime_materialized(&target) {
            return Ok(());
        }

        let _guard = self
            .acquire_operation(format!("shared:deepseek-harness-runtime:{dir_name}"))
            .await;
        if is_runtime_materialized(&target) {
            return Ok(());
        }

        let (archive_path, _pack_staging_guard) = self
            .acquire_runtime_archive(
                &package_root,
                &metadata,
                &archive_rel,
                &expected_sha256,
                progress,
            )
            .await?;

        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::ExtractingAndVerifying,
                AgentManagedInstallActivity::ExtractingAndVerifying,
            );
        }
        fs::create_dir_all(&cache_root).map_err(|error| {
            storage_error(
                "agent_deepseek_runtime_cache_create_failed",
                "DeepSeek Harness runtime cache directory could not be created",
                error,
            )
        })?;
        let extract_dir = cache_root.join(format!(
            ".extract-vibex-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&extract_dir).map_err(|error| {
            storage_error(
                "agent_deepseek_runtime_extract_dir_failed",
                "DeepSeek Harness runtime extraction directory could not be created",
                error,
            )
        })?;
        let mut extract_guard = StagingGuard::new(extract_dir.clone());

        let archive_for_extract = archive_path.clone();
        let expected_sha256_for_extract = expected_sha256.clone();
        let extract_dir_for_task = extract_dir.clone();
        let extract_progress = progress.map(|reporter| {
            reporter.extract_callback(
                AgentManagedInstallStage::ExtractingAndVerifying,
                AgentManagedInstallActivity::ExtractingAndVerifying,
            )
        });
        tokio::task::spawn_blocking(move || {
            extract_runtime_archive_to_staging(
                &archive_for_extract,
                &expected_sha256_for_extract,
                &extract_dir_for_task,
                extract_progress,
            )
        })
        .await
        .map_err(|error| {
            VibexError::process(
                "agent_deepseek_runtime_extract_task_failed",
                "DeepSeek Harness runtime extraction task failed",
            )
            .with_diagnostic("error", error.to_string())
        })??;

        self.install_deepseek_harness_external_packages(&metadata, &extract_dir)
            .await;

        if publish_materialized_runtime(&extract_dir, &target, &metadata.dsh)? {
            extract_guard.disarm();
        }
        Ok(())
    }

    async fn acquire_runtime_archive(
        &self,
        package_root: &Path,
        metadata: &DeepSeekHarnessRuntimeMetadata,
        archive_rel: &Path,
        expected_sha256: &str,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<(PathBuf, Option<StagingGuard>)> {
        if let Some(local) = env_non_empty_path("DSH_ACP_RUNTIME_TARBALL") {
            if !local.is_file() {
                return Err(VibexError::validation(
                    "agent_deepseek_runtime_tarball_missing",
                    "DSH_ACP_RUNTIME_TARBALL did not point to an existing archive",
                ));
            }
            return Ok((local, None));
        }

        let in_tree = package_root.join("vendor").join(archive_rel);
        if in_tree.is_file() {
            return Ok((in_tree, None));
        }

        if let Some(pack) = env_non_empty_path("DSH_ACP_RUNTIME_PACK") {
            return self
                .acquire_runtime_archive_from_pack(
                    &pack,
                    archive_rel,
                    &metadata.dsh,
                    expected_sha256,
                )
                .await;
        }

        let (pkg_name, pkg_version) = resolve_runtime_package_identity(package_root, metadata)?;
        let runtime_meta = self.fetch_npm_metadata(&pkg_name, &pkg_version).await?;
        let tarball_url = runtime_meta.dist.tarball.as_deref().ok_or_else(|| {
            VibexError::validation(
                "agent_npm_tarball_missing",
                "DeepSeek Harness runtime package metadata has no tarball source",
            )
        })?;
        let pack_path = self
            .download_verified_with_progress(
                tarball_url,
                None,
                progress.map(|reporter| {
                    (
                        reporter,
                        AgentManagedInstallStage::DownloadingPackage,
                        AgentManagedInstallActivity::DownloadingPackage,
                    )
                }),
            )
            .await?;
        if let Some(integrity) = runtime_meta.dist.integrity.clone() {
            let verify_path = pack_path.clone();
            tokio::task::spawn_blocking(move || {
                verify_file_sri_integrity(&verify_path, &integrity)
            })
            .await
            .map_err(|error| {
                VibexError::process(
                    "agent_deepseek_runtime_verify_task_failed",
                    "DeepSeek Harness runtime integrity verification task failed",
                )
                .with_diagnostic("error", error.to_string())
            })??;
        }

        self.acquire_runtime_archive_from_pack(
            &pack_path,
            archive_rel,
            &metadata.dsh,
            expected_sha256,
        )
        .await
    }

    async fn acquire_runtime_archive_from_pack(
        &self,
        pack: &Path,
        archive_rel: &Path,
        expected_dsh: &str,
        expected_sha256: &str,
    ) -> VibexResult<(PathBuf, Option<StagingGuard>)> {
        if pack.join("package.json").is_file() {
            let direct = pack.join(archive_rel);
            if !direct.is_file() {
                return Err(VibexError::validation(
                    "agent_deepseek_runtime_pack_missing_archive",
                    "DeepSeek Harness runtime package directory did not contain the pinned archive",
                ));
            }
            let manifest = pack.join("runtime.json");
            match crate::bounded_fs::read_regular_file_to_string_nofollow_bounded(
                &manifest,
                MAX_DEEPSEEK_MANIFEST_BYTES,
            ) {
                Ok(raw) => verify_embedded_manifest(&raw, expected_dsh, expected_sha256)?,
                Err(crate::bounded_fs::BoundedReadError::NotFound(_)) => {}
                Err(error) => {
                    return Err(storage_error(
                        "agent_deepseek_runtime_manifest_read_failed",
                        "DeepSeek Harness runtime manifest could not be read",
                        error,
                    ));
                }
            }
            return Ok((direct, None));
        }
        if !pack.is_file() {
            return Err(VibexError::validation(
                "agent_deepseek_runtime_pack_missing",
                "DeepSeek Harness runtime package did not exist",
            ));
        }

        let cache_dir = self.root.join("cache/downloads");
        fs::create_dir_all(&cache_dir).map_err(|error| {
            storage_error(
                "agent_download_cache_create_failed",
                "Agent download cache could not be created",
                error,
            )
        })?;
        let staging = cache_dir.join(format!(
            ".dsh-pack-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&staging).map_err(|error| {
            storage_error(
                "agent_deepseek_runtime_pack_staging_failed",
                "DeepSeek Harness runtime staging directory could not be created",
                error,
            )
        })?;
        let guard = StagingGuard::new(staging.clone());

        let pack_owned = pack.to_path_buf();
        let archive_rel_owned = archive_rel.to_path_buf();
        let expected_dsh_owned = expected_dsh.to_string();
        let expected_sha256_owned = expected_sha256.to_string();
        let staging_owned = staging.clone();
        let archive = tokio::task::spawn_blocking(move || {
            extract_runtime_archive_from_pack(
                &pack_owned,
                &archive_rel_owned,
                &expected_dsh_owned,
                &expected_sha256_owned,
                &staging_owned,
            )
        })
        .await
        .map_err(|error| {
            VibexError::process(
                "agent_deepseek_runtime_pack_task_failed",
                "DeepSeek Harness runtime package extraction task failed",
            )
            .with_diagnostic("error", error.to_string())
        })??;

        Ok((archive, Some(guard)))
    }

    async fn install_deepseek_harness_external_packages(
        &self,
        metadata: &DeepSeekHarnessRuntimeMetadata,
        runtime_root: &Path,
    ) {
        let Some((node_os, node_cpu)) = current_node_platform() else {
            return;
        };
        for (name, raw_entry) in &metadata.external_packages {
            let Ok(pkg) =
                serde_json::from_value::<DeepSeekHarnessExternalPackage>(raw_entry.clone())
            else {
                tracing::warn!(
                    target: "vibex_desktop",
                    package = %name,
                    "Skipping DeepSeek Harness external package without structured platform metadata"
                );
                continue;
            };
            if !external_package_matches_platform(&pkg, node_os, node_cpu) {
                continue;
            }
            if let Err(error) = self
                .install_deepseek_harness_external_package(name, &pkg, runtime_root)
                .await
            {
                tracing::warn!(
                    target: "vibex_desktop",
                    package = %name,
                    version = %pkg.version,
                    error_code = %error.code,
                    error = %error.message,
                    "Optional DeepSeek Harness native package could not be installed; continuing"
                );
            }
        }
    }

    async fn install_deepseek_harness_external_package(
        &self,
        name: &str,
        pkg: &DeepSeekHarnessExternalPackage,
        runtime_root: &Path,
    ) -> VibexResult<()> {
        validate_npm_package_name(name)?;
        validate_npm_version(&pkg.version, "DeepSeek Harness external package version")?;
        let tarball_url = npm_tarball_url(name, &pkg.version);
        validate_canonical_npm_tarball_source(&tarball_url, name, &pkg.version)?;

        let tarball_path = self.download_verified(&tarball_url, None).await?;
        let destination = runtime_root.join(package_directory(Path::new(""), name)?);
        let integrity = pkg.integrity.clone();
        let expected_version = pkg.version.clone();
        let destination_for_task = destination.clone();
        let result = tokio::task::spawn_blocking(move || {
            install_external_package_from_tarball(
                &tarball_path,
                integrity.as_deref(),
                &expected_version,
                &destination_for_task,
            )
        })
        .await
        .map_err(|error| {
            VibexError::process(
                "agent_deepseek_external_package_task_failed",
                "DeepSeek Harness external package extraction task failed",
            )
            .with_diagnostic("error", error.to_string())
        })?;

        if let Err(error) = result {
            let _ = remove_path(&destination);
            return Err(error);
        }
        Ok(())
    }
}

fn read_runtime_metadata(path: &Path) -> VibexResult<DeepSeekHarnessRuntimeMetadata> {
    let raw =
        crate::bounded_fs::read_regular_file_nofollow_bounded(path, MAX_DEEPSEEK_MANIFEST_BYTES)
            .map_err(|error| {
                storage_error(
                    "agent_deepseek_runtime_metadata_read_failed",
                    "DeepSeek Harness runtime metadata could not be read",
                    error,
                )
            })?;
    serde_json::from_slice(&raw).map_err(|error| {
        VibexError::validation(
            "agent_deepseek_runtime_metadata_invalid",
            "DeepSeek Harness runtime metadata was invalid",
        )
        .with_diagnostic("error", error.to_string())
    })
}

fn resolve_runtime_package_identity(
    package_root: &Path,
    metadata: &DeepSeekHarnessRuntimeMetadata,
) -> VibexResult<(String, String)> {
    let (name, version) = if let Some(runtime_package) = metadata.runtime_package.as_ref() {
        (
            runtime_package.name.clone(),
            runtime_package.version.clone(),
        )
    } else {
        let manifest_path = package_root.join("package.json");
        let manifest: MinimalPackageManifest =
            crate::bounded_fs::read_regular_file_nofollow_bounded(
                &manifest_path,
                MAX_DEEPSEEK_MANIFEST_BYTES,
            )
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_deepseek_runtime_package_version_missing",
                    "DeepSeek Harness runtime package version was missing",
                )
            })?;
        let version = manifest.version.ok_or_else(|| {
            VibexError::validation(
                "agent_deepseek_runtime_package_version_missing",
                "DeepSeek Harness runtime package version was missing",
            )
        })?;
        (DEFAULT_RUNTIME_PACKAGE.to_string(), version)
    };
    validate_npm_package_name(&name)?;
    validate_npm_version(&version, "DeepSeek Harness runtime package version")?;
    Ok((name, version))
}

fn validate_npm_package_name(name: &str) -> VibexResult<()> {
    let valid_chars = !name.is_empty()
        && !name.contains("..")
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '@' | '/' | '-' | '_' | '.')
        });
    let valid_structure = if let Some(rest) = name.strip_prefix('@') {
        rest.split_once('/')
            .is_some_and(|(scope, pkg)| !scope.is_empty() && !pkg.is_empty() && !pkg.contains('/'))
    } else {
        !name.contains('@') && !name.contains('/')
    };
    if !valid_chars || !valid_structure {
        return Err(VibexError::validation(
            "agent_npm_package_name_invalid",
            "npm package name was invalid",
        ));
    }
    Ok(())
}

fn npm_tarball_url(name: &str, version: &str) -> String {
    let bare = name.rsplit('/').next().unwrap_or(name);
    format!("{NPM_REGISTRY_BASE_URL}/{name}/-/{bare}-{version}.tgz")
}

fn runtime_cache_dir_name(dsh: &str, sha256: &str) -> String {
    format!("{dsh}-{}", &sha256[..12])
}

fn is_runtime_materialized(target: &Path) -> bool {
    target.join(RUNTIME_MARKER).is_file()
}

fn env_non_empty_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn deepseek_harness_cache_root() -> VibexResult<PathBuf> {
    resolve_cache_root_from_env(|key| env::var_os(key), cfg!(windows)).ok_or_else(|| {
        VibexError::validation(
            "agent_deepseek_runtime_cache_root_unavailable",
            "DeepSeek Harness runtime cache directory could not be determined",
        )
    })
}

fn resolve_cache_root_from_env(
    lookup: impl Fn(&str) -> Option<OsString>,
    is_windows: bool,
) -> Option<PathBuf> {
    let non_empty = |key: &str| {
        lookup(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(explicit) = non_empty("DSH_ACP_CACHE_DIR") {
        return Some(explicit);
    }
    if is_windows && let Some(local_app_data) = non_empty("LOCALAPPDATA") {
        return Some(local_app_data.join("dsh-acp"));
    }
    if let Some(xdg) = non_empty("XDG_CACHE_HOME") {
        return Some(xdg.join("dsh-acp"));
    }
    let home = non_empty("HOME").or_else(|| non_empty("USERPROFILE"))?;
    Some(home.join(".cache").join("dsh-acp"))
}

fn current_node_platform() -> Option<(&'static str, &'static str)> {
    let node_os = match env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        "linux" => "linux",
        _ => return None,
    };
    let node_cpu = match super::effective_host_arch() {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        _ => return None,
    };
    Some((node_os, node_cpu))
}

fn external_package_matches_platform(
    pkg: &DeepSeekHarnessExternalPackage,
    node_os: &str,
    node_cpu: &str,
) -> bool {
    if let Some(os_list) = pkg.os.as_ref()
        && !os_list.iter().any(|candidate| candidate == node_os)
    {
        return false;
    }
    if let Some(cpu_list) = pkg.cpu.as_ref()
        && !cpu_list.iter().any(|candidate| candidate == node_cpu)
    {
        return false;
    }
    true
}

fn verify_file_sri_integrity(path: &Path, integrity: &str) -> VibexResult<()> {
    let mut expected_sha512 = Vec::new();
    let mut expected_sha384 = Vec::new();
    let mut expected_sha256 = Vec::new();

    for token in integrity.split_whitespace() {
        let Some((algorithm, digest)) = token.split_once('-') else {
            continue;
        };
        if digest.is_empty() {
            continue;
        }
        match algorithm {
            "sha512" => expected_sha512.push(digest),
            "sha384" => expected_sha384.push(digest),
            "sha256" => expected_sha256.push(digest),
            _ => {}
        }
    }

    if expected_sha512.is_empty() && expected_sha384.is_empty() && expected_sha256.is_empty() {
        return Err(VibexError::validation(
            "agent_deepseek_runtime_integrity_invalid",
            "DeepSeek Harness package integrity digest used an unsupported algorithm",
        ));
    }

    let mut file = File::open(path).map_err(|error| {
        storage_error(
            "agent_deepseek_runtime_integrity_open_failed",
            "DeepSeek Harness downloaded package could not be read for integrity verification",
            error,
        )
    })?;
    let mut sha512 = (!expected_sha512.is_empty()).then(Sha512::new);
    let mut sha384 = (!expected_sha384.is_empty()).then(Sha384::new);
    let mut sha256 = (!expected_sha256.is_empty()).then(Sha256::new);
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            storage_error(
                "agent_deepseek_runtime_integrity_read_failed",
                "DeepSeek Harness downloaded package could not be hashed",
                error,
            )
        })?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        if let Some(hasher) = sha512.as_mut() {
            hasher.update(chunk);
        }
        if let Some(hasher) = sha384.as_mut() {
            hasher.update(chunk);
        }
        if let Some(hasher) = sha256.as_mut() {
            hasher.update(chunk);
        }
    }

    let matched = sha512.is_some_and(|hasher| {
        let actual = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());
        expected_sha512.iter().any(|expected| *expected == actual)
    }) || sha384.is_some_and(|hasher| {
        let actual = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());
        expected_sha384.iter().any(|expected| *expected == actual)
    }) || sha256.is_some_and(|hasher| {
        let actual = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());
        expected_sha256.iter().any(|expected| *expected == actual)
    });

    if !matched {
        return Err(VibexError::validation(
            "agent_deepseek_runtime_integrity_mismatch",
            "DeepSeek Harness downloaded package integrity check failed",
        ));
    }
    Ok(())
}

fn verify_embedded_manifest(
    raw: &str,
    expected_dsh: &str,
    expected_sha256: &str,
) -> VibexResult<()> {
    let parsed: DeepSeekHarnessEmbeddedManifest = serde_json::from_str(raw).map_err(|error| {
        VibexError::validation(
            "agent_deepseek_runtime_manifest_invalid",
            "DeepSeek Harness runtime package manifest was not valid JSON",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if parsed.dsh.as_deref() != Some(expected_dsh)
        || parsed.sha256.as_deref() != Some(expected_sha256)
    {
        return Err(VibexError::validation(
            "agent_deepseek_runtime_manifest_mismatch",
            "DeepSeek Harness runtime package did not match the pinned runtime manifest",
        ));
    }
    Ok(())
}

fn extract_runtime_archive_from_pack(
    pack_archive: &Path,
    archive_rel: &Path,
    expected_dsh: &str,
    expected_sha256: &str,
    staging: &Path,
) -> VibexResult<PathBuf> {
    extract_runtime_archive_from_pack_with_limits(
        pack_archive,
        archive_rel,
        expected_dsh,
        expected_sha256,
        staging,
        DOWNLOAD_MAX_BYTES,
        MAX_DEEPSEEK_PACK_DECOMPRESSED_BYTES,
        MAX_DEEPSEEK_PACK_ARCHIVE_ENTRIES,
    )
}

#[allow(clippy::too_many_arguments)]
fn extract_runtime_archive_from_pack_with_limits(
    pack_archive: &Path,
    archive_rel: &Path,
    expected_dsh: &str,
    expected_sha256: &str,
    staging: &Path,
    max_entry_bytes: u64,
    max_decompressed_bytes: u64,
    max_entries: usize,
) -> VibexResult<PathBuf> {
    let target_archive_entry = Path::new("package").join(archive_rel);
    let target_manifest_entry = Path::new("package").join("runtime.json");

    let file = open_archive(pack_archive)?;
    let decoder = GzDecoder::new(file).take(max_decompressed_bytes.saturating_add(1));
    let mut archive = tar::Archive::new(decoder);

    let mut extracted_archive: Option<PathBuf> = None;
    let mut extracted_manifest: Option<PathBuf> = None;
    let mut scanned_entries = 0_usize;
    let mut entry_loop_error: Option<VibexError> = None;
    {
        let entries = archive.entries().map_err(|error| {
            storage_error(
                "agent_archive_read_failed",
                "DeepSeek Harness runtime package archive could not be read",
                error,
            )
        })?;
        for entry in entries {
            scanned_entries = scanned_entries.saturating_add(1);
            if scanned_entries > max_entries {
                if let Some(path) = extracted_archive.as_deref() {
                    let _ = fs::remove_file(path);
                }
                if let Some(path) = extracted_manifest.as_deref() {
                    let _ = fs::remove_file(path);
                }
                return Err(VibexError::validation(
                    "agent_archive_too_many_entries",
                    "DeepSeek Harness runtime package archive exceeded the allowed entry count",
                ));
            }
            let mut entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    entry_loop_error = Some(storage_error(
                        "agent_archive_entry_invalid",
                        "DeepSeek Harness runtime package entry was invalid",
                        error,
                    ));
                    break;
                }
            };
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let raw_path = match entry.path() {
                Ok(path) => path,
                Err(error) => {
                    entry_loop_error = Some(storage_error(
                        "agent_archive_path_invalid",
                        "DeepSeek Harness runtime package entry path was invalid",
                        error,
                    ));
                    break;
                }
            };
            let Ok(clean) =
                safe_relative_path(&raw_path.to_string_lossy(), "runtime package entry")
            else {
                continue;
            };
            if clean != target_archive_entry && clean != target_manifest_entry {
                continue;
            }
            let declared_size = entry.size();
            if declared_size > max_entry_bytes {
                if let Some(path) = extracted_archive.as_deref() {
                    let _ = fs::remove_file(path);
                }
                if let Some(path) = extracted_manifest.as_deref() {
                    let _ = fs::remove_file(path);
                }
                return Err(VibexError::validation(
                    "agent_archive_unpacked_too_large",
                    "DeepSeek Harness runtime package entry exceeded the allowed size",
                ));
            }
            let output = staging.join(&clean);
            if let Some(parent) = output.parent()
                && let Err(error) = fs::create_dir_all(parent)
            {
                entry_loop_error = Some(storage_error(
                    "agent_archive_directory_failed",
                    "DeepSeek Harness runtime staging directory could not be created",
                    error,
                ));
                break;
            }
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
            }
            let mut out_file = match options.open(&output) {
                Ok(out_file) => out_file,
                Err(error) => {
                    entry_loop_error = Some(storage_error(
                        "agent_archive_extract_failed",
                        "DeepSeek Harness runtime package entry could not be extracted",
                        error,
                    ));
                    break;
                }
            };
            let copy_outcome = (|| -> VibexResult<u64> {
                let copied = std::io::copy(
                    &mut (&mut entry).take(max_entry_bytes.saturating_add(1)),
                    &mut out_file,
                )
                .map_err(|error| {
                    storage_error(
                        "agent_archive_extract_failed",
                        "DeepSeek Harness runtime package entry could not be extracted",
                        error,
                    )
                })?;
                if copied > max_entry_bytes {
                    return Err(VibexError::validation(
                        "agent_archive_unpacked_too_large",
                        "DeepSeek Harness runtime package entry exceeded the allowed size",
                    ));
                }
                if copied != declared_size {
                    return Err(storage_error(
                        "agent_archive_extract_failed",
                        "DeepSeek Harness runtime package entry was truncated",
                        std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "tar entry truncated before declared size",
                        ),
                    ));
                }
                out_file.sync_all().map_err(|error| {
                    storage_error(
                        "agent_archive_extract_failed",
                        "DeepSeek Harness runtime package entry could not be synced",
                        error,
                    )
                })?;
                Ok(copied)
            })();
            drop(out_file);
            if let Err(error) = copy_outcome {
                let _ = fs::remove_file(&output);
                entry_loop_error = Some(error);
                break;
            }
            if clean == target_archive_entry {
                extracted_archive = Some(output);
            } else {
                extracted_manifest = Some(output);
            }
        }
    }

    if archive.into_inner().limit() == 0 {
        if let Some(path) = extracted_archive.as_deref() {
            let _ = fs::remove_file(path);
        }
        if let Some(path) = extracted_manifest.as_deref() {
            let _ = fs::remove_file(path);
        }
        return Err(VibexError::validation(
            "agent_archive_unpacked_too_large",
            "DeepSeek Harness runtime package archive exceeded the allowed decompressed size",
        ));
    }
    if let Some(error) = entry_loop_error {
        if let Some(path) = extracted_archive.as_deref() {
            let _ = fs::remove_file(path);
        }
        if let Some(path) = extracted_manifest.as_deref() {
            let _ = fs::remove_file(path);
        }
        return Err(error);
    }

    let archive_path = extracted_archive.ok_or_else(|| {
        VibexError::validation(
            "agent_deepseek_runtime_pack_missing_archive",
            "DeepSeek Harness runtime package did not contain the pinned archive",
        )
    })?;
    if let Some(manifest_path) = extracted_manifest {
        let raw = crate::bounded_fs::read_regular_file_to_string_nofollow_bounded(
            &manifest_path,
            MAX_DEEPSEEK_MANIFEST_BYTES,
        )
        .map_err(|error| {
            storage_error(
                "agent_deepseek_runtime_manifest_read_failed",
                "DeepSeek Harness runtime manifest could not be read",
                error,
            )
        })?;
        verify_embedded_manifest(&raw, expected_dsh, expected_sha256)?;
    }
    Ok(archive_path)
}

fn extract_runtime_archive_to_staging(
    archive: &Path,
    expected_sha256: &str,
    extract_dir: &Path,
    on_progress: Option<ExtractProgressCallback>,
) -> VibexResult<()> {
    let actual_sha256 = sha256_file(archive)?;
    if actual_sha256 != expected_sha256 {
        return Err(VibexError::validation(
            "agent_deepseek_runtime_checksum_mismatch",
            "DeepSeek Harness standalone runtime archive SHA-256 did not match vendor/runtime.json",
        )
        .with_diagnostic("expectedSha256", expected_sha256.to_string())
        .with_diagnostic("actualSha256", actual_sha256));
    }

    extract_tar_gz_with_progress(archive, extract_dir, on_progress)?;

    let anchor = extract_dir
        .join("node_modules")
        .join("@deepseek-ai")
        .join("dsh")
        .join("package.json");
    if !anchor.is_file() {
        return Err(VibexError::validation(
            "agent_deepseek_runtime_tree_invalid",
            "DeepSeek Harness standalone runtime archive did not contain @deepseek-ai/dsh",
        ));
    }
    Ok(())
}

fn install_external_package_from_tarball(
    tarball_path: &Path,
    integrity: Option<&str>,
    expected_version: &str,
    destination: &Path,
) -> VibexResult<()> {
    if let Some(integrity) = integrity {
        verify_file_sri_integrity(tarball_path, integrity)?;
    }
    fs::create_dir_all(destination).map_err(|error| {
        storage_error(
            "agent_deepseek_external_package_dir_failed",
            "DeepSeek Harness external package directory could not be created",
            error,
        )
    })?;
    extract_tar_gz_strip(tarball_path, destination, EXTERNAL_PACKAGE_STRIP_COMPONENTS)?;

    let manifest_path = destination.join("package.json");
    let manifest: MinimalPackageManifest = crate::bounded_fs::read_regular_file_nofollow_bounded(
        &manifest_path,
        MAX_DEEPSEEK_MANIFEST_BYTES,
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    .ok_or_else(|| {
        VibexError::validation(
            "agent_deepseek_external_package_manifest_invalid",
            "DeepSeek Harness external package manifest could not be read",
        )
    })?;
    if manifest.version.as_deref() != Some(expected_version) {
        return Err(VibexError::validation(
            "agent_deepseek_external_package_version_mismatch",
            "DeepSeek Harness external package version did not match the pinned manifest",
        ));
    }
    Ok(())
}

fn publish_materialized_runtime(
    extract_dir: &Path,
    target: &Path,
    dsh_version: &str,
) -> VibexResult<bool> {
    write_private_file(
        &extract_dir.join(RUNTIME_MARKER),
        format!("{dsh_version}\n").as_bytes(),
    )?;
    if is_runtime_materialized(target) {
        return Ok(false);
    }
    if fs::symlink_metadata(target).is_ok() {
        remove_path(target)?;
    }
    if let Err(error) = fs::rename(extract_dir, target) {
        if is_runtime_materialized(target) {
            return Ok(false);
        }
        return Err(storage_error(
            "agent_deepseek_runtime_publish_failed",
            "DeepSeek Harness standalone runtime could not be published to cache",
            error,
        ));
    }
    Ok(true)
}

/// Checks whether any standard outbound proxy environment variable is populated
/// so Node.js setup commands can opt into `NODE_USE_ENV_PROXY=1`.
pub(super) fn has_ambient_proxy_env() -> bool {
    [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ]
    .into_iter()
    .any(|key| env::var_os(key).is_some_and(|value| !value.is_empty()))
}

/// Formats the last non-empty stderr lines (bounded by `max_bytes`) for
/// `tracing` diagnostics when an install command fails.
pub(super) fn summarize_stderr_tail(stderr: &[u8], max_bytes: usize) -> Option<String> {
    let text = String::from_utf8_lossy(stderr);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() <= max_bytes {
        return Some(trimmed.to_string());
    }
    let mut start = trimmed.len().saturating_sub(max_bytes);
    while start < trimmed.len() && !trimmed.is_char_boundary(start) {
        start += 1;
    }
    Some(trimmed[start..].trim_start().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    fn write_test_tgz(path: &Path, files: &[(&str, &[u8])], symlinks: &[(&str, &str)]) {
        let file = File::create(path).unwrap();
        let encoder = GzEncoder::new(file, Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for (entry_path, bytes) in files {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, entry_path, *bytes)
                .unwrap();
        }
        for (link_path, target) in symlinks {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            header.set_cksum();
            builder.append_link(&mut header, link_path, target).unwrap();
        }
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap();
    }

    #[test]
    fn cache_root_matches_upstream_precedence_on_windows_and_unix() {
        let windows_default = resolve_cache_root_from_env(
            |key| match key {
                "LOCALAPPDATA" => Some(OsString::from("/win/AppData/Local")),
                "XDG_CACHE_HOME" => Some(OsString::from("/xdg")),
                "HOME" => Some(OsString::from("/home/dev")),
                _ => None,
            },
            true,
        );
        assert_eq!(
            windows_default,
            Some(PathBuf::from("/win/AppData/Local").join("dsh-acp"))
        );

        let explicit_override = resolve_cache_root_from_env(
            |key| match key {
                "DSH_ACP_CACHE_DIR" => Some(OsString::from("/custom/dsh")),
                "LOCALAPPDATA" => Some(OsString::from("/win/AppData/Local")),
                _ => None,
            },
            true,
        );
        assert_eq!(explicit_override, Some(PathBuf::from("/custom/dsh")));

        let unix_xdg = resolve_cache_root_from_env(
            |key| match key {
                "XDG_CACHE_HOME" => Some(OsString::from("/xdg")),
                "HOME" => Some(OsString::from("/home/dev")),
                _ => None,
            },
            false,
        );
        assert_eq!(unix_xdg, Some(PathBuf::from("/xdg").join("dsh-acp")));

        let unix_home = resolve_cache_root_from_env(
            |key| (key == "HOME").then(|| OsString::from("/home/dev")),
            false,
        );
        assert_eq!(
            unix_home,
            Some(PathBuf::from("/home/dev").join(".cache").join("dsh-acp"))
        );
    }

    #[test]
    fn sri_integrity_verification_accepts_matching_digest_and_rejects_mismatch() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("payload.tgz");
        let bytes = b"deepseek-harness-runtime-fixture";
        fs::write(&file, bytes).unwrap();

        let digest_512 = base64::engine::general_purpose::STANDARD.encode(Sha512::digest(bytes));
        let digest_256 = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(bytes));

        assert!(verify_file_sri_integrity(&file, &format!("sha512-{digest_512}")).is_ok());
        assert!(
            verify_file_sri_integrity(&file, &format!("sha256-invalid sha256-{digest_256}"))
                .is_ok()
        );
        assert_eq!(
            verify_file_sri_integrity(&file, "sha512-notmatching")
                .unwrap_err()
                .code,
            "agent_deepseek_runtime_integrity_mismatch"
        );
        assert_eq!(
            verify_file_sri_integrity(&file, "md5-unsupported")
                .unwrap_err()
                .code,
            "agent_deepseek_runtime_integrity_invalid"
        );
    }

    #[test]
    fn external_package_platform_matcher_honors_os_and_cpu_filters() {
        let win_x64 = DeepSeekHarnessExternalPackage {
            version: "0.2.3".to_string(),
            integrity: None,
            os: Some(vec!["win32".to_string()]),
            cpu: Some(vec!["x64".to_string()]),
        };
        let universal = DeepSeekHarnessExternalPackage {
            version: "0.2.3".to_string(),
            integrity: None,
            os: None,
            cpu: None,
        };
        assert!(external_package_matches_platform(&win_x64, "win32", "x64"));
        assert!(!external_package_matches_platform(
            &win_x64, "win32", "arm64"
        ));
        assert!(!external_package_matches_platform(&win_x64, "linux", "x64"));
        assert!(external_package_matches_platform(
            &universal, "linux", "arm64"
        ));
        assert!(external_package_matches_platform(
            &universal, "win32", "x64"
        ));
    }

    #[test]
    fn materialize_runtime_skips_symlinks_and_publishes_marker() {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("dsh-runtime.tgz");
        write_test_tgz(
            &archive,
            &[
                (
                    "node_modules/@deepseek-ai/dsh/package.json",
                    br#"{"name":"@deepseek-ai/dsh","version":"0.2.2-rc.5"}"#,
                ),
                (
                    "node_modules/@deepseek-ai/dsh-agent/package.json",
                    br#"{"name":"@deepseek-ai/dsh-agent","version":"0.2.2-rc.5"}"#,
                ),
            ],
            &[
                ("node_modules/.bin/acorn", "../acorn/bin/acorn"),
                ("node_modules/.bin/dsh", "../@deepseek-ai/dsh/lib/bin.js"),
            ],
        );
        let expected_sha256 = sha256_file(&archive).unwrap();
        let cache_root = temp.path().join("dsh-acp");
        let extract_dir = cache_root.join(".extract-test");
        fs::create_dir_all(&extract_dir).unwrap();

        extract_runtime_archive_to_staging(&archive, &expected_sha256, &extract_dir, None).unwrap();
        let target = cache_root.join(runtime_cache_dir_name("0.2.2-rc.5", &expected_sha256));
        publish_materialized_runtime(&extract_dir, &target, "0.2.2-rc.5").unwrap();

        assert!(is_runtime_materialized(&target));
        assert_eq!(
            fs::read_to_string(target.join(RUNTIME_MARKER)).unwrap(),
            "0.2.2-rc.5\n"
        );
        assert!(
            target
                .join("node_modules/@deepseek-ai/dsh/package.json")
                .is_file()
        );
        // Symlinks under `node_modules/.bin` are intentionally skipped so
        // extraction never hits Windows `EPERM` without elevation/Developer Mode.
        assert!(fs::symlink_metadata(target.join("node_modules/.bin/acorn")).is_err());
        assert!(fs::symlink_metadata(target.join("node_modules/.bin/dsh")).is_err());
    }

    #[test]
    fn extract_runtime_from_pack_validates_manifest_and_rejects_mismatch() {
        let temp = tempfile::tempdir().unwrap();
        let inner_archive = temp.path().join("inner-dsh-runtime.tgz");
        write_test_tgz(
            &inner_archive,
            &[(
                "node_modules/@deepseek-ai/dsh/package.json",
                br#"{"name":"@deepseek-ai/dsh","version":"0.2.2-rc.5"}"#,
            )],
            &[],
        );
        let inner_bytes = fs::read(&inner_archive).unwrap();
        let inner_sha256 = sha256_file(&inner_archive).unwrap();

        let pack = temp.path().join("runtime-pack.tgz");
        let manifest_json = serde_json::json!({
            "archive": "dsh-runtime.tgz",
            "dsh": "0.2.2-rc.5",
            "sha256": inner_sha256,
        })
        .to_string();
        write_test_tgz(
            &pack,
            &[
                (
                    "package/package.json",
                    br#"{"name":"@openma/deepseek-harness-acp-runtime","version":"0.4.43"}"#,
                ),
                ("package/runtime.json", manifest_json.as_bytes()),
                ("package/dsh-runtime.tgz", &inner_bytes),
            ],
            &[],
        );

        let staging_ok = temp.path().join("staging-ok");
        fs::create_dir_all(&staging_ok).unwrap();
        let extracted = extract_runtime_archive_from_pack(
            &pack,
            Path::new("dsh-runtime.tgz"),
            "0.2.2-rc.5",
            &inner_sha256,
            &staging_ok,
        )
        .unwrap();
        assert_eq!(sha256_file(&extracted).unwrap(), inner_sha256);

        let staging_bad = temp.path().join("staging-bad");
        fs::create_dir_all(&staging_bad).unwrap();
        let mismatch = extract_runtime_archive_from_pack(
            &pack,
            Path::new("dsh-runtime.tgz"),
            "0.2.2-rc.6",
            &inner_sha256,
            &staging_bad,
        )
        .unwrap_err();
        assert_eq!(mismatch.code, "agent_deepseek_runtime_manifest_mismatch");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&extracted).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn extract_runtime_from_pack_rejects_duplicates_symlinks_oversize_bombs_and_entry_floods() {
        assert_eq!(MAX_DEEPSEEK_PACK_ARCHIVE_ENTRIES, 4_096);
        assert_eq!(
            MAX_DEEPSEEK_PACK_DECOMPRESSED_BYTES,
            DOWNLOAD_MAX_BYTES * 2 + 16 * 1024 * 1024
        );

        let temp = tempfile::tempdir().unwrap();
        let payload = b"runtime-archive-bytes";
        let payload_sha = format!("{:x}", Sha256::digest(payload));

        // 1. Duplicate target entry fails via create_new(true) and cleans up cleanly.
        let dup_pack = temp.path().join("dup.tgz");
        write_test_tgz(
            &dup_pack,
            &[
                ("package/dsh-runtime.tgz", payload),
                ("package/dsh-runtime.tgz", b"second-copy"),
            ],
            &[],
        );
        let staging_dup = temp.path().join("staging-dup");
        fs::create_dir_all(&staging_dup).unwrap();
        let dup_err = extract_runtime_archive_from_pack(
            &dup_pack,
            Path::new("dsh-runtime.tgz"),
            "0.2.2-rc.5",
            &payload_sha,
            &staging_dup,
        )
        .unwrap_err();
        assert_eq!(dup_err.code, "agent_archive_extract_failed");
        assert!(!staging_dup.join("package/dsh-runtime.tgz").exists());

        // 2. Oversized target entry fails with agent_archive_unpacked_too_large and leaves no file.
        let oversize_pack = temp.path().join("oversize.tgz");
        write_test_tgz(
            &oversize_pack,
            &[("package/dsh-runtime.tgz", &[b'x'; 256])],
            &[],
        );
        let staging_over = temp.path().join("staging-over");
        fs::create_dir_all(&staging_over).unwrap();
        let over_err = extract_runtime_archive_from_pack_with_limits(
            &oversize_pack,
            Path::new("dsh-runtime.tgz"),
            "0.2.2-rc.5",
            &payload_sha,
            &staging_over,
            128,
            64 * 1024,
            64,
        )
        .unwrap_err();
        assert_eq!(over_err.code, "agent_archive_unpacked_too_large");
        assert!(!staging_over.join("package/dsh-runtime.tgz").exists());

        // 3. Decompressed bomb in skipped sibling entry is rejected and cleans up extracted output.
        let bomb_pack = temp.path().join("bomb.tgz");
        let bomb_zeros = vec![0u8; 256 * 1024];
        write_test_tgz(
            &bomb_pack,
            &[
                ("package/dsh-runtime.tgz", payload),
                ("package/unrelated-bomb.bin", &bomb_zeros),
            ],
            &[],
        );
        let staging_bomb = temp.path().join("staging-bomb");
        fs::create_dir_all(&staging_bomb).unwrap();
        let bomb_err = extract_runtime_archive_from_pack_with_limits(
            &bomb_pack,
            Path::new("dsh-runtime.tgz"),
            "0.2.2-rc.5",
            &payload_sha,
            &staging_bomb,
            DOWNLOAD_MAX_BYTES,
            64 * 1024,
            64,
        )
        .unwrap_err();
        assert_eq!(bomb_err.code, "agent_archive_unpacked_too_large");
        assert!(!staging_bomb.join("package/dsh-runtime.tgz").exists());

        // 4. Excessive entry count fails with agent_archive_too_many_entries.
        let many_pack = temp.path().join("many.tgz");
        let owned_names: Vec<String> = (0..12)
            .map(|idx| format!("package/dummy/{idx}.txt"))
            .collect();
        let mut entries: Vec<(&str, &[u8])> = owned_names
            .iter()
            .map(|name| (name.as_str(), &b"a"[..]))
            .collect();
        entries.push(("package/dsh-runtime.tgz", payload));
        write_test_tgz(&many_pack, &entries, &[]);
        let staging_many = temp.path().join("staging-many");
        fs::create_dir_all(&staging_many).unwrap();
        let many_err = extract_runtime_archive_from_pack_with_limits(
            &many_pack,
            Path::new("dsh-runtime.tgz"),
            "0.2.2-rc.5",
            &payload_sha,
            &staging_many,
            DOWNLOAD_MAX_BYTES,
            MAX_DEEPSEEK_PACK_DECOMPRESSED_BYTES,
            8,
        )
        .unwrap_err();
        assert_eq!(many_err.code, "agent_archive_too_many_entries");

        // 5. Pre-existing symlink at target path fails without writing through the symlink.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let valid_pack = temp.path().join("valid-single.tgz");
            write_test_tgz(&valid_pack, &[("package/dsh-runtime.tgz", payload)], &[]);
            let victim = temp.path().join("victim.bin");
            fs::write(&victim, b"untouched").unwrap();
            let staging_sym = temp.path().join("staging-sym");
            fs::create_dir_all(staging_sym.join("package")).unwrap();
            symlink(&victim, staging_sym.join("package/dsh-runtime.tgz")).unwrap();

            let sym_err = extract_runtime_archive_from_pack(
                &valid_pack,
                Path::new("dsh-runtime.tgz"),
                "0.2.2-rc.5",
                &payload_sha,
                &staging_sym,
            )
            .unwrap_err();
            assert_eq!(sym_err.code, "agent_archive_extract_failed");
            assert_eq!(fs::read(&victim).unwrap(), b"untouched");
        }
    }

    #[test]
    fn external_package_extraction_strips_package_prefix_and_skips_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let tarball = temp.path().join("native.tgz");
        write_test_tgz(
            &tarball,
            &[
                (
                    "package/package.json",
                    br#"{"name":"sherpa-onnx-win-x64","version":"1.13.8"}"#,
                ),
                ("package/bin/lib.dll", b"binary-fixture"),
            ],
            &[("package/bin/link", "lib.dll")],
        );
        let tarball_bytes = fs::read(&tarball).unwrap();
        let integrity = format!(
            "sha512-{}",
            base64::engine::general_purpose::STANDARD.encode(Sha512::digest(&tarball_bytes))
        );
        let destination = temp.path().join("runtime/node_modules/sherpa-onnx-win-x64");

        install_external_package_from_tarball(&tarball, Some(&integrity), "1.13.8", &destination)
            .unwrap();

        assert!(destination.join("package.json").is_file());
        assert_eq!(
            fs::read(destination.join("bin/lib.dll")).unwrap(),
            b"binary-fixture"
        );
        assert!(fs::symlink_metadata(destination.join("bin/link")).is_err());
    }

    #[test]
    fn manifest_and_package_readers_reject_symlinks_directories_and_oversize_files() {
        let temp = tempfile::tempdir().unwrap();
        let valid_meta_json = serde_json::json!({
            "archive": "dsh-runtime.tgz",
            "dsh": "0.2.2-rc.5",
            "sha256": "a".repeat(64),
        })
        .to_string();

        // Directory at metadata path is rejected.
        let dir_meta = temp.path().join("dir-runtime.json");
        fs::create_dir_all(&dir_meta).unwrap();
        assert_eq!(
            read_runtime_metadata(&dir_meta).unwrap_err().code,
            "agent_deepseek_runtime_metadata_read_failed"
        );

        // Oversized (> 4 MiB) metadata file is rejected.
        let huge_meta = temp.path().join("huge-runtime.json");
        let huge_file = File::create(&huge_meta).unwrap();
        huge_file
            .set_len((MAX_DEEPSEEK_MANIFEST_BYTES as u64) + 1)
            .unwrap();
        assert_eq!(
            read_runtime_metadata(&huge_meta).unwrap_err().code,
            "agent_deepseek_runtime_metadata_read_failed"
        );

        // Valid regular metadata succeeds.
        let real_meta = temp.path().join("real-runtime.json");
        fs::write(&real_meta, &valid_meta_json).unwrap();
        let parsed = read_runtime_metadata(&real_meta).unwrap();
        assert_eq!(parsed.dsh, "0.2.2-rc.5");

        // Oversized package.json in resolve_runtime_package_identity is rejected.
        let huge_pkg_root = temp.path().join("huge-pkg");
        fs::create_dir_all(&huge_pkg_root).unwrap();
        let huge_pkg = File::create(huge_pkg_root.join("package.json")).unwrap();
        huge_pkg
            .set_len((MAX_DEEPSEEK_MANIFEST_BYTES as u64) + 1)
            .unwrap();
        assert_eq!(
            resolve_runtime_package_identity(&huge_pkg_root, &parsed)
                .unwrap_err()
                .code,
            "agent_deepseek_runtime_package_version_missing"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            // Symlinked runtime.json is rejected via O_NOFOLLOW.
            let link_meta = temp.path().join("link-runtime.json");
            symlink(&real_meta, &link_meta).unwrap();
            assert_eq!(
                read_runtime_metadata(&link_meta).unwrap_err().code,
                "agent_deepseek_runtime_metadata_read_failed"
            );

            // Symlinked package.json is rejected via O_NOFOLLOW.
            let real_pkg = temp.path().join("real-package.json");
            fs::write(&real_pkg, r#"{"version":"0.4.43"}"#).unwrap();
            let link_pkg_root = temp.path().join("link-pkg");
            fs::create_dir_all(&link_pkg_root).unwrap();
            symlink(&real_pkg, link_pkg_root.join("package.json")).unwrap();
            assert_eq!(
                resolve_runtime_package_identity(&link_pkg_root, &parsed)
                    .unwrap_err()
                    .code,
                "agent_deepseek_runtime_package_version_missing"
            );
        }
    }
}
