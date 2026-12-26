//! Platform-neutral phone-control seam consumed by desktop/mobile controllers.
//!
//! Covers paired Android virtual-screen device discovery, allowlist management,
//! live status, interactive touch/scroll/key forwarding, handoff/stop/release,
//! and binary live screen frame subscriptions.

use serde_json::Value;
use vibex_core::{
    PhoneActionKind, PhoneActiveLeaseSnapshot, PhoneDeviceInfo, PhoneHandoffDirection,
    PhoneHandoffResult, PhoneLiveFrame, PhoneStatusSnapshot, PhoneStreamResult,
    PhoneStreamStartRequest,
};

use crate::{BackendBound, BackendError, BackendFuture, BackendResult, MutationRequest};

pub trait PhoneFrameSubscription: BackendBound {
    fn next(&mut self) -> BackendFuture<'_, Option<PhoneLiveFrame>>;
}

pub trait PhoneBackend: BackendBound {
    fn list_phone_devices(&self) -> BackendFuture<'_, Vec<PhoneDeviceInfo>> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Phone control is unavailable on this backend",
            ))
        })
    }

    fn set_phone_device_allowed(
        &self,
        _request: MutationRequest<(String, bool)>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Phone control is unavailable on this backend",
            ))
        })
    }

    fn list_phone_active_leases(&self) -> BackendFuture<'_, Vec<PhoneActiveLeaseSnapshot>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn phone_device_status(&self, _device_id: String) -> BackendFuture<'_, PhoneStatusSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Phone control is unavailable on this backend",
            ))
        })
    }

    fn phone_user_act(
        &self,
        _request: MutationRequest<(String, PhoneActionKind, Value)>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Phone control is unavailable on this backend",
            ))
        })
    }

    fn phone_handoff_device(
        &self,
        _request: MutationRequest<(String, PhoneHandoffDirection, String)>,
    ) -> BackendFuture<'_, PhoneHandoffResult> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Phone control is unavailable on this backend",
            ))
        })
    }

    fn phone_release_device(
        &self,
        _request: MutationRequest<(String, bool)>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Phone control is unavailable on this backend",
            ))
        })
    }

    fn phone_stop_device_control(
        &self,
        _request: MutationRequest<String>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Phone control is unavailable on this backend",
            ))
        })
    }

    fn phone_stream_start(
        &self,
        _request: MutationRequest<(String, PhoneStreamStartRequest)>,
    ) -> BackendFuture<'_, PhoneStreamResult> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Phone control is unavailable on this backend",
            ))
        })
    }

    fn phone_stream_stop(
        &self,
        _request: MutationRequest<String>,
    ) -> BackendFuture<'_, PhoneStreamResult> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Phone control is unavailable on this backend",
            ))
        })
    }

    fn set_phone_relay_live_preview(
        &self,
        _request: MutationRequest<bool>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn relay_server_allows_phone_live_preview(&self) -> BackendFuture<'_, bool> {
        Box::pin(async { Ok(true) })
    }

    fn subscribe_phone_frames(
        &self,
        _device_id: String,
    ) -> BackendResult<Box<dyn PhoneFrameSubscription>> {
        Err(BackendError::unsupported(
            "phone_control_unavailable",
            "Live phone frames are unavailable on this backend",
        ))
    }
}
