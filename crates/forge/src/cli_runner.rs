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
use tokio::sync::{Semaphore, broadcast};

use crate::error::{ForgeError, ForgeResult};
use crate::redaction::redact_text;

pub const DEFAULT_CLI_TIMEOUT_MS: u64 = 15_000;
pub const DEFAULT_MAX_STDOUT_BYTES: usize = 10 * 1024 * 1024;
pub const DEFAULT_MAX_STDERR_BYTES: usize = 1024 * 1024;
pub const MAX_CONCURRENT_PER_HOST: usize = 3;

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
            .expect("host semaphores lock poisoned");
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
        let stdin_task = child.stdin.take().map(|mut stdin| {
            tokio::spawn(async move {
                if let Some(bytes) = stdin_payload {
                    let _ = stdin.write_all(&bytes).await;
                }
                let _ = stdin.shutdown().await;
            })
        });

        let stdout_pipe = child
            .stdout
            .take()
            .ok_or_else(|| ForgeError::Io("failed to capture stdout".to_string()))?;
        let stderr_pipe = child
            .stderr
            .take()
            .ok_or_else(|| ForgeError::Io("failed to capture stderr".to_string()))?;

        let max_stdout = request.max_stdout_bytes;
        let max_stderr = request.max_stderr_bytes;
        let stdout_task = tokio::spawn(read_capped(stdout_pipe, max_stdout));
        let stderr_task = tokio::spawn(read_capped(stderr_pipe, max_stderr));

        let wait_result = tokio::time::timeout(
            Duration::from_millis(request.timeout_ms.max(100)),
            child.wait(),
        )
        .await;

        let status = match wait_result {
            Ok(Ok(status)) => status,
            Ok(Err(err)) => {
                drop(permit);
                return Err(ForgeError::Io(redact_text(&err.to_string())));
            }
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                drop(permit);
                return Err(ForgeError::Timeout {
                    program: request.program,
                    timeout_ms: request.timeout_ms,
                });
            }
        };

        if let Some(task) = stdin_task {
            let _ = task.await;
        }
        let (stdout_bytes, stdout_truncated) = stdout_task
            .await
            .map_err(|e| ForgeError::Io(format!("stdout join error: {e}")))?
            .map_err(|e| ForgeError::Io(redact_text(&e.to_string())))?;
        let (stderr_bytes, stderr_truncated) = stderr_task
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

async fn read_capped<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let mut truncated = false;
    loop {
        let n = reader.read(&mut buf).await?;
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
}
