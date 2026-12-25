//! Host-key trust checks.
//!
//! Unknown hosts are not accepted silently: the caller checks known_hosts
//! first, can show a scanned fingerprint, and only then writes the host key.
//! A changed key is a hard failure surfaced by `SshFailureKind::HostKeyChanged`.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::command::read_bounded_and_drain;
use super::console::hidden_command;
use super::error::SshFailure;

const KNOWN_HOSTS_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_KNOWN_HOSTS_STDOUT_BYTES: usize = 1024 * 1024;
const MAX_KNOWN_HOSTS_STDERR_BYTES: usize = 64 * 1024;

/// `~/.ssh/known_hosts` on Unix and `%USERPROFILE%\.ssh\known_hosts` on Windows.
pub fn default_known_hosts_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME"));
    #[cfg(not(windows))]
    let home = env::var_os("HOME");
    home.filter(|value| !value.to_string_lossy().is_empty())
        .map(PathBuf::from)
        .map(|home| home.join(".ssh").join("known_hosts"))
}

/// Returns whether `known_hosts` already contains an entry for `host`.
///
/// `ssh-keygen -F` exits 0 when it finds the host and 1 when it does not; any
/// other status is a real helper failure.
pub fn known_hosts_contains(
    ssh_keygen: &Path,
    known_hosts: &Path,
    host: &str,
) -> Result<bool, SshFailure> {
    known_hosts_contains_with_timeout(ssh_keygen, known_hosts, host, KNOWN_HOSTS_TIMEOUT)
}

fn known_hosts_contains_with_timeout(
    ssh_keygen: &Path,
    known_hosts: &Path,
    host: &str,
    timeout: Duration,
) -> Result<bool, SshFailure> {
    #[cfg(test)]
    let _process_guard = crate::ssh_connection::test_support::process_guard();
    validate_host(host)?;
    let mut command = hidden_command(ssh_keygen);
    command
        .args(["-F", host, "-f"])
        .arg(known_hosts)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            SshFailure::client_missing(&error.to_string())
        } else {
            SshFailure::spawn(&error.to_string())
        }
    })?;

    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SshFailure::spawn(
            "the ssh-keygen stdout pipe is unavailable",
        ));
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SshFailure::spawn(
            "the ssh-keygen stderr pipe is unavailable",
        ));
    };

    let (stdout_tx, stdout_rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = stdout_tx.send(read_bounded_and_drain(stdout, MAX_KNOWN_HOSTS_STDOUT_BYTES));
    });
    let (stderr_tx, stderr_rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = stderr_tx.send(read_bounded_and_drain(stderr, MAX_KNOWN_HOSTS_STDERR_BYTES));
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SshFailure::spawn(&error.to_string()));
            }
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(20));
    };

    let Some(status) = status else {
        let stderr = stderr_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or_default();
        return Err(SshFailure::timeout(&String::from_utf8_lossy(&stderr)));
    };
    let stdout = stdout_rx.recv().unwrap_or_default();
    let stderr = stderr_rx.recv().unwrap_or_default();

    match status.code() {
        Some(0) => Ok(!stdout.is_empty()),
        Some(1) => Ok(false),
        _ => Err(SshFailure::from_parts(
            status.code(),
            &String::from_utf8_lossy(&stderr),
        )),
    }
}

fn validate_host(host: &str) -> Result<(), SshFailure> {
    if !super::command::host_is_valid(host) {
        return Err(SshFailure::invalid_request("invalid SSH host"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::path::PathBuf;

    use super::*;
    use crate::ssh_connection::error::SshFailureKind;

    #[cfg(unix)]
    fn fake_keygen(dir: &Path, body: &str) -> PathBuf {
        let path = crate::ssh_connection::test_support::unique_path(dir, "fake-keygen");
        crate::ssh_connection::test_support::write_executable(
            &path,
            &format!("#!/bin/sh\n{body}\n"),
        );
        path
    }

    #[cfg(unix)]
    #[test]
    fn reports_known_and_unknown_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let known = fake_keygen(dir.path(), "printf 'host ssh-ed25519 AAAA\\n'");
        assert!(known_hosts_contains(&known, &dir.path().join("known_hosts"), "host").unwrap());

        let unknown = fake_keygen(dir.path(), "exit 1");
        assert!(!known_hosts_contains(&unknown, &dir.path().join("known_hosts"), "host").unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn reports_a_helper_failure() {
        let dir = tempfile::tempdir().unwrap();
        let broken = fake_keygen(dir.path(), "printf 'boom\\n' >&2; exit 2");
        let failure =
            known_hosts_contains(&broken, &dir.path().join("known_hosts"), "host").unwrap_err();
        assert_eq!(failure.kind, SshFailureKind::RemoteCommand);
    }

    #[test]
    fn rejects_an_injection_shaped_host_before_spawning() {
        let failure = known_hosts_contains(
            Path::new("ssh-keygen"),
            Path::new("/tmp/known_hosts"),
            "-oProxyCommand=id",
        )
        .unwrap_err();
        assert_eq!(failure.kind, SshFailureKind::InvalidRequest);
    }

    #[cfg(unix)]
    #[test]
    fn times_out_a_hung_ssh_keygen() {
        let dir = tempfile::tempdir().unwrap();
        let hung = fake_keygen(dir.path(), "exec sleep 5");
        let started = Instant::now();
        let failure = known_hosts_contains_with_timeout(
            &hung,
            &dir.path().join("known_hosts"),
            "host",
            Duration::from_millis(120),
        )
        .unwrap_err();
        assert_eq!(failure.kind, SshFailureKind::Timeout);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn drains_oversized_ssh_keygen_output_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let noisy = fake_keygen(
            dir.path(),
            "printf 'host ssh-ed25519 AAAA\\n'\ndd if=/dev/zero bs=1024 count=1200 2>/dev/null | tr '\\0' 'a'",
        );
        assert!(
            known_hosts_contains_with_timeout(
                &noisy,
                &dir.path().join("known_hosts"),
                "host",
                Duration::from_secs(10),
            )
            .unwrap()
        );
    }
}
