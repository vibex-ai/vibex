//! Platform-neutral computer-use seam consumed by Settings › Computer,
//! `ComputerSurface`, and `Bot Live Stage`.
//!
//! Preserves all computer-use safety invariants (explicit availability
//! degradation on headless hosts, emergency stop, pause/resume, heartbeat, and
//! live binary frame streaming).

use vibex_core::{
    ComputerActionRecord, ComputerAvailability, ComputerDriverState, ComputerFrame,
    ComputerRuntimeSettingsWire, ComputerSession, ComputerSessionId, VibexSessionId,
};

use crate::{BackendBound, BackendError, BackendFuture, BackendResult, MutationRequest};

pub trait ComputerFrameSubscription: BackendBound {
    fn next(&mut self) -> BackendFuture<'_, Option<ComputerFrame>>;
}

pub trait ComputerBackend: BackendBound {
    fn computer_availability(&self) -> BackendFuture<'_, ComputerAvailability> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn computer_driver_state(&self) -> BackendFuture<'_, ComputerDriverState> {
        Box::pin(async { Ok(ComputerDriverState::Unknown) })
    }

    fn detect_computer_driver(&self) -> BackendFuture<'_, ComputerDriverState> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn check_computer_driver_update(&self) -> BackendFuture<'_, Option<String>> {
        Box::pin(async { Ok(None) })
    }

    fn computer_driver_rollback_target(&self) -> BackendFuture<'_, Option<String>> {
        Box::pin(async { Ok(None) })
    }

    fn install_computer_driver(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, ComputerDriverState> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn upgrade_computer_driver(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, ComputerDriverState> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn rollback_computer_driver(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, ComputerDriverState> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn apply_computer_settings(
        &self,
        _request: MutationRequest<ComputerRuntimeSettingsWire>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn active_computer_session(&self) -> BackendFuture<'_, Option<ComputerSession>> {
        Box::pin(async { Ok(None) })
    }

    fn computer_session_for_agent(
        &self,
        _agent_session_id: VibexSessionId,
    ) -> BackendFuture<'_, Option<ComputerSessionId>> {
        Box::pin(async { Ok(None) })
    }

    fn latest_computer_agent_session(&self) -> BackendFuture<'_, Option<ComputerSessionId>> {
        Box::pin(async { Ok(None) })
    }

    fn active_computer_agent_control_sessions(&self) -> BackendFuture<'_, Vec<VibexSessionId>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn computer_session_snapshot(
        &self,
        _session_id: ComputerSessionId,
    ) -> BackendFuture<'_, Option<ComputerSession>> {
        Box::pin(async { Ok(None) })
    }

    fn computer_ledger(
        &self,
        _session_id: ComputerSessionId,
    ) -> BackendFuture<'_, Vec<ComputerActionRecord>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn stop_computer(&self, _request: MutationRequest<String>) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn pause_computer(
        &self,
        _request: MutationRequest<(ComputerSessionId, String)>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn resume_computer(
        &self,
        _request: MutationRequest<ComputerSessionId>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn computer_heartbeat(&self) -> BackendFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn computer_user_click(
        &self,
        _request: MutationRequest<(f64, f64, String, u32)>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn computer_user_scroll(
        &self,
        _request: MutationRequest<(f64, f64, f64, f64)>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn computer_user_type_text(&self, _request: MutationRequest<String>) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn computer_user_press_key(
        &self,
        _request: MutationRequest<(String, Vec<String>)>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Computer use is unavailable on this backend",
            ))
        })
    }

    fn subscribe_computer_frames(
        &self,
        _session_id: Option<ComputerSessionId>,
    ) -> BackendResult<Box<dyn ComputerFrameSubscription>> {
        Err(BackendError::unsupported(
            "computer_use_unavailable",
            "Live computer frames are unavailable on this backend",
        ))
    }
}
