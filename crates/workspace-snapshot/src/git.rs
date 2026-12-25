//! Minimal git CLI runner for the snapshot packer/unpacker.
//!
//! The snapshot needs raw byte output, stdin, per-call environment and `-c`
//! overrides, which `vibex-git`'s internal helpers do not expose.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use vibex_core::workspace_snapshot::SnapshotObjectFormat;
use vibex_core::{VibexError, VibexResult};

const MAX_STDERR_DIAGNOSTIC_CHARS: usize = 600;

/// `-c` overrides that make checkout/read-tree byte-for-byte: no line-ending
/// conversion, long paths on Windows.
pub(crate) const RAW_CONFIG: [&str; 4] = [
    "core.autocrlf=false",
    "core.eol=lf",
    "core.safecrlf=false",
    "core.longpaths=true",
];

/// Attributes that, written to `$GIT_DIR/info/attributes` (highest
/// precedence), disable every content conversion during restore so checked
/// out bytes equal the blobs.
pub(crate) const RAW_ATTRIBUTES: &str = "* -text -eol -filter -ident -working-tree-encoding\n";

#[derive(Debug, Clone)]
pub(crate) struct Git {
    cwd: PathBuf,
    error_code: &'static str,
    configs: Vec<String>,
    envs: Vec<(OsString, OsString)>,
}

impl Git {
    pub(crate) fn new(cwd: impl Into<PathBuf>, error_code: &'static str) -> Self {
        Self {
            cwd: cwd.into(),
            error_code,
            configs: vec!["log.showSignature=false".to_string()],
            envs: Vec::new(),
        }
    }

    pub(crate) fn raw(mut self) -> Self {
        self.configs
            .extend(RAW_CONFIG.iter().map(|value| (*value).to_string()));
        self.envs.push(("GIT_ATTR_NOSYSTEM".into(), "1".into()));
        self
    }

    pub(crate) fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.envs.push((key.into(), value.into()));
        self
    }

    fn command<S: AsRef<std::ffi::OsStr>>(&self, args: &[S]) -> Command {
        let mut command = Command::new("git");
        vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x0800_0000);
        }
        command.arg("-C").arg(&self.cwd);
        for config in &self.configs {
            command.arg("-c").arg(config);
        }
        command
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            // Read-only commands must not refresh the source index.
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
        for (key, value) in &self.envs {
            command.env(key, value);
        }
        command
    }

    /// Runs git and returns stdout bytes; non-zero exit is an error.
    pub(crate) fn run<S: AsRef<std::ffi::OsStr>>(
        &self,
        step: &'static str,
        args: &[S],
    ) -> VibexResult<Vec<u8>> {
        self.run_with_stdin(step, args, None)
    }

    pub(crate) fn run_text<S: AsRef<std::ffi::OsStr>>(
        &self,
        step: &'static str,
        args: &[S],
    ) -> VibexResult<String> {
        let bytes = self.run(step, args)?;
        String::from_utf8(bytes).map_err(|_| {
            VibexError::process(self.error_code, "git output was not valid UTF-8")
                .with_diagnostic("step", step)
        })
    }

    /// Runs git and returns trimmed stdout, or `None` on non-zero exit.
    pub(crate) fn run_optional<S: AsRef<std::ffi::OsStr>>(
        &self,
        args: &[S],
    ) -> VibexResult<Option<String>> {
        let output = self
            .command(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| {
                VibexError::process("git_spawn_failed", "failed to spawn git")
                    .with_diagnostic("error", error.to_string())
            })?;
        if !output.status.success() {
            return Ok(None);
        }
        Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ))
    }

    pub(crate) fn run_with_stdin<S: AsRef<std::ffi::OsStr>>(
        &self,
        step: &'static str,
        args: &[S],
        stdin: Option<Vec<u8>>,
    ) -> VibexResult<Vec<u8>> {
        let mut command = self.command(args);
        command
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            VibexError::process("git_spawn_failed", "failed to spawn git")
                .with_diagnostic("error", error.to_string())
        })?;
        // Feed stdin from a thread so a large input never deadlocks against a
        // full stdout pipe.
        let writer = match (stdin, child.stdin.take()) {
            (Some(bytes), Some(mut pipe)) => Some(std::thread::spawn(move || {
                let _ = pipe.write_all(&bytes);
            })),
            _ => None,
        };
        let mut stderr_pipe = child.stderr.take();
        let stderr_reader = std::thread::spawn(move || {
            let mut buffer = Vec::new();
            if let Some(pipe) = stderr_pipe.as_mut() {
                let _ = pipe.read_to_end(&mut buffer);
            }
            buffer
        });
        let mut stdout = Vec::new();
        if let Some(mut pipe) = child.stdout.take() {
            let _ = pipe.read_to_end(&mut stdout);
        }
        let status = child.wait().map_err(|error| {
            VibexError::process("git_spawn_failed", "failed to wait for git")
                .with_diagnostic("error", error.to_string())
        })?;
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        let stderr = stderr_reader.join().unwrap_or_default();
        if !status.success() {
            let stderr = String::from_utf8_lossy(&stderr);
            let stderr: String = stderr
                .trim()
                .chars()
                .take(MAX_STDERR_DIAGNOSTIC_CHARS)
                .collect();
            return Err(VibexError::process(self.error_code, "git command failed")
                .with_diagnostic("step", step)
                .with_diagnostic("stderr", stderr));
        }
        Ok(stdout)
    }
}

/// Splits `-z` output into UTF-8 records; non-UTF-8 names are reported as
/// unrepresentable.
pub(crate) fn split_z(bytes: &[u8]) -> VibexResult<Vec<String>> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .map(|record| {
            String::from_utf8(record.to_vec()).map_err(|_| {
                VibexError::validation(
                    "snapshot_path_unrepresentable",
                    "a workspace path is not valid UTF-8",
                )
                .with_diagnostic("path", String::from_utf8_lossy(record).into_owned())
                .with_diagnostic("reason", "non_utf8")
            })
        })
        .collect()
}

/// Object id format of a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObjectFormat {
    Sha1,
    Sha256,
}

impl ObjectFormat {
    pub(crate) fn detect(git: &Git) -> VibexResult<Self> {
        Ok(
            match git
                .run_optional(&["rev-parse", "--show-object-format"])?
                .as_deref()
            {
                Some("sha256") => Self::Sha256,
                _ => Self::Sha1,
            },
        )
    }

    pub(crate) const fn manifest(self) -> SnapshotObjectFormat {
        match self {
            Self::Sha1 => SnapshotObjectFormat::Sha1,
            Self::Sha256 => SnapshotObjectFormat::Sha256,
        }
    }

    /// `git init` flag for repositories that must share this format, or
    /// `None` for the SHA-1 default (older gits lack `--object-format`).
    pub(crate) const fn init_flag(self) -> Option<&'static str> {
        match self {
            Self::Sha1 => None,
            Self::Sha256 => Some("--object-format=sha256"),
        }
    }

    /// Whether `value` is a full hex object id of this format.
    pub(crate) fn is_oid(self, value: &str) -> bool {
        value.len() == self.manifest().hex_len() && is_oid(value)
    }

    /// The git blob id of `content`.
    pub(crate) fn blob_oid(self, content: &[u8]) -> String {
        let mut hasher = BlobHasher::new(self, content.len() as u64);
        hasher.update(content);
        hasher.finish()
    }

    /// The git blob id of the file at `path`, streamed so large files are
    /// never held in memory.
    pub(crate) fn blob_oid_of_file(self, path: &Path, size: u64) -> std::io::Result<String> {
        let mut file = std::fs::File::open(path)?;
        let mut hasher = BlobHasher::new(self, size);
        let mut buffer = vec![0u8; 256 * 1024];
        let mut read_total = 0u64;
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            read_total += read as u64;
            hasher.update(&buffer[..read]);
        }
        if read_total != size {
            return Err(std::io::Error::other("file changed while hashing"));
        }
        Ok(hasher.finish())
    }
}

enum BlobHasher {
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
}

impl BlobHasher {
    fn new(format: ObjectFormat, size: u64) -> Self {
        use sha2::Digest as _;
        let header = format!("blob {size}\0");
        let mut hasher = match format {
            ObjectFormat::Sha1 => Self::Sha1(sha1::Sha1::new()),
            ObjectFormat::Sha256 => Self::Sha256(sha2::Sha256::new()),
        };
        hasher.update(header.as_bytes());
        hasher
    }

    fn update(&mut self, bytes: &[u8]) {
        use sha2::Digest as _;
        match self {
            Self::Sha1(hasher) => hasher.update(bytes),
            Self::Sha256(hasher) => hasher.update(bytes),
        }
    }

    fn finish(self) -> String {
        use sha2::Digest as _;
        match self {
            Self::Sha1(hasher) => crate::fsutil::hex(&hasher.finalize()),
            Self::Sha256(hasher) => crate::fsutil::hex(&hasher.finalize()),
        }
    }
}

/// Validates a hex object id of either format.
pub(crate) fn is_oid(value: &str) -> bool {
    (value.len() == 40 || value.len() == 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether git can write a reflog entry without an explicit identity.
pub(crate) fn needs_fallback_identity(git: &Git) -> VibexResult<bool> {
    Ok(git.run_optional(&["var", "GIT_COMMITTER_IDENT"])?.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_oids_match_git_for_both_formats_in_memory_and_streamed() {
        assert_eq!(
            ObjectFormat::Sha1.blob_oid(b""),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        );
        assert_eq!(
            ObjectFormat::Sha256.blob_oid(b""),
            "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
        );
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("blob");
        let content = vec![7u8; 300 * 1024];
        std::fs::write(&path, &content).unwrap();
        for format in [ObjectFormat::Sha1, ObjectFormat::Sha256] {
            assert_eq!(
                format
                    .blob_oid_of_file(&path, content.len() as u64)
                    .unwrap(),
                format.blob_oid(&content)
            );
            assert!(format.blob_oid_of_file(&path, 1).is_err());
        }
        assert!(ObjectFormat::Sha1.is_oid(&"a".repeat(40)));
        assert!(!ObjectFormat::Sha1.is_oid(&"a".repeat(64)));
        assert!(ObjectFormat::Sha256.is_oid(&"a".repeat(64)));
        assert!(!ObjectFormat::Sha256.is_oid(&"a".repeat(40)));
    }

    #[test]
    fn git_command_sanitizes_appimage_env_before_caller_overrides() {
        let source = include_str!("git.rs");
        let body = source
            .split("fn command<S: AsRef<std::ffi::OsStr>>")
            .nth(1)
            .and_then(|rest| rest.split("\n    /// Runs git").next())
            .expect("Git::command body");
        let sanitize_pos = body
            .find("sanitize_inherited_appimage_environment(&mut command)")
            .expect("Git::command must sanitize AppImage env");
        let envs_pos = body
            .find("for (key, value) in &self.envs")
            .expect("Git::command must apply self.envs");
        assert!(
            sanitize_pos < envs_pos,
            "AppImage sanitization must run before caller env overrides"
        );

        let temp = tempfile::tempdir().unwrap();
        let command = Git::new(temp.path(), "test_error")
            .env("APPDIR", "/custom/override")
            .command(&["--version"]);
        let envs: Vec<_> = command
            .get_envs()
            .map(|(k, v)| (k.to_os_string(), v.map(std::ffi::OsStr::to_os_string)))
            .collect();
        assert!(envs.contains(&(
            OsString::from("APPDIR"),
            Some(OsString::from("/custom/override"))
        )));
    }
}
