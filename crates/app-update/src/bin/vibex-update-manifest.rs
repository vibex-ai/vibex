use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicU64, Ordering},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use ed25519_dalek::{Signer as _, SigningKey};
use semver::Version;
use sha2::{Digest as _, Sha256, Sha512};
use url::Url;
use vibex_app_update::{
    InstallMode, ServerArtifact, UpdateArtifact, UpdateChannel, UpdateManifest, verify_manifest,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("vibex-update-manifest: {message}");
            ExitCode::FAILURE
        }
    }
}

struct Arguments {
    channel: UpdateChannel,
    version: Version,
    published_at: String,
    output: PathBuf,
    signature_output: PathBuf,
    artifacts: Vec<ArtifactArgument>,
    server_artifacts: Vec<ServerArtifactArgument>,
}

struct ArtifactArgument {
    os: String,
    arch: String,
    package: String,
    install_mode: InstallMode,
    path: PathBuf,
    url: Url,
}

struct ServerArtifactArgument {
    os: String,
    arch: String,
    path: PathBuf,
    url: Url,
}

fn run() -> Result<(), String> {
    let arguments = parse_arguments(env::args().skip(1).collect())?;
    let signing_key = signing_key_from_environment()?;
    let tag = format!("v{}", arguments.version);
    let repo_path = arguments.channel.repository_path();
    let artifacts = arguments
        .artifacts
        .into_iter()
        .map(|artifact| build_artifact(artifact, repo_path, &tag))
        .collect::<Result<Vec<_>, _>>()?;
    let server_artifacts = arguments
        .server_artifacts
        .into_iter()
        .map(|artifact| build_server_artifact(artifact, repo_path, &tag))
        .collect::<Result<Vec<_>, _>>()?;
    let manifest = UpdateManifest {
        schema: 1,
        channel: arguments.channel,
        version: arguments.version,
        tag: tag.clone(),
        published_at: arguments.published_at,
        minimum_updater_version: "1".to_string(),
        notes_url: Url::parse(&format!("https://github.com{repo_path}/releases/tag/{tag}"))
            .expect("release notes URL is valid"),
        artifacts,
        server_artifacts,
    };
    let mut raw = serde_json::to_vec_pretty(&manifest)
        .map_err(|_| "manifest JSON could not be encoded".to_string())?;
    raw.push(b'\n');
    let signature = signing_key.sign(&raw);
    let signature_base64 = BASE64_STANDARD.encode(signature.to_bytes());
    let public_key_base64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());
    verify_manifest(
        &raw,
        &signature_base64,
        &public_key_base64,
        arguments.channel,
        &tag,
    )
    .map_err(|error| format!("generated manifest failed validation: {}", error.code))?;
    write_atomic(&arguments.output, &raw)?;
    write_atomic(
        &arguments.signature_output,
        format!("{signature_base64}\n").as_bytes(),
    )?;
    println!("update_public_key={public_key_base64}");
    Ok(())
}

fn parse_arguments(values: Vec<String>) -> Result<Arguments, String> {
    let mut channel = None;
    let mut version = None;
    let mut published_at = None;
    let mut output = None;
    let mut signature_output = None;
    let mut artifacts = Vec::new();
    let mut server_artifacts = Vec::new();
    let mut values = values.into_iter();
    while let Some(flag) = values.next() {
        let value = values
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--channel" => channel = Some(parse_channel(&value)?),
            "--version" => {
                version = Some(
                    Version::parse(&value)
                        .map_err(|_| "--version is not valid SemVer".to_string())?,
                )
            }
            "--published-at" => published_at = Some(value),
            "--output" => output = Some(PathBuf::from(value)),
            "--signature-output" => signature_output = Some(PathBuf::from(value)),
            "--artifact" => artifacts.push(parse_artifact(&value)?),
            "--server-artifact" => server_artifacts.push(parse_server_artifact(&value)?),
            _ => return Err(format!("unknown argument {flag}")),
        }
    }
    let channel = channel.ok_or_else(|| "--channel is required".to_string())?;
    let version = version.ok_or_else(|| "--version is required".to_string())?;
    if !channel.accepts(&version) {
        return Err("--version does not belong to --channel".to_string());
    }
    if artifacts.is_empty() {
        return Err("at least one --artifact is required".to_string());
    }
    Ok(Arguments {
        channel,
        version,
        published_at: published_at.ok_or_else(|| "--published-at is required".to_string())?,
        output: output.ok_or_else(|| "--output is required".to_string())?,
        signature_output: signature_output
            .ok_or_else(|| "--signature-output is required".to_string())?,
        artifacts,
        server_artifacts,
    })
}

fn parse_channel(value: &str) -> Result<UpdateChannel, String> {
    match value {
        "stable" => Ok(UpdateChannel::Stable),
        "rc" => Ok(UpdateChannel::Rc),
        "preview" => Ok(UpdateChannel::Preview),
        "nightly" => Ok(UpdateChannel::Nightly),
        _ => Err("--channel must be stable, rc, preview, or nightly".to_string()),
    }
}

fn parse_artifact(value: &str) -> Result<ArtifactArgument, String> {
    let parts = value.split('|').collect::<Vec<_>>();
    let [os, arch, package, install_mode, path, url] = parts.as_slice() else {
        return Err(
            "--artifact must be os|arch|package|install_mode|path|download_url".to_string(),
        );
    };
    let install_mode = match *install_mode {
        "self_replace" => InstallMode::SelfReplace,
        "system_installer" => InstallMode::SystemInstaller,
        "store" => InstallMode::Store,
        "external" => InstallMode::External,
        _ => return Err("artifact install_mode is invalid".to_string()),
    };
    Ok(ArtifactArgument {
        os: (*os).to_string(),
        arch: (*arch).to_string(),
        package: (*package).to_string(),
        install_mode,
        path: PathBuf::from(path),
        url: Url::parse(url).map_err(|_| "artifact download_url is invalid".to_string())?,
    })
}

fn parse_server_artifact(value: &str) -> Result<ServerArtifactArgument, String> {
    let parts = value.split('|').collect::<Vec<_>>();
    let [os, arch, path, url] = parts.as_slice() else {
        return Err("--server-artifact must be os|arch|path|download_url".to_string());
    };
    Ok(ServerArtifactArgument {
        os: (*os).to_string(),
        arch: (*arch).to_string(),
        path: PathBuf::from(path),
        url: Url::parse(url).map_err(|_| "server artifact download_url is invalid".to_string())?,
    })
}

fn build_server_artifact(
    argument: ServerArtifactArgument,
    repo_path: &str,
    tag: &str,
) -> Result<ServerArtifact, String> {
    let (size, sha256, _) = hash_file(&argument.path)?;
    if size == 0 {
        return Err(format!(
            "server artifact is empty: {}",
            argument.path.display()
        ));
    }
    if !argument
        .url
        .path()
        .starts_with(&format!("{repo_path}/releases/download/{tag}/"))
    {
        return Err("server artifact URL tag does not match the manifest version".to_string());
    }
    Ok(ServerArtifact {
        os: argument.os,
        arch: argument.arch,
        url: argument.url,
        size,
        sha256,
    })
}

fn build_artifact(
    argument: ArtifactArgument,
    repo_path: &str,
    tag: &str,
) -> Result<UpdateArtifact, String> {
    let (size, sha256, sha512) = hash_file(&argument.path)?;
    if size == 0 {
        return Err(format!("artifact is empty: {}", argument.path.display()));
    }
    if !argument
        .url
        .path()
        .starts_with(&format!("{repo_path}/releases/download/{tag}/"))
    {
        return Err("artifact URL tag does not match the manifest version".to_string());
    }
    Ok(UpdateArtifact {
        os: argument.os,
        arch: argument.arch,
        package: argument.package,
        install_mode: argument.install_mode,
        url: argument.url,
        size,
        sha256,
        sha512: Some(sha512),
    })
}

fn hash_file(path: &PathBuf) -> Result<(u64, String, String), String> {
    let mut file = fs::File::open(path)
        .map_err(|_| format!("artifact could not be read: {}", path.display()))?;
    let size = file
        .metadata()
        .map_err(|_| format!("artifact metadata could not be read: {}", path.display()))?
        .len();
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| format!("artifact could not be hashed: {}", path.display()))?;
        if count == 0 {
            break;
        }
        sha256.update(&buffer[..count]);
        sha512.update(&buffer[..count]);
    }
    Ok((
        size,
        hex_lower(&sha256.finalize()),
        hex_lower(&sha512.finalize()),
    ))
}

fn signing_key_from_environment() -> Result<SigningKey, String> {
    let encoded = env::var("VIBEX_UPDATE_SIGNING_KEY")
        .map_err(|_| "VIBEX_UPDATE_SIGNING_KEY is required".to_string())?;
    let bytes = BASE64_STANDARD
        .decode(encoded.trim())
        .map_err(|_| "VIBEX_UPDATE_SIGNING_KEY is not base64".to_string())?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "VIBEX_UPDATE_SIGNING_KEY must contain exactly 32 bytes".to_string())?;
    Ok(SigningKey::from_bytes(&bytes))
}

static MANIFEST_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn create_unique_manifest_temp(path: &Path, file_name: &str) -> std::io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = MANIFEST_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary output file for {}",
            path.display()
        ),
    ))
}

fn rename_manifest_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("output has no file name: {}", path.display()))?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|_| {
            format!(
                "output directory could not be created: {}",
                parent.display()
            )
        })?;
    }
    let (temporary, mut file) = create_unique_manifest_temp(path, &file_name)
        .map_err(|_| format!("temporary output could not be created: {}", path.display()))?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "temporary output could not be written: {}",
            temporary.display()
        ));
    }
    if rename_manifest_replacing(&temporary, path).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(format!("output could not be committed: {}", path.display()));
    }
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use tempfile::tempdir;

    use super::*;

    fn manifest_tmp_entries(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .expect("read manifest dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(".tmp."))
            })
            .collect()
    }

    #[test]
    fn write_atomic_enforces_0600_overwrite_symlink_safety_and_cleanup() {
        let dir = tempdir().expect("tempdir");
        let out_dir = dir.path().join("release");
        let manifest_path = out_dir.join("manifest.json");

        write_atomic(&manifest_path, b"{\"version\":\"0.2.0\"}\n").expect("initial write");
        assert_eq!(
            fs::read(&manifest_path).expect("read initial"),
            b"{\"version\":\"0.2.0\"}\n"
        );
        assert!(manifest_tmp_entries(&out_dir).is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&manifest_path)
                .expect("manifest metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "manifest file must have 0600 permissions");
        }

        // Atomic overwrite replaces content cleanly.
        write_atomic(&manifest_path, b"{\"version\":\"0.2.1\"}\n").expect("overwrite manifest");
        assert_eq!(
            fs::read(&manifest_path).expect("read overwritten"),
            b"{\"version\":\"0.2.1\"}\n"
        );
        assert!(manifest_tmp_entries(&out_dir).is_empty());

        // Symlink at output path is replaced without modifying the symlink target.
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            let sentinel = dir.path().join("sentinel.json");
            fs::write(&sentinel, b"sentinel-untouched").expect("write sentinel");
            fs::remove_file(&manifest_path).expect("remove manifest");
            symlink(&sentinel, &manifest_path).expect("symlink manifest");

            write_atomic(&manifest_path, b"{\"version\":\"0.2.2\"}\n")
                .expect("atomic replace symlinked manifest");
            assert_eq!(
                fs::read(&sentinel).expect("read sentinel"),
                b"sentinel-untouched"
            );
            let meta = fs::symlink_metadata(&manifest_path).expect("symlink metadata");
            assert!(meta.file_type().is_file() && !meta.file_type().is_symlink());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        // Blocking directory at target cleans up temporary file on rename failure.
        let blocking_dir = out_dir.join("blocked-manifest.json");
        fs::create_dir_all(&blocking_dir).expect("create blocking dir");
        let err = write_atomic(&blocking_dir, b"{}\n")
            .expect_err("renaming manifest over directory must fail");
        assert!(
            err.contains("output could not be committed"),
            "unexpected error: {err}"
        );
        assert!(
            manifest_tmp_entries(&out_dir).is_empty(),
            "failed rename must clean up sibling .tmp. files"
        );
    }

    #[test]
    #[ignore = "invoked as an isolated subprocess by write_atomic_supports_bare_relative_filename"]
    fn write_atomic_bare_relative_helper() {
        if env::var_os("VIBEX_UPDATE_MANIFEST_BARE_RELATIVE_TEST").is_none() {
            return;
        }
        let path = Path::new("manifest.json");
        assert_eq!(path.parent(), Some(Path::new("")));
        write_atomic(path, b"{\"channel\":\"stable\"}\n")
            .expect("bare relative write_atomic must succeed");
    }

    #[test]
    fn write_atomic_supports_bare_relative_filename() {
        let dir = tempdir().expect("tempdir");
        let output = Command::new(env::current_exe().expect("current_exe"))
            .current_dir(dir.path())
            .args([
                "--exact",
                "tests::write_atomic_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_UPDATE_MANIFEST_BARE_RELATIVE_TEST", "1")
            .output()
            .expect("run bare relative helper");
        assert!(
            output.status.success(),
            "bare relative helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let written = dir.path().join("manifest.json");
        assert_eq!(
            fs::read(&written).expect("read bare relative manifest"),
            b"{\"channel\":\"stable\"}\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&written)
                .expect("bare relative metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(
            manifest_tmp_entries(dir.path()).is_empty(),
            "bare relative write must leave no sibling .tmp. files"
        );
    }
}
