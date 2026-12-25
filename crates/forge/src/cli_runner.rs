//! Hardened subprocess runner for Forge CLIs with per-host concurrency limiting,
//! in-flight read deduplication, timeouts, output caps, and secret-safe `Debug`.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{Semaphore, broadcast, watch};

use crate::error::{ForgeError, ForgeResult};
use crate::redaction::redact_text;

pub const DEFAULT_CLI_TIMEOUT_MS: u64 = 15_000;
pub const DEFAULT_MAX_STDOUT_BYTES: usize = 10 * 1024 * 1024;
pub const DEFAULT_MAX_STDERR_BYTES: usize = 1024 * 1024;
pub const MAX_CONCURRENT_PER_HOST: usize = 3;
const MAX_TRACKED_FORGE_HOSTS: usize = 256;
const POST_EXIT_PIPE_IDLE_TIMEOUT: Duration = Duration::from_millis(200);
const POST_EXIT_PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(2_000);

/// Parameterized Forge CLI invocation.
#[derive(Clone)]
pub struct CliRequest {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub stdin: Option<Vec<u8>>,
    /// Extra environment variables (values are redacted in `Debug`).
    pub extra_env: Vec<(String, String)>,
    pub timeout_ms: u64,
    pub max_stdout_bytes: usize,
    pub max_stderr_bytes: usize,
    /// Host bucket used for per-host concurrency semaphore limiting.
    pub host_key: Option<String>,
    /// Optional deduplication key for concurrent identical read requests.
    pub dedup_key: Option<String>,
}

impl CliRequest {
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            cwd: None,
            stdin: None,
            extra_env: Vec::new(),
            timeout_ms: DEFAULT_CLI_TIMEOUT_MS,
            max_stdout_bytes: DEFAULT_MAX_STDOUT_BYTES,
            max_stderr_bytes: DEFAULT_MAX_STDERR_BYTES,
            host_key: None,
            dedup_key: None,
        }
    }

    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn with_stdin(mut self, stdin: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(stdin.into());
        self
    }

    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_env.push((key.into(), value.into()));
        self
    }

    pub fn with_host(mut self, host: impl Into<String>) -> Self {
        self.host_key = Some(host.into());
        self
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn with_dedup_key(mut self, key: impl Into<String>) -> Self {
        self.dedup_key = Some(key.into());
        self
    }
}

impl fmt::Debug for CliRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let env_keys: Vec<&str> = self.extra_env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("CliRequest")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("stdin_bytes", &self.stdin.as_ref().map(Vec::len))
            .field("extra_env_keys", &env_keys)
            .field("timeout_ms", &self.timeout_ms)
            .field("host_key", &self.host_key)
            .field("dedup_key", &self.dedup_key)
            .finish()
    }
}

/// Captured subprocess output with truncation flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

impl CliOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

/// Abstract subprocess executor enabling deterministic mock tests.
#[async_trait]
pub trait CliRunner: Send + Sync {
    async fn run(&self, request: CliRequest) -> ForgeResult<CliOutput>;
}

type DedupResult = Result<CliOutput, String>;

/// Production `tokio::process` CLI runner with per-host semaphores & read coalescing.
#[derive(Default)]
pub struct TokioCliRunner {
    host_semaphores: Mutex<HashMap<String, Arc<Semaphore>>>,
    inflight_reads: Mutex<HashMap<String, broadcast::Sender<DedupResult>>>,
}

impl TokioCliRunner {
    pub fn new() -> Self {
        Self::default()
    }

    fn semaphore_for_host(&self, host: &str) -> Arc<Semaphore> {
        let key = host.trim().to_ascii_lowercase();
        let mut guard = self
            .host_semaphores
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(&key) {
            return Arc::clone(existing);
        }
        if guard.len() >= MAX_TRACKED_FORGE_HOSTS {
            guard.retain(|_, sem| {
                !(Arc::strong_count(sem) == 1 && sem.available_permits() == MAX_CONCURRENT_PER_HOST)
            });
            while guard.len() >= MAX_TRACKED_FORGE_HOSTS {
                let Some(evict_key) = guard
                    .iter()
                    .find(|(_, sem)| Arc::strong_count(sem) == 1)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                guard.remove(&evict_key);
            }
        }
        guard
            .entry(key)
            .or_insert_with(|| Arc::new(Semaphore::new(MAX_CONCURRENT_PER_HOST)))
            .clone()
    }

    async fn execute_uncached(&self, request: CliRequest) -> ForgeResult<CliOutput> {
        let permit = if let Some(host) = request.host_key.as_deref() {
            let sem = self.semaphore_for_host(host);
            Some(
                sem.acquire_owned()
                    .await
                    .map_err(|e| ForgeError::Io(format!("semaphore closed: {e}")))?,
            )
        } else {
            None
        };

        let mut cmd = Command::new(&request.program);
        vibex_core::process_environment::sanitize_inherited_appimage_environment(cmd.as_std_mut());
        cmd.args(&request.args)
            .stdin(if request.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            // Non-interactive environment defaults across GitHub, GitLab, and Git CLIs.
            .env("GH_PROMPT_DISABLED", "1")
            .env("GLAB_NO_PROMPT", "1")
            .env("NO_COLOR", "1")
            .env("CLICOLOR", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("PAGER", "cat")
            .env("GH_PAGER", "cat");

        if let Some(cwd) = &request.cwd {
            cmd.current_dir(cwd);
        }
        for (k, v) in &request.extra_env {
            cmd.env(k, v);
        }

        #[cfg(unix)]
        cmd.process_group(0);

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ForgeError::BinaryNotFound {
                    binary: request.program.clone(),
                }
            } else {
                ForgeError::Io(redact_text(&err.to_string()))
            }
        })?;

        let stdin_payload = request.stdin.clone();
        let mut stdin_task = child.stdin.take().map(|mut stdin| {
            AbortHandleGuard::new(tokio::spawn(async move {
                if let Some(bytes) = stdin_payload {
                    let _ = stdin.write_all(&bytes).await;
                }
                let _ = stdin.shutdown().await;
            }))
        });

        let stdout_pipe = child
            .stdout
            .take()
            .ok_or_else(|| ForgeError::Io("failed to capture stdout".to_string()))?;
        let stderr_pipe = child
            .stderr
            .take()
            .ok_or_else(|| ForgeError::Io("failed to capture stderr".to_string()))?;

        let (parent_exited_tx, parent_exited_rx) = watch::channel(false);
        let max_stdout = request.max_stdout_bytes;
        let max_stderr = request.max_stderr_bytes;
        let mut stdout_task = AbortHandleGuard::new(tokio::spawn(read_capped(
            stdout_pipe,
            max_stdout,
            parent_exited_rx.clone(),
        )));
        let mut stderr_task = AbortHandleGuard::new(tokio::spawn(read_capped(
            stderr_pipe,
            max_stderr,
            parent_exited_rx,
        )));

        let wait_result = tokio::time::timeout(
            Duration::from_millis(request.timeout_ms.max(100)),
            child.wait(),
        )
        .await;

        let status = match wait_result {
            Ok(Ok(status)) => status,
            Ok(Err(err)) => {
                if let Some(mut task) = stdin_task.take() {
                    task.abort();
                }
                stdout_task.abort();
                stderr_task.abort();
                drop(permit);
                return Err(ForgeError::Io(redact_text(&err.to_string())));
            }
            Err(_) => {
                #[cfg(unix)]
                if let Some(pid) = child.id() {
                    kill_process_group(pid);
                }
                let _ = child.kill().await;
                let _ = child.wait().await;
                if let Some(mut task) = stdin_task.take() {
                    task.abort();
                }
                stdout_task.abort();
                stderr_task.abort();
                drop(permit);
                return Err(ForgeError::Timeout {
                    program: request.program,
                    timeout_ms: request.timeout_ms,
                });
            }
        };

        let _ = parent_exited_tx.send(true);

        if let Some(mut guard) = stdin_task.take()
            && let Some(task) = guard.handle.as_mut()
        {
            if tokio::time::timeout(POST_EXIT_PIPE_IDLE_TIMEOUT, task)
                .await
                .is_ok()
            {
                guard.handle = None;
            } else {
                guard.abort();
            }
        }
        let (stdout_bytes, stdout_truncated) = stdout_task
            .join()
            .await
            .map_err(|e| ForgeError::Io(format!("stdout join error: {e}")))?
            .map_err(|e| ForgeError::Io(redact_text(&e.to_string())))?;
        let (stderr_bytes, stderr_truncated) = stderr_task
            .join()
            .await
            .map_err(|e| ForgeError::Io(format!("stderr join error: {e}")))?
            .map_err(|e| ForgeError::Io(redact_text(&e.to_string())))?;

        drop(permit);

        Ok(CliOutput {
            exit_code: status.code(),
            stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
            stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
            stdout_truncated,
            stderr_truncated,
        })
    }
}

struct AbortHandleGuard<T> {
    handle: Option<tokio::task::JoinHandle<T>>,
}

impl<T> AbortHandleGuard<T> {
    fn new(handle: tokio::task::JoinHandle<T>) -> Self {
        Self {
            handle: Some(handle),
        }
    }

    fn abort(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }

    async fn join(mut self) -> Result<T, tokio::task::JoinError> {
        let res = self
            .handle
            .as_mut()
            .expect("abort guard handle present")
            .await;
        self.handle = None;
        res
    }
}

impl<T> Drop for AbortHandleGuard<T> {
    fn drop(&mut self) {
        self.abort();
    }
}

#[cfg(unix)]
fn kill_process_group(leader: u32) {
    let Ok(group) = std::ffi::c_int::try_from(leader) else {
        return;
    };
    if group <= 0 {
        return;
    }
    unsafe extern "C" {
        fn killpg(pgrp: std::ffi::c_int, sig: std::ffi::c_int) -> std::ffi::c_int;
    }
    const SIGKILL: std::ffi::c_int = 9;
    // SAFETY: `killpg` only sends a signal. `group` belongs to the unreaped
    // leader of a process group this runner created with `process_group(0)`,
    // so the pgid cannot have been reused for another process.
    unsafe {
        let _ = killpg(group, SIGKILL);
    }
}

async fn read_capped<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
    mut parent_exited: watch::Receiver<bool>,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let mut truncated = false;
    let mut post_exit_deadline: Option<tokio::time::Instant> = None;

    loop {
        if post_exit_deadline.is_none() && *parent_exited.borrow_and_update() {
            post_exit_deadline = Some(tokio::time::Instant::now() + POST_EXIT_PIPE_DRAIN_TIMEOUT);
        }

        let n = if let Some(deadline) = post_exit_deadline {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let step_timeout = remaining.min(POST_EXIT_PIPE_IDLE_TIMEOUT);
            match tokio::time::timeout(step_timeout, reader.read(&mut buf)).await {
                Ok(res) => res?,
                Err(_) => break,
            }
        } else {
            tokio::select! {
                biased;
                res = reader.read(&mut buf) => res?,
                changed = parent_exited.changed() => {
                    if changed.is_err() || *parent_exited.borrow_and_update() {
                        post_exit_deadline =
                            Some(tokio::time::Instant::now() + POST_EXIT_PIPE_DRAIN_TIMEOUT);
                    }
                    continue;
                }
            }
        };

        if n == 0 {
            break;
        }
        if out.len() < max_bytes {
            let remaining = max_bytes - out.len();
            let to_copy = n.min(remaining);
            out.extend_from_slice(&buf[..to_copy]);
            if to_copy < n {
                truncated = true;
            }
        } else {
            truncated = true;
        }
    }
    Ok((out, truncated))
}

struct InflightReadGuard<'a> {
    inflight_reads: &'a Mutex<HashMap<String, broadcast::Sender<DedupResult>>>,
    dedup_key: String,
    finished: bool,
}

impl<'a> InflightReadGuard<'a> {
    fn new(
        inflight_reads: &'a Mutex<HashMap<String, broadcast::Sender<DedupResult>>>,
        dedup_key: String,
    ) -> Self {
        Self {
            inflight_reads,
            dedup_key,
            finished: false,
        }
    }

    fn finish(mut self, res: &ForgeResult<CliOutput>) {
        self.finished = true;
        let tx = {
            let mut guard = self
                .inflight_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.remove(&self.dedup_key)
        };
        if let Some(tx) = tx {
            let payload = match res {
                Ok(out) => Ok(out.clone()),
                Err(err) => Err(err.to_string()),
            };
            let _ = tx.send(payload);
        }
    }
}

impl Drop for InflightReadGuard<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let removed = {
            let mut guard = self
                .inflight_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.remove(&self.dedup_key)
        };
        drop(removed);
    }
}

impl TokioCliRunner {
    async fn run_deduped<F, Fut>(
        &self,
        dedup_key: String,
        program: &str,
        wait_timeout: Duration,
        execute: F,
    ) -> ForgeResult<CliOutput>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = ForgeResult<CliOutput>>,
    {
        let (existing_rx, leader_guard) = {
            let mut guard = self
                .inflight_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(tx) = guard.get(&dedup_key) {
                (Some(tx.subscribe()), None)
            } else {
                let (tx, _rx) = broadcast::channel(4);
                guard.insert(dedup_key.clone(), tx);
                (
                    None,
                    Some(InflightReadGuard::new(&self.inflight_reads, dedup_key)),
                )
            }
        };

        if let Some(mut rx) = existing_rx {
            return match tokio::time::timeout(wait_timeout, rx.recv()).await {
                Ok(Ok(Ok(out))) => Ok(out),
                Ok(Ok(Err(msg))) => Err(ForgeError::CommandFailed {
                    exit_code: None,
                    message: msg,
                    definitely_not_executed: true,
                }),
                Ok(Err(_)) => execute().await,
                Err(_) => Err(ForgeError::Timeout {
                    program: program.to_string(),
                    timeout_ms: wait_timeout.as_millis().min(u64::MAX as u128) as u64,
                }),
            };
        }

        let leader_guard = leader_guard.expect("leader guard must exist when not following");
        let res = execute().await;
        leader_guard.finish(&res);
        res
    }
}

#[async_trait]
impl CliRunner for TokioCliRunner {
    async fn run(&self, request: CliRequest) -> ForgeResult<CliOutput> {
        let Some(dedup_key) = request.dedup_key.clone() else {
            return self.execute_uncached(request).await;
        };
        let program = request.program.clone();
        let wait_timeout = Duration::from_millis(request.timeout_ms.max(100)).saturating_mul(2);
        self.run_deduped(dedup_key, &program, wait_timeout, || {
            self.execute_uncached(request)
        })
        .await
    }
}

type MockCliMatcher = Box<dyn Fn(&CliRequest) -> bool + Send>;
type MockCliResponse = (MockCliMatcher, ForgeResult<CliOutput>);

/// Deterministic mock CLI runner for unit and integration tests.
#[derive(Default)]
pub struct MockCliRunner {
    responses: Mutex<Vec<MockCliResponse>>,
    recorded: Mutex<Vec<CliRequest>>,
}

impl MockCliRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_match<F>(&self, matcher: F, response: ForgeResult<CliOutput>)
    where
        F: Fn(&CliRequest) -> bool + Send + 'static,
    {
        self.responses
            .lock()
            .expect("mock lock")
            .push((Box::new(matcher), response));
    }

    pub fn push_ok_json(&self, arg_contains: &'static str, stdout: impl Into<String>) {
        let out = CliOutput {
            exit_code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
            stdout_truncated: false,
            stderr_truncated: false,
        };
        self.push_match(
            move |req| req.args.iter().any(|a| a.contains(arg_contains)),
            Ok(out),
        );
    }

    pub fn recorded_requests(&self) -> Vec<CliRequest> {
        self.recorded.lock().expect("mock lock").clone()
    }
}

#[async_trait]
impl CliRunner for MockCliRunner {
    async fn run(&self, request: CliRequest) -> ForgeResult<CliOutput> {
        self.recorded
            .lock()
            .expect("mock lock")
            .push(request.clone());
        let mut guard = self.responses.lock().expect("mock lock");
        if let Some(pos) = guard.iter().position(|(m, _)| m(&request)) {
            let (_, resp) = guard.remove(pos);
            resp
        } else {
            Err(ForgeError::CommandFailed {
                exit_code: Some(1),
                message: format!("unmatched mock cli request: {:?}", request.args),
                definitely_not_executed: true,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::Notify;

    use super::*;

    fn ok_output(stdout: &str) -> CliOutput {
        CliOutput {
            exit_code: Some(0),
            stdout: stdout.to_string(),
            stderr: String::new(),
            stdout_truncated: false,
            stderr_truncated: false,
        }
    }

    async fn wait_for_follower_subscribed(runner: &TokioCliRunner, key: &str) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let count = runner
                    .inflight_reads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(key)
                    .map(broadcast::Sender::receiver_count)
                    .unwrap_or(0);
                if count >= 1 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("follower should subscribe to in-flight broadcast sender");
    }

    #[test]
    fn debug_redacts_env_values() {
        let req = CliRequest::new("gh", vec!["auth".into(), "status".into()])
            .with_env("GH_TOKEN", "ghp_supersecret_token_value");
        let debug = format!("{req:?}");
        assert!(debug.contains("GH_TOKEN"));
        assert!(!debug.contains("ghp_supersecret_token_value"));
    }

    #[tokio::test]
    async fn mock_runner_matches_and_records() {
        let mock = MockCliRunner::new();
        mock.push_ok_json("--version", "gh version 2.67.0 (2025-02-01)\n");
        let out = mock
            .run(CliRequest::new("gh", vec!["--version".into()]))
            .await
            .unwrap();
        assert!(out.success());
        assert!(out.stdout.contains("2.67.0"));
        assert_eq!(mock.recorded_requests().len(), 1);
    }

    #[tokio::test]
    async fn dedup_leader_shares_result_and_clears_inflight_reads() {
        let runner = Arc::new(TokioCliRunner::new());
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let executions = Arc::new(AtomicUsize::new(0));
        let key = "pr:detail:42";

        let leader = {
            let runner = Arc::clone(&runner);
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            let executions = Arc::clone(&executions);
            tokio::spawn(async move {
                runner
                    .run_deduped(key.to_string(), "gh", Duration::from_secs(2), || async {
                        executions.fetch_add(1, Ordering::SeqCst);
                        started.notify_one();
                        release.notified().await;
                        Ok(ok_output("leader-shared-result"))
                    })
                    .await
            })
        };

        started.notified().await;

        let follower = {
            let runner = Arc::clone(&runner);
            let executions = Arc::clone(&executions);
            tokio::spawn(async move {
                runner
                    .run_deduped(key.to_string(), "gh", Duration::from_secs(2), || async {
                        executions.fetch_add(1, Ordering::SeqCst);
                        Ok(ok_output("follower-fallback"))
                    })
                    .await
            })
        };

        wait_for_follower_subscribed(&runner, key).await;
        release.notify_one();

        let leader_out = leader.await.expect("leader join").expect("leader ok");
        let follower_out = follower.await.expect("follower join").expect("follower ok");
        assert_eq!(leader_out.stdout, "leader-shared-result");
        assert_eq!(follower_out.stdout, "leader-shared-result");
        assert_eq!(executions.load(Ordering::SeqCst), 1);
        assert!(
            runner
                .inflight_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty(),
            "inflight_reads must be empty after leader completion"
        );
    }

    #[tokio::test]
    async fn dedup_cancelled_leader_cleans_inflight_and_unblocks_follower_and_next_request() {
        let runner = Arc::new(TokioCliRunner::new());
        let started = Arc::new(Notify::new());
        let key = "pr:detail:cancelled";

        let leader = {
            let runner = Arc::clone(&runner);
            let started = Arc::clone(&started);
            tokio::spawn(async move {
                runner
                    .run_deduped(key.to_string(), "gh", Duration::from_secs(2), || async {
                        started.notify_one();
                        std::future::pending::<ForgeResult<CliOutput>>().await
                    })
                    .await
            })
        };

        started.notified().await;
        assert!(
            runner
                .inflight_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(key)
        );

        let follower = {
            let runner = Arc::clone(&runner);
            tokio::spawn(async move {
                runner
                    .run_deduped(key.to_string(), "gh", Duration::from_secs(2), || async {
                        Ok(ok_output("follower-fallback-ok"))
                    })
                    .await
            })
        };

        wait_for_follower_subscribed(&runner, key).await;

        // Abort/drop the leader future mid-flight.
        leader.abort();
        let join_err = leader.await.expect_err("leader task should be cancelled");
        assert!(join_err.is_cancelled());

        assert!(
            runner
                .inflight_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty(),
            "RAII guard must remove dedup_key immediately when leader is dropped"
        );

        let follower_out = tokio::time::timeout(Duration::from_secs(2), follower)
            .await
            .expect("follower must not hang after leader cancellation")
            .expect("follower join")
            .expect("follower fallback must succeed");
        assert_eq!(follower_out.stdout, "follower-fallback-ok");

        // Subsequent request with the same key must not block either.
        let next_out = tokio::time::timeout(
            Duration::from_secs(2),
            runner.run_deduped(key.to_string(), "gh", Duration::from_secs(2), || async {
                Ok(ok_output("subsequent-ok"))
            }),
        )
        .await
        .expect("subsequent request must not hang")
        .expect("subsequent request must succeed");
        assert_eq!(next_out.stdout, "subsequent-ok");
        assert!(
            runner
                .inflight_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        );
    }

    #[tokio::test]
    async fn dedup_panicking_leader_cleans_inflight_and_unblocks_follower() {
        let runner = Arc::new(TokioCliRunner::new());
        let started = Arc::new(Notify::new());
        let trigger_panic = Arc::new(Notify::new());
        let key = "pr:detail:panic";

        let leader = {
            let runner = Arc::clone(&runner);
            let started = Arc::clone(&started);
            let trigger_panic = Arc::clone(&trigger_panic);
            tokio::spawn(async move {
                runner
                    .run_deduped(key.to_string(), "gh", Duration::from_secs(2), || async {
                        started.notify_one();
                        trigger_panic.notified().await;
                        panic!("simulated leader panic");
                    })
                    .await
            })
        };

        started.notified().await;

        let follower = {
            let runner = Arc::clone(&runner);
            tokio::spawn(async move {
                runner
                    .run_deduped(key.to_string(), "gh", Duration::from_secs(2), || async {
                        Ok(ok_output("post-panic-fallback"))
                    })
                    .await
            })
        };

        wait_for_follower_subscribed(&runner, key).await;
        trigger_panic.notify_one();

        let join_err = leader.await.expect_err("leader task should panic");
        assert!(join_err.is_panic());

        let follower_out = tokio::time::timeout(Duration::from_secs(2), follower)
            .await
            .expect("follower must not hang after leader panic")
            .expect("follower join")
            .expect("follower fallback must succeed");
        assert_eq!(follower_out.stdout, "post-panic-fallback");
        assert!(
            runner
                .inflight_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        );
    }

    #[tokio::test]
    async fn dedup_follower_times_out_with_forge_timeout() {
        let runner = Arc::new(TokioCliRunner::new());
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let key = "pr:detail:slow-leader";

        let leader = {
            let runner = Arc::clone(&runner);
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            tokio::spawn(async move {
                runner
                    .run_deduped(key.to_string(), "gh", Duration::from_secs(2), || async {
                        started.notify_one();
                        release.notified().await;
                        Ok(ok_output("slow-leader-done"))
                    })
                    .await
            })
        };

        started.notified().await;

        let err = runner
            .run_deduped(key.to_string(), "gh", Duration::from_millis(50), || async {
                Ok(ok_output("unexpected-fallback"))
            })
            .await
            .expect_err("follower should time out waiting for slow leader");
        match err {
            ForgeError::Timeout {
                program,
                timeout_ms,
            } => {
                assert_eq!(program, "gh");
                assert_eq!(timeout_ms, 50);
            }
            other => panic!("expected ForgeError::Timeout, got {other:?}"),
        }

        release.notify_one();
        let leader_out = leader.await.expect("leader join").expect("leader ok");
        assert_eq!(leader_out.stdout, "slow-leader-done");
        assert!(
            runner
                .inflight_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        );
    }

    #[test]
    fn semaphore_for_host_recovers_from_poisoned_mutex() {
        let runner = Arc::new(TokioCliRunner::new());
        let poisoned = Arc::clone(&runner);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned.host_semaphores.lock().unwrap();
            panic!("poison host_semaphores");
        })
        .join();

        let sem = runner.semaphore_for_host("GitHub.com");
        assert_eq!(sem.available_permits(), MAX_CONCURRENT_PER_HOST);
    }

    #[cfg(unix)]
    fn unix_process_exists(pid: u32) -> bool {
        let Ok(pid) = std::ffi::c_int::try_from(pid) else {
            return false;
        };
        if pid <= 0 {
            return false;
        }
        unsafe extern "C" {
            fn kill(pid: std::ffi::c_int, sig: std::ffi::c_int) -> std::ffi::c_int;
        }
        // SAFETY: signal 0 checks process existence without sending a signal.
        unsafe { kill(pid, 0) == 0 }
    }

    #[cfg(unix)]
    fn unix_kill_pid(pid: u32) {
        let Ok(pid) = std::ffi::c_int::try_from(pid) else {
            return;
        };
        if pid <= 0 {
            return;
        }
        unsafe extern "C" {
            fn kill(pid: std::ffi::c_int, sig: std::ffi::c_int) -> std::ffi::c_int;
        }
        const SIGKILL: std::ffi::c_int = 9;
        // SAFETY: test cleanup for spawned background helper process.
        unsafe {
            let _ = kill(pid, SIGKILL);
        }
    }

    #[cfg(unix)]
    struct TestPidFileGuard {
        path: PathBuf,
    }

    #[cfg(unix)]
    impl TestPidFileGuard {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "vibex-forge-cli-test-{label}-{}-{seq}.pid",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&path);
            Self { path }
        }

        fn read_pid(&self) -> Option<u32> {
            std::fs::read_to_string(&self.path)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
        }
    }

    #[cfg(unix)]
    impl Drop for TestPidFileGuard {
        fn drop(&mut self) {
            if let Some(pid) = self.read_pid() {
                unix_kill_pid(pid);
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn post_exit_grandchild_holding_pipes_returns_promptly_and_releases_permit() {
        let runner = TokioCliRunner::new();
        let pid_file = TestPidFileGuard::new("post-exit");
        let host = "post-exit-drain.example";

        let started = std::time::Instant::now();
        let req = CliRequest::new(
            "sh",
            vec![
                "-c".into(),
                "printf 'hello-from-parent\\n'; printf 'warn-from-parent\\n' >&2; sleep 30 & printf '%s' \"$!\" > \"$PID_FILE\"; exit 0"
                    .into(),
            ],
        )
        .with_host(host)
        .with_timeout_ms(10_000)
        .with_env("PID_FILE", pid_file.path.to_string_lossy().into_owned());

        let out = runner
            .run(req)
            .await
            .expect("command with background grandchild should still complete");
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_secs(2),
            "expected bounded post-exit drain (< 2s), took {elapsed:?}"
        );
        assert_eq!(out.exit_code, Some(0));
        assert_eq!(out.stdout, "hello-from-parent\n");
        assert_eq!(out.stderr, "warn-from-parent\n");

        // Verify the per-host semaphore permit was released cleanly.
        let sem = runner.semaphore_for_host(host);
        assert_eq!(sem.available_permits(), MAX_CONCURRENT_PER_HOST);
        let _permits: Vec<_> = (0..MAX_CONCURRENT_PER_HOST)
            .map(|_| {
                sem.try_acquire()
                    .expect("all per-host permits must be released")
            })
            .collect();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_kills_process_group_aborts_pipe_tasks_and_releases_permit() {
        let runner = TokioCliRunner::new();
        let pid_file = TestPidFileGuard::new("timeout-pg");
        let host = "timeout-pg.example";

        let started = std::time::Instant::now();
        let req = CliRequest::new(
            "sh",
            vec![
                "-c".into(),
                "sleep 30 & printf '%s' \"$!\" > \"$PID_FILE\"; wait".into(),
            ],
        )
        .with_host(host)
        .with_stdin(vec![b'x'; 256 * 1024])
        .with_timeout_ms(250)
        .with_env("PID_FILE", pid_file.path.to_string_lossy().into_owned());

        let err = runner
            .run(req)
            .await
            .expect_err("stalled command must time out");
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_secs(2),
            "expected prompt timeout return (< 2s), took {elapsed:?}"
        );
        match err {
            ForgeError::Timeout {
                program,
                timeout_ms,
            } => {
                assert_eq!(program, "sh");
                assert_eq!(timeout_ms, 250);
            }
            other => panic!("expected ForgeError::Timeout, got {other:?}"),
        }

        // Per-host semaphore permit must be released after timeout.
        let sem = runner.semaphore_for_host(host);
        assert_eq!(sem.available_permits(), MAX_CONCURRENT_PER_HOST);

        // Grandchild in the child's process group must have been killed on timeout.
        if let Some(grandchild_pid) = pid_file.read_pid() {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            while unix_process_exists(grandchild_pid) && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(
                !unix_process_exists(grandchild_pid),
                "grandchild pid {grandchild_pid} should be killed with its process group on timeout"
            );
        }
    }

    #[tokio::test]
    async fn semaphore_for_host_prunes_idle_entries_at_cap_and_preserves_active_hosts() {
        let runner = TokioCliRunner::new();

        // Acquire permits on two active hosts so they stay in-flight.
        let active_a_sem = runner.semaphore_for_host("active-a.example");
        let active_a_permit = Arc::clone(&active_a_sem)
            .acquire_owned()
            .await
            .expect("acquire active-a");
        let active_b_sem = runner.semaphore_for_host("active-b.example");
        let active_b_permit = Arc::clone(&active_b_sem)
            .acquire_owned()
            .await
            .expect("acquire active-b");

        // Fill up to the 256-host cap with idle hosts whose Arcs are dropped immediately.
        for idx in 0..(MAX_TRACKED_FORGE_HOSTS - 2) {
            let _ = runner.semaphore_for_host(&format!("idle-{idx}.example"));
        }
        assert_eq!(
            runner
                .host_semaphores
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            MAX_TRACKED_FORGE_HOSTS
        );

        // Accessing an already-tracked host does not prune.
        let _ = runner.semaphore_for_host("idle-0.example");
        assert_eq!(
            runner
                .host_semaphores
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            MAX_TRACKED_FORGE_HOSTS
        );

        // Adding a new host at the cap prunes all idle entries while keeping active hosts intact.
        let new_sem = runner.semaphore_for_host("new-host.example");
        assert_eq!(new_sem.available_permits(), MAX_CONCURRENT_PER_HOST);
        {
            let guard = runner
                .host_semaphores
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert_eq!(guard.len(), 3);
            assert!(guard.contains_key("active-a.example"));
            assert!(guard.contains_key("active-b.example"));
            assert!(guard.contains_key("new-host.example"));
            assert!(!guard.contains_key("idle-0.example"));
        }
        assert!(Arc::ptr_eq(
            &active_a_sem,
            &runner.semaphore_for_host("active-a.example")
        ));
        assert!(Arc::ptr_eq(
            &active_b_sem,
            &runner.semaphore_for_host("active-b.example")
        ));
        assert_eq!(
            active_a_sem.available_permits(),
            MAX_CONCURRENT_PER_HOST - 1
        );
        assert_eq!(
            active_b_sem.available_permits(),
            MAX_CONCURRENT_PER_HOST - 1
        );

        drop(active_a_permit);
        drop(active_b_permit);

        // Fallback eviction: when all 256 entries have fewer than MAX_CONCURRENT_PER_HOST
        // permits, an unheld entry (strong_count == 1) is evicted without disturbing held entries.
        let runner_full = TokioCliRunner::new();
        let mut held_permits = Vec::with_capacity(MAX_TRACKED_FORGE_HOSTS - 1);
        let mut held_sems = Vec::with_capacity(MAX_TRACKED_FORGE_HOSTS - 1);
        for idx in 0..(MAX_TRACKED_FORGE_HOSTS - 1) {
            let sem = runner_full.semaphore_for_host(&format!("held-{idx}.example"));
            let permit = Arc::clone(&sem)
                .acquire_owned()
                .await
                .expect("acquire held");
            held_sems.push(sem);
            held_permits.push(permit);
        }
        {
            let unheld = runner_full.semaphore_for_host("unheld-depleted.example");
            let forgotten = unheld.acquire_owned().await.expect("acquire unheld");
            forgotten.forget();
        }
        assert_eq!(
            runner_full
                .host_semaphores
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            MAX_TRACKED_FORGE_HOSTS
        );

        let _replacement = runner_full.semaphore_for_host("replacement.example");
        {
            let guard = runner_full
                .host_semaphores
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert_eq!(guard.len(), MAX_TRACKED_FORGE_HOSTS);
            assert!(!guard.contains_key("unheld-depleted.example"));
            assert!(guard.contains_key("replacement.example"));
        }
        for (idx, sem) in held_sems.iter().enumerate() {
            assert!(Arc::ptr_eq(
                sem,
                &runner_full.semaphore_for_host(&format!("held-{idx}.example"))
            ));
        }
        drop(held_permits);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "invoked as a child process by execute_uncached AppImage sanitization test"]
    async fn execute_uncached_appimage_sanitization_helper() {
        if std::env::var_os("VIBEX_TEST_FORGE_APPIMAGE").is_none() {
            return;
        }
        let runner = TokioCliRunner::new();
        let probe_script = "printf 'LD=%s|PYHOME=%s|PYPATH=%s|APPDIR=%s|APPIMAGE=%s|EXTRA=%s' \
            \"${LD_LIBRARY_PATH:-<unset>}\" \
            \"${PYTHONHOME:-<unset>}\" \
            \"${PYTHONPATH:-<unset>}\" \
            \"${APPDIR:-<unset>}\" \
            \"${APPIMAGE:-<unset>}\" \
            \"${FORGE_EXTRA_ENV:-<unset>}\"";

        let sanitized = runner
            .run(
                CliRequest::new("sh", vec!["-c".into(), probe_script.into()])
                    .with_env("FORGE_EXTRA_ENV", "explicit-value"),
            )
            .await
            .expect("sanitized sh execution should succeed");
        assert!(sanitized.success());
        assert_eq!(
            sanitized.stdout,
            "LD=/opt/host/lib|PYHOME=<unset>|PYPATH=/opt/host/py|APPDIR=<unset>|APPIMAGE=<unset>|EXTRA=explicit-value"
        );

        // Explicit request.extra_env entries applied after sanitization must be preserved.
        let overridden = runner
            .run(
                CliRequest::new("sh", vec!["-c".into(), probe_script.into()])
                    .with_env("LD_LIBRARY_PATH", "/opt/explicit/lib")
                    .with_env("PYTHONHOME", "/opt/explicit/python")
                    .with_env("FORGE_EXTRA_ENV", "override-ok"),
            )
            .await
            .expect("extra_env override execution should succeed");
        assert!(overridden.success());
        assert_eq!(
            overridden.stdout,
            "LD=/opt/explicit/lib|PYHOME=/opt/explicit/python|PYPATH=/opt/host/py|APPDIR=<unset>|APPIMAGE=<unset>|EXTRA=override-ok"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn execute_uncached_sanitizes_appimage_env_and_preserves_extra_env() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli_runner::tests::execute_uncached_appimage_sanitization_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_TEST_FORGE_APPIMAGE", "1")
            .env("APPDIR", "/opt/.mount_vibex-forge-test")
            .env("APPIMAGE", "/opt/Vibex.AppImage")
            .env(
                "LD_LIBRARY_PATH",
                "/opt/.mount_vibex-forge-test/usr/lib:/opt/host/lib",
            )
            .env("PYTHONHOME", "/opt/.mount_vibex-forge-test/usr")
            .env(
                "PYTHONPATH",
                "/opt/.mount_vibex-forge-test/usr/share/pyshared:/opt/host/py",
            )
            .output()
            .expect("spawn forge AppImage sanitization test helper");
        assert!(
            output.status.success(),
            "forge AppImage helper failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
