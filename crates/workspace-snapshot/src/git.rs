//! Minimal git CLI runner for the snapshot packer/unpacker.
//!
//! The snapshot needs raw byte output, stdin, per-call environment and `-c`
//! overrides, which `vibex-git`'s internal helpers do not expose.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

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

    /// The git blob id of `content`.
    pub(crate) fn blob_oid(self, content: &[u8]) -> String {
        let header = format!("blob {}\0", content.len());
        match self {
            Self::Sha1 => {
                use sha1::{Digest, Sha1};
                let mut hasher = Sha1::new();
                hasher.update(header.as_bytes());
                hasher.update(content);
                crate::fsutil::hex(&hasher.finalize())
            }
            Self::Sha256 => {
                use sha2::{Digest, Sha256};
                let mut hasher = Sha256::new();
                hasher.update(header.as_bytes());
                hasher.update(content);
                crate::fsutil::hex(&hasher.finalize())
            }
        }
    }
}

/// Validates a hex object id.
pub(crate) fn is_oid(value: &str) -> bool {
    (value.len() == 40 || value.len() == 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether git can write a reflog entry without an explicit identity.
pub(crate) fn needs_fallback_identity(git: &Git) -> VibexResult<bool> {
    Ok(git.run_optional(&["var", "GIT_COMMITTER_IDENT"])?.is_none())
}
