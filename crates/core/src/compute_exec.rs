//! Wire DTOs for the compute worker's reverse device RPCs (`device.exec.*`).
//!
//! A compute worker pairs with a runtime as an exec-only device and answers
//! these methods over `RemoteGateway::call_device_rpc`. Phase 1 defines only
//! `device.exec.status`; job submission arrives in a later phase.
//!
//! Every struct here tolerates unknown fields and every vocabulary is a plain
//! string, so a worker and a runtime one release apart still read each other.

use serde::{Deserialize, Serialize};

/// Parameters of `device.exec.status`. Empty today; a newer runtime may add
/// fields and an older worker ignores them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeExecStatusRequest {}

/// What a compute worker reports about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeExecStatusResponse {
    /// The `vibex-server` version running the worker.
    pub worker_version: String,
    /// The compute protocol the worker speaks, e.g. `compute_exec.v1`.
    pub protocol: String,
    /// `std::env::consts::OS` of the worker host (`linux`, `macos`, `windows`).
    pub os: String,
    /// `std::env::consts::ARCH` of the worker host (`x86_64`, `aarch64`).
    pub arch: String,
    /// Shells the worker can run a `command` string with, in preference order
    /// (`sh`, `bash`, `zsh` on POSIX; `pwsh`, `cmd` on Windows). Clients that
    /// find none they can use fall back to `argv`.
    #[serde(default)]
    pub shells: Vec<String>,
    #[serde(default)]
    pub capacity: ComputeWorkerCapacity,
    #[serde(default)]
    pub queue: ComputeWorkerQueue,
}

/// How much work the worker takes. A placeholder until the job engine lands:
/// a Phase 1 worker accepts no jobs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeWorkerCapacity {
    /// Logical CPUs on the worker host, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    /// Jobs the worker runs at once.
    #[serde(default)]
    pub max_concurrent_jobs: u32,
    /// Whether `device.exec.submit` would currently be admitted.
    #[serde(default)]
    pub accepting_jobs: bool,
}

/// Queue depth as seen by the calling runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeWorkerQueue {
    #[serde(default)]
    pub running: u32,
    #[serde(default)]
    pub queued: u32,
    /// Jobs among `running + queued` that belong to the caller.
    #[serde(default)]
    pub mine: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_response_has_a_stable_camel_case_shape() {
        let status = ComputeExecStatusResponse {
            worker_version: "0.1.14".to_string(),
            protocol: crate::REMOTE_CAPABILITY_COMPUTE_EXEC_V1.to_string(),
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
            shells: vec!["sh".to_string(), "bash".to_string()],
            capacity: ComputeWorkerCapacity {
                cpus: Some(16),
                max_concurrent_jobs: 2,
                accepting_jobs: false,
            },
            queue: ComputeWorkerQueue::default(),
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({
                "workerVersion": "0.1.14",
                "protocol": "compute_exec.v1",
                "os": "linux",
                "arch": "x86_64",
                "shells": ["sh", "bash"],
                "capacity": { "cpus": 16, "maxConcurrentJobs": 2, "acceptingJobs": false },
                "queue": { "running": 0, "queued": 0, "mine": 0 }
            })
        );
        let decoded: ComputeExecStatusResponse =
            serde_json::from_value(serde_json::to_value(&status).unwrap()).unwrap();
        assert_eq!(decoded, status);
    }

    #[test]
    fn status_dtos_tolerate_fields_from_a_newer_peer_and_missing_optional_ones() {
        let decoded: ComputeExecStatusResponse = serde_json::from_value(serde_json::json!({
            "workerVersion": "9.0.0",
            "protocol": "compute_exec.v1",
            "os": "freebsd",
            "arch": "riscv64",
            "toolchains": ["cargo"],
            "isolationModes": ["tempdir", "container"]
        }))
        .unwrap();
        assert_eq!(decoded.os, "freebsd");
        assert!(decoded.shells.is_empty());
        assert_eq!(decoded.capacity, ComputeWorkerCapacity::default());
        assert_eq!(decoded.queue, ComputeWorkerQueue::default());

        let request: ComputeExecStatusRequest =
            serde_json::from_value(serde_json::json!({ "verbose": true })).unwrap();
        assert_eq!(request, ComputeExecStatusRequest::default());
    }
}
