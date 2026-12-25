//! Minimal git CLI runner for the snapshot packer/unpacker.
//!
//! The snapshot needs raw byte output, stdin, per-call environment and `-c`
//! overrides, which `vibex-git`'s internal helpers do not expose.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use vibex_core::workspace_snapshot::SnapshotObjectFormat;
use vibex_core::{VibexError, VibexResult};

const MAX_STDERR_DIAGNOSTIC_CHARS: usize = 600;
const MAX_STDERR_CAPTURE_BYTES: usize = 64 * 1024;
const MAX_OPTIONAL_STDOUT_BYTES: usize = 1024 * 1024;
const MAX_GIT_STDOUT_BYTES: usize = 64 * 1024 * 1024;
const GIT_OPTIONAL_TIMEOUT: Duration = Duration::from_secs(30);
const GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(10);

pub(crate) fn read_bounded_and_drain<R: Read>(mut reader: R, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut captured = Vec::new();
    let mut exceeded = false;
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if captured.len() < max_bytes {
                    let remaining = max_bytes - captured.len();
                    let take = n.min(remaining);
                    captured.extend_from_slice(&chunk[..take]);
                    if take < n {
                        exceeded = true;
                    }
                } else {
                    exceeded = true;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (captured, exceeded)
}

pub(crate) fn wait_child_with_timeout(
    child: &mut Child,
    timeout: Duration,
) -> std::io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let now = Instant::now();
        if now >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(PROCESS_POLL_INTERVAL.min(deadline - now));
    }
}

struct BoundedCommandOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stdout_exceeded: bool,
    stderr: Vec<u8>,
}

fn run_command_bounded(
    mut command: Command,
    stdin: Option<Vec<u8>>,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
    timeout: Duration,
    error_code: &'static str,
    step: &'static str,
) -> VibexResult<BoundedCommandOutput> {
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
    // full stdout/stderr pipe.
    let writer = match (stdin, child.stdin.take()) {
        (Some(bytes), Some(mut pipe)) => Some(std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        })),
        _ => None,
    };
    let stdout_pipe = child.stdout.take();
    let stdout_reader = std::thread::spawn(move || match stdout_pipe {
        Some(pipe) => read_bounded_and_drain(pipe, max_stdout_bytes),
        None => (Vec::new(), false),
    });
    let stderr_pipe = child.stderr.take();
    let stderr_reader = std::thread::spawn(move || match stderr_pipe {
        Some(pipe) => read_bounded_and_drain(pipe, max_stderr_bytes).0,
        None => Vec::new(),
    });

    let status = match wait_child_with_timeout(&mut child, timeout) {
        Ok(Some(status)) => status,
        Ok(None) => {
            if let Some(writer) = writer {
                let _ = writer.join();
            }
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(VibexError::process(error_code, "git command timed out")
                .with_diagnostic("step", step)
                .with_diagnostic("timeoutSecs", timeout.as_secs().to_string()));
        }
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(writer) = writer {
                let _ = writer.join();
            }
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(
                VibexError::process("git_spawn_failed", "failed to wait for git")
                    .with_diagnostic("error", error.to_string()),
            );
        }
    };
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let (stdout, stdout_exceeded) = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    Ok(BoundedCommandOutput {
        status,
        stdout,
        stdout_exceeded,
        stderr,
    })
}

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
        let output = run_command_bounded(
            self.command(args),
            None,
            MAX_OPTIONAL_STDOUT_BYTES,
            MAX_STDERR_CAPTURE_BYTES,
            GIT_OPTIONAL_TIMEOUT,
            self.error_code,
            "git_optional",
        )?;
        if output.stdout_exceeded {
            return Err(
                VibexError::process(self.error_code, "git output exceeded safety limit")
                    .with_diagnostic("step", "git_optional"),
            );
        }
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
        let output = run_command_bounded(
            self.command(args),
            stdin,
            MAX_GIT_STDOUT_BYTES,
            MAX_STDERR_CAPTURE_BYTES,
            GIT_COMMAND_TIMEOUT,
            self.error_code,
            step,
        )?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr: String = stderr
                .trim()
                .chars()
                .take(MAX_STDERR_DIAGNOSTIC_CHARS)
                .collect();
            return Err(VibexError::process(self.error_code, "git command failed")
                .with_diagnostic("step", step)
                .with_diagnostic("stderr", stderr));
        }
        if output.stdout_exceeded {
            return Err(
                VibexError::process(self.error_code, "git output exceeded safety limit")
                    .with_diagnostic("step", step),
            );
        }
        Ok(output.stdout)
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

    #[test]
    fn read_bounded_and_drain_caps_capture_and_drains_oversized_input() {
        let input = vec![b'x'; MAX_STDERR_CAPTURE_BYTES * 4 + 123];
        let mut cursor = std::io::Cursor::new(&input);
        let (captured, exceeded) = read_bounded_and_drain(&mut cursor, MAX_STDERR_CAPTURE_BYTES);
        assert!(exceeded);
        assert_eq!(captured.len(), MAX_STDERR_CAPTURE_BYTES);
        assert_eq!(cursor.position() as usize, input.len());

        let small = b"hello world";
        let (captured_small, exceeded_small) =
            read_bounded_and_drain(std::io::Cursor::new(small), MAX_STDERR_CAPTURE_BYTES);
        assert!(!exceeded_small);
        assert_eq!(captured_small, small);
    }

    #[cfg(unix)]
    #[test]
    fn run_command_bounded_drains_oversized_stderr_and_caps_stdout() {
        // Produce 256 KiB on stderr (larger than OS pipe buffer and 64 KiB cap)
        // and verify the child never blocks on a full stderr pipe.
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "dd if=/dev/zero bs=4096 count=64 2>/dev/null | tr '\\0' 'E' >&2",
        ]);
        let output = run_command_bounded(
            cmd,
            None,
            MAX_OPTIONAL_STDOUT_BYTES,
            MAX_STDERR_CAPTURE_BYTES,
            Duration::from_secs(10),
            "test_error",
            "stderr_drain",
        )
        .expect("oversized stderr must drain without hanging");
        assert!(output.status.success());
        assert_eq!(output.stderr.len(), MAX_STDERR_CAPTURE_BYTES);
        assert!(output.stderr.iter().all(|b| *b == b'E'));

        // Produce stdout above a small cap and verify `stdout_exceeded` is set
        // while draining the remaining output cleanly to EOF.
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "dd if=/dev/zero bs=4096 count=32 2>/dev/null | tr '\\0' 'O'",
        ]);
        let output = run_command_bounded(
            cmd,
            None,
            1024,
            MAX_STDERR_CAPTURE_BYTES,
            Duration::from_secs(10),
            "test_error",
            "stdout_cap",
        )
        .expect("oversized stdout must drain cleanly");
        assert!(output.status.success());
        assert!(output.stdout_exceeded);
        assert_eq!(output.stdout.len(), 1024);
    }

    #[cfg(unix)]
    #[test]
    fn run_command_bounded_kills_timed_out_child() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let start = Instant::now();
        let err = run_command_bounded(
            cmd,
            None,
            MAX_OPTIONAL_STDOUT_BYTES,
            MAX_STDERR_CAPTURE_BYTES,
            Duration::from_millis(100),
            "snapshot_git_timeout_test",
            "sleep_step",
        )
        .err()
        .expect("command exceeding timeout must fail");
        assert_eq!(err.code, "snapshot_git_timeout_test");
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed-out child must be killed promptly"
        );
    }
}
