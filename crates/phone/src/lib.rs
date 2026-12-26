//! Android virtual-screen phone control domain, policy, driver trait, and MCP surface.

pub mod driver;
pub mod error;
pub mod http;
pub mod mcp;
pub mod policy;
pub mod tools;
pub mod types;

pub use driver::{MockDevice, MockPhoneDriver, PhoneDriver};
pub use error::{PhoneError, PhoneResult, codes};
pub use http::{MAX_MCP_BODY_BYTES, PhoneMcpEndpoint, build_loopback_client, forward_to_endpoint};
pub use mcp::{
    PHONE_MCP_SERVER_ID, PHONE_MCP_TOKEN_PREFIX, PhoneApprovalRequest, PhoneMcpHandler,
    PhoneMcpHost, PhoneMcpSession, PhonePermissionDecision, issue_session_token,
    verify_session_token,
};
pub use policy::{
    MAX_IDENTICAL_ACTIONS, MAX_REPEATED_FAILURES, PHONE_UNTRUSTED_CONTENT_NOTICE, PhonePolicy,
    VIBEX_ANDROID_PACKAGE, default_package_block_reason, fence_phone_screen_data,
    sanitize_untrusted_text,
};
pub use types::{
    PhoneActRequest, PhoneActResult, PhoneActionKind, PhoneActiveLeaseSnapshot, PhoneAppAccessMode,
    PhoneAppEntry, PhoneControlState, PhoneDeviceInfo, PhoneHandoffDirection, PhoneHandoffRequest,
    PhoneHandoffResult, PhoneLaunchAppRequest, PhoneLaunchAppResult, PhoneListAppsRequest,
    PhoneLiveFrame, PhoneObserveRequest, PhoneObserveResult, PhoneOcrStatus,
    PhonePresentToUserRequest, PhonePresentToUserResult, PhonePrivilegeMode, PhoneRect,
    PhoneScreenshotFrame, PhoneSessionEndRequest, PhoneSessionEndResult, PhoneStatusSnapshot,
    PhoneStreamResult, PhoneStreamStartRequest, PhoneTakeUserAppRequest, PhoneTakeUserAppResult,
    PhoneUiNode,
};
