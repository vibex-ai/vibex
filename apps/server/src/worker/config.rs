//! `<worker home>/compute-worker.json`: the operator's limits for the jobs
//! this worker runs. Optional; every field has a default. Unknown fields are
//! refused so a typo never silently loosens a limit.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use vibex_core::{
    COMPUTE_JOB_MAX_OUTPUT_BYTES, COMPUTE_JOB_MAX_TIMEOUT_MS, ComputeWorkerLimits, VibexError,
    VibexResult, compute_env_name_is_reserved, compute_env_name_is_valid,
};

pub const WORKER_CONFIG_FILE: &str = "compute-worker.json";
const WORKER_CONFIG_MAX_BYTES: u64 = 16 * 1024;

/// Variables a job may set unless the operator lists its own. None of them
/// can change what the job may reach; they only tune build tools.
const DEFAULT_ENV_ALLOWLIST: &[&str] = &[
    "CI",
    "RUST_BACKTRACE",
    "RUST_LOG",
    "RUSTFLAGS",
    "CARGO_TERM_COLOR",
    "CARGO_INCREMENTAL",
    "CARGO_BUILD_JOBS",
    "NODE_ENV",
    "NO_COLOR",
    "FORCE_COLOR",
    "PYTHONUNBUFFERED",
    "GOFLAGS",
    "LANG",
    "LC_ALL",
    "TZ",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerConfig {
    pub max_concurrent_jobs: u32,
    pub per_client_running: u32,
    /// Jobs one runtime may have waiting (receiving or queued).
    pub per_client_queued: u32,
    /// Jobs the worker holds at once, across every runtime and state.
    pub max_queue: u32,
    pub limits: ComputeWorkerLimits,
    pub env_allowlist: Vec<String>,
    /// How long a runtime may stay disconnected before its jobs are cancelled
    /// and wiped.
    pub disconnect_grace: Duration,
    /// How long a job may wait for its next upload chunk.
    pub upload_idle_timeout: Duration,
    /// How long a finished job's output stays readable.
    pub retention: Duration,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkerConfigFile {
    max_concurrent_jobs: Option<u32>,
    per_client_running: Option<u32>,
    per_client_queued: Option<u32>,
    max_queue: Option<u32>,
    max_timeout_ms: Option<u64>,
    max_output_bytes: Option<u64>,
    max_disk_bytes: Option<u64>,
    max_upload_bytes: Option<u64>,
    env_allowlist: Option<Vec<String>>,
    disconnect_grace_ms: Option<u64>,
}

impl WorkerConfig {
    /// Defaults for a host with `cpus` logical CPUs.
    pub fn defaults(cpus: Option<u32>) -> Self {
        Self {
            max_concurrent_jobs: (cpus.unwrap_or(1) / 8).max(1),
            per_client_running: 1,
            per_client_queued: 4,
            max_queue: 32,
            limits: ComputeWorkerLimits {
                max_timeout_ms: COMPUTE_JOB_MAX_TIMEOUT_MS,
                max_output_bytes: COMPUTE_JOB_MAX_OUTPUT_BYTES,
                max_disk_bytes: 8 * 1024 * 1024 * 1024,
                max_upload_bytes: 1024 * 1024 * 1024 + 16 * 1024 * 1024,
            },
            env_allowlist: DEFAULT_ENV_ALLOWLIST
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            disconnect_grace: Duration::from_secs(120),
            upload_idle_timeout: Duration::from_secs(300),
            retention: Duration::from_secs(30 * 60),
        }
    }

    /// Reads `compute-worker.json` from `home`, or the defaults when it is
    /// absent.
    pub fn load(home: &Path, cpus: Option<u32>) -> VibexResult<Self> {
        let path = home.join(WORKER_CONFIG_FILE);
        let invalid = |message: &str| VibexError::validation("worker_config_invalid", message);
        let raw = match crate::read_regular_file_bounded(&path, WORKER_CONFIG_MAX_BYTES) {
            Ok(raw) => raw,
            Err(crate::BoundedReadError::NotFound) => return Ok(Self::defaults(cpus)),
            Err(crate::BoundedReadError::NotRegularFile | crate::BoundedReadError::TooLarge) => {
                return Err(invalid(
                    "compute-worker.json must be a regular file of at most 16 KiB",
                ));
            }
            Err(crate::BoundedReadError::Io(_)) => {
                return Err(invalid("compute-worker.json could not be read"));
            }
        };
        Self::parse(&raw, cpus)
    }

    pub fn parse(raw: &[u8], cpus: Option<u32>) -> VibexResult<Self> {
        let file: WorkerConfigFile = serde_json::from_slice(raw).map_err(|error| {
            VibexError::validation(
                "worker_config_invalid",
                "compute-worker.json is not valid (unknown fields are refused)",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let mut config = Self::defaults(cpus);
        let positive = |value: u32, name: &str| {
            if value == 0 {
                Err(VibexError::validation(
                    "worker_config_invalid",
                    format!("{name} must be positive"),
                ))
            } else {
                Ok(value)
            }
        };
        if let Some(value) = file.max_concurrent_jobs {
            config.max_concurrent_jobs = positive(value, "maxConcurrentJobs")?;
        }
        if let Some(value) = file.per_client_running {
            config.per_client_running = positive(value, "perClientRunning")?;
        }
        if let Some(value) = file.per_client_queued {
            config.per_client_queued = positive(value, "perClientQueued")?;
        }
        if let Some(value) = file.max_queue {
            config.max_queue = positive(value, "maxQueue")?;
        }
        // An operator may lower a ceiling, never raise it past the protocol's.
        if let Some(value) = file.max_timeout_ms {
            config.limits.max_timeout_ms = value.clamp(1_000, COMPUTE_JOB_MAX_TIMEOUT_MS);
        }
        if let Some(value) = file.max_output_bytes {
            config.limits.max_output_bytes = value.clamp(1, COMPUTE_JOB_MAX_OUTPUT_BYTES);
        }
        if let Some(value) = file.max_disk_bytes {
            config.limits.max_disk_bytes = value.max(1);
        }
        if let Some(value) = file.max_upload_bytes {
            config.limits.max_upload_bytes = value.max(1);
        }
        if let Some(names) = file.env_allowlist {
            if let Some(bad) = names
                .iter()
                .find(|name| !compute_env_name_is_valid(name) || compute_env_name_is_reserved(name))
            {
                return Err(VibexError::validation(
                    "worker_config_invalid",
                    "envAllowlist names an invalid or reserved variable",
                )
                .with_diagnostic("key", bad.clone()));
            }
            config.env_allowlist = names;
        }
        if let Some(value) = file.disconnect_grace_ms {
            config.disconnect_grace = Duration::from_millis(value.min(24 * 60 * 60 * 1000));
        }
        Ok(config)
    }

    pub fn env_allowed(&self, name: &str) -> bool {
        !compute_env_name_is_reserved(name)
            && self.env_allowlist.iter().any(|allowed| allowed == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_follow_the_cpu_count_and_files_only_tighten_limits() {
        let defaults = WorkerConfig::defaults(Some(32));
        assert_eq!(defaults.max_concurrent_jobs, 4);
        assert_eq!(WorkerConfig::defaults(Some(4)).max_concurrent_jobs, 1);
        assert!(defaults.env_allowed("RUST_LOG"));
        assert!(!defaults.env_allowed("AWS_SECRET_ACCESS_KEY"));

        let config = WorkerConfig::parse(
            br#"{"maxTimeoutMs": 999999999999, "maxOutputBytes": 1024, "envAllowlist": ["MY_FLAG"]}"#,
            Some(8),
        )
        .unwrap();
        assert_eq!(config.limits.max_timeout_ms, COMPUTE_JOB_MAX_TIMEOUT_MS);
        assert_eq!(config.limits.max_output_bytes, 1024);
        assert!(config.env_allowed("MY_FLAG"));
        assert!(!config.env_allowed("RUST_LOG"));

        for bad in [
            &br#"{"maxQueue": 0}"#[..],
            br#"{"allowNetwork": true}"#,
            br#"{"envAllowlist": ["LD_PRELOAD"]}"#,
            br#"{"envAllowlist": ["PATH"]}"#,
        ] {
            assert_eq!(
                WorkerConfig::parse(bad, None).unwrap_err().code,
                "worker_config_invalid"
            );
        }
    }

    #[test]
    fn load_uses_single_open_bounded_reader_and_rejects_symlinks_dirs_and_oversized() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join(WORKER_CONFIG_FILE);

        // Missing file returns defaults.
        assert_eq!(
            WorkerConfig::load(dir.path(), Some(16)).unwrap(),
            WorkerConfig::defaults(Some(16))
        );

        // Valid regular file parses cleanly.
        std::fs::write(&config_path, br#"{"maxQueue": 12}"#).unwrap();
        assert_eq!(
            WorkerConfig::load(dir.path(), Some(16)).unwrap().max_queue,
            12
        );

        // Oversized regular file (> 16 KiB) is rejected as worker_config_invalid.
        std::fs::write(
            &config_path,
            vec![b' '; WORKER_CONFIG_MAX_BYTES as usize + 1],
        )
        .unwrap();
        assert_eq!(
            WorkerConfig::load(dir.path(), Some(16)).unwrap_err().code,
            "worker_config_invalid"
        );
        std::fs::remove_file(&config_path).unwrap();

        // Directory at config path is rejected as worker_config_invalid.
        std::fs::create_dir(&config_path).unwrap();
        assert_eq!(
            WorkerConfig::load(dir.path(), Some(16)).unwrap_err().code,
            "worker_config_invalid"
        );
        std::fs::remove_dir(&config_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = dir.path().join("outside-config.json");
            std::fs::write(&outside, br#"{"maxQueue": 8}"#).unwrap();
            symlink(&outside, &config_path).unwrap();
            assert_eq!(
                WorkerConfig::load(dir.path(), Some(16)).unwrap_err().code,
                "worker_config_invalid"
            );
        }
    }
}
