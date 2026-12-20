//! Spawning a job and tearing its process tree down.
//!
//! A job runs as the leader of its own process group, with a cleared
//! environment, stdin closed and both output streams piped. Teardown signals
//! the whole group: `SIGTERM`, then `SIGKILL` after a grace period, and once
//! more `SIGKILL` after the leader is gone so a background child that kept
//! the group alive dies with it; teardown then waits, bounded, until the
//! group has no members left, so the wipe never races a dying child. A process
//! that deliberately leaves the group (`setsid`) is outside this boundary; cgroup/container containment is the
//! Phase 3 isolation mode, and a wipe that a straggler defeats fails its
//! verification and stops the worker taking jobs.
//!
//! Only Unix (Linux, macOS) runs jobs. Every other target gets
//! `compute_platform_unsupported` from [`spawn`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

use vibex_core::{VibexError, VibexResult, compute_codes};

/// How long a job's processes get between `SIGTERM` and `SIGKILL`.
#[cfg(unix)]
pub const KILL_GRACE: Duration = Duration::from_secs(5);

/// How long teardown waits for the last members of a killed group to be gone.
#[cfg(unix)]
const GROUP_EXIT_WAIT: Duration = Duration::from_secs(2);

/// What to run, already resolved and validated by the engine.
#[derive(Debug, Clone)]
#[cfg_attr(not(unix), allow(dead_code))]
pub struct SpawnPlan {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
}

/// How the job's leader ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExitInfo {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

pub struct SpawnedJob {
    pub child: tokio::process::Child,
    /// The process group id (the leader's pid).
    pub pgid: i32,
}

#[cfg(unix)]
pub fn spawn(plan: &SpawnPlan) -> VibexResult<SpawnedJob> {
    use std::process::Stdio;
    let mut command = tokio::process::Command::new(&plan.program);
    command
        .args(&plan.args)
        .current_dir(&plan.cwd)
        .env_clear()
        .envs(&plan.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        // A backstop for the leader if the engine itself is dropped; the
        // group teardown below is what normally ends the job.
        .kill_on_drop(true);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let tokio_handle = tokio::runtime::Handle::try_current().ok();
    let child = vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
        vibex_core::process_environment::attach_parent_death_signal(command.as_std_mut());
        command.spawn()
    })
    .map_err(|error| {
        VibexError::new(
            vibex_core::ErrorCategory::Process,
            compute_codes::SPAWN_FAILED,
            "the job's command could not be started",
        )
        .with_diagnostic("error", error.kind().to_string())
    })?;
    let pgid = child
        .id()
        .and_then(|pid| i32::try_from(pid).ok())
        .ok_or_else(|| {
            VibexError::new(
                vibex_core::ErrorCategory::Process,
                compute_codes::SPAWN_FAILED,
                "the job's process exited before it could be tracked",
            )
        })?;
    Ok(SpawnedJob { child, pgid })
}

#[cfg(not(unix))]
pub fn spawn(_plan: &SpawnPlan) -> VibexResult<SpawnedJob> {
    Err(platform_unsupported())
}

pub fn platform_unsupported() -> VibexError {
    VibexError::capability(
        compute_codes::PLATFORM_UNSUPPORTED,
        "this worker cannot run jobs on its operating system yet; native Windows workers \
         are a later phase, so run the worker under WSL2, Linux or macOS",
    )
}

/// Sends `signal` to every process in the group.
#[cfg(unix)]
pub fn signal_group(pgid: i32, signal: i32) {
    if pgid > 1 {
        // SAFETY: `kill` takes plain integers and has no memory effects; a
        // negative pid addresses the process group.
        unsafe {
            libc::kill(-pgid, signal);
        }
    }
}

/// Terminates the whole process tree and returns how the leader ended.
#[cfg(unix)]
pub async fn kill_tree(job: &mut SpawnedJob) -> ExitInfo {
    signal_group(job.pgid, libc::SIGTERM);
    let status = match tokio::time::timeout(KILL_GRACE, job.child.wait()).await {
        Ok(status) => status.ok(),
        Err(_) => {
            signal_group(job.pgid, libc::SIGKILL);
            job.child.wait().await.ok()
        }
    };
    reap_group(job.pgid).await;
    status.map(exit_info).unwrap_or_default()
}

#[cfg(not(unix))]
pub async fn kill_tree(job: &mut SpawnedJob) -> ExitInfo {
    let _ = job.child.kill().await;
    ExitInfo::default()
}

/// Kills whatever is left in the group after the leader ended, then waits
/// (up to `GROUP_EXIT_WAIT`) until no member remains. A killed background
/// child is orphaned and stays visible until init reaps it, so returning right
/// after the signal could let the wipe start while it still exists.
#[cfg(unix)]
pub async fn reap_group(pgid: i32) {
    signal_group(pgid, libc::SIGKILL);
    let deadline = tokio::time::Instant::now() + GROUP_EXIT_WAIT;
    while group_exists(pgid) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[cfg(not(unix))]
pub async fn reap_group(_pgid: i32) {}

/// Whether any process, a not-yet-reaped one included, is still in the group.
#[cfg(unix)]
fn group_exists(pgid: i32) -> bool {
    // SAFETY: signal 0 only probes the group; `kill` takes plain integers and
    // has no memory effects.
    pgid > 1 && unsafe { libc::kill(-pgid, 0) } == 0
}

#[cfg(unix)]
pub fn exit_info(status: std::process::ExitStatus) -> ExitInfo {
    use std::os::unix::process::ExitStatusExt;
    ExitInfo {
        code: status.code(),
        signal: status.signal(),
    }
}

#[cfg(not(unix))]
pub fn exit_info(status: std::process::ExitStatus) -> ExitInfo {
    ExitInfo {
        code: status.code(),
        signal: None,
    }
}

/// After a worker crash, kills a job group left running, but only when its
/// leader still runs inside that job's directory: a recycled process group id
/// belonging to something else is never signalled. Linux only (it reads
/// `/proc`); elsewhere a survivor makes the wipe fail its verification, which
/// stops the worker taking jobs until an operator looks.
pub fn kill_orphaned_group(pgid: i32, job_dir: &Path) {
    #[cfg(target_os = "linux")]
    {
        let Ok(cwd) = std::fs::read_link(format!("/proc/{pgid}/cwd")) else {
            return;
        };
        let Ok(job_dir) = job_dir.canonicalize() else {
            return;
        };
        if cwd.starts_with(&job_dir) {
            signal_group(pgid, libc::SIGKILL);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pgid, job_dir);
    }
}
