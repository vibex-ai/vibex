package ai.vibex.mobile;

/**
 * The Rust half of the host: JNI symbols exported by libnsh.so (this app's
 * Rust crate). The library is loaded by {@link com.longbridge.nsh.NshView}.
 */
public final class NativeHost {
    static {
        // The same library NshView loads; loading it here lets the host
        // report the device name before the view is made.
        System.loadLibrary("nsh");
    }

    private NativeHost() {}

    /** A pairing link the camera read. */
    public static native void nativeScanResult(String value);

    /** Tells the app that the host can open a camera. */
    public static native void nativeSetCameraAvailable(boolean available);

    /** The path of a photo the camera host wrote. */
    public static native void nativeCameraPhoto(String path);

    /** Why the camera host could not take a photo. */
    public static native void nativeCameraFailed(String reason);

    /** A launcher shortcut asked for a new session. */
    public static native void nativeNewSession();

    /** The phone's default network changed (Wi-Fi, cellular, or VPN). */
    public static native void nativeNetworkChanged();

    /** The APK URL the host should download and install, or null. */
    public static native String nativeTakeUpdateUrl();

    /** Text another app shared into Vibex. */
    public static native void nativeShareText(String value);

    /** Staged files (JSON array of {path, label, mimeType}) shared into Vibex. */
    public static native void nativeShareFiles(String json);

    /** Tells the app whether on-device speech recognition is available. */
    public static native void nativeSetVoiceAvailable(boolean available);

    /** Tells the app whether system speech recognition and microphone capture are available. */
    public static native void nativeSetVoiceCapabilities(
            boolean systemSpeechAvailable, boolean microphoneAvailable);

    /** Signals that system speech recognition fell back to local WAV recording for desktop STT. */
    public static native void nativeVoiceFallbackRecording();

    /** Reports an interim speech transcript while listening. */
    public static native void nativeVoicePartial(String value);

    /** Reports the finalized speech transcript. */
    public static native void nativeVoiceFinal(String value);

    /** Reports a speech recognition error message. */
    public static native void nativeVoiceError(String reason);

    /** Reports that speech recognition stopped cleanly with no further results. */
    public static native void nativeVoiceEnded();

    /** Reports live recording elapsed time (ms) and normalized audio level (0..100). */
    public static native void nativeVoiceRecording(long elapsedMs, int level);

    /** Reports a recorded voice clip staged on disk when system STT is unavailable. */
    public static native void nativeVoiceAudioClip(String path, String label, String mimeType);

    /** One local-network discovery event, as the JSON contract describes. */
    public static native void nativeDiscoveryEvent(String value);

    /** The pending connection-service change: -1 none, 0 stop, 1 start. */
    public static native int nativeTakeConnectionService();

    /** Returns whether the runtime currently wants the foreground connection service running. */
    public static native boolean nativeConnectionServiceDesired();

    /** Signals that the device woke from lockscreen / sleep and should verify transport liveness. */
    public static native void nativeConnectionWake();

    /** The localized notification body for the foreground connection service. */
    public static native String nativeConnectionServiceText();

    /** The localized channel name for the foreground connection service. */
    public static native String nativeConnectionServiceChannelName();

    /** The localized channel description for the foreground connection service. */
    public static native String nativeConnectionServiceChannelDescription();

    /** The pending screen-awake change: -1 none, 0 off, 1 on. */
    public static native int nativeTakeKeepScreenOn();

    /**
     * The next thing the app asks the host to do: 0 none, 1 scan, 2 find
     * start, 3 find stop, 4 camera, 5 app settings, 6 voice start (with
     * desktop STT WAV fallback), 7 voice stop, 8 voice cancel, 9 voice start
     * (system recognizer only).
     */
    public static native int nativeTakeHostRequest();

    /** Names the phone in the runtime's paired-device list. */
    public static native void nativeSetDeviceName(String value);

    /** Tells the app that Scan can use the host's camera. */
    public static native void nativeSetScannerAvailable(boolean available);

    /** Tells the app that Find can use the host's NSD discovery. */
    public static native void nativeSetDiscoveryAvailable(boolean available);

    // -------------------------------------------------------------------------
    // Android virtual-screen phone control (event-driven JNI bridge)
    // -------------------------------------------------------------------------

    /** Registers the JVM and NativeHost class reference with the Rust phone bridge. */
    public static native void nativeAttachPhoneBridge();

    /** Advertises whether android.vscreen.v1 capability is currently enabled and ready. */
    public static native void nativeSetPhoneVScreenCapable(boolean capable);

    /** Completes an incoming PC Agent phone RPC with JSON envelope and optional JPEG frame. */
    public static native void nativeOnPhoneRpcResponse(
            String requestId, String envelopeJson, byte[] jpegBytes);

    /** Emits an asynchronous phone device event (readiness, control state, display closed). */
    public static native void nativeOnPhoneDeviceEvent(String kind, String payloadJson);

    /**
     * Tells the host whether a live screen stream is open, so it only puts
     * frames on the binary channel while a reader is actually watching.
     */
    public static native void nativeOnPhoneStreamState(boolean streaming);

    /** Hands one encoded live frame to the host. Called on the frame drain thread. */
    public static native void nativeOnPhoneStreamFrame(
            String streamId, long sequence, byte[] jpegBytes);

    /** Invoked by Rust via JNI when a Remote v2 reverse device RPC arrives. */
    public static void dispatchPhoneRpc(
            String requestId, String method, String paramsJson, int timeoutMs) {
        ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.onIncomingRpc(
                requestId, method, paramsJson, timeoutMs);
    }

    /** Invoked by Rust via JNI to read the current Android virtual-screen readiness JSON. */
    public static String getPhoneStatusJson() {
        return ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.getStatusJson();
    }

    /** Invoked by Rust via JNI for immediate Mobile UI settings and emergency-stop actions. */
    public static String handlePhoneLocalAction(String action, String arg) {
        return ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.handleLocalAction(action, arg);
    }

    // -------------------------------------------------------------------------
    // Global floating status capsule (Android-only)
    // -------------------------------------------------------------------------

    /** Sends a prompt from the floating quick-ask composer into Vibex. */
    public static native void nativeCapsuleQuickAsk(String text, boolean newSession);

    /** Requests immediate voice input activation when returning from the capsule. */
    public static native void nativeCapsuleRequestVoice();

    /** Requests opening the capsule's target session when returning to Vibex. */
    public static native void nativeCapsuleOpenSession(String sessionId);

    /** Invoked by Rust via JNI whenever the agent/session capsule status changes. */
    public static void updateCapsuleStatus(String state, String summary, String sessionId) {
        ai.vibex.mobile.capsule.CapsuleOverlayController.updateStatus(state, summary, sessionId);
    }

    /** Invoked by Rust via JNI whenever the floating capsule's active Bot identity changes. */
    public static void updateCapsuleBotIdentity(
            String botId, String botName, String expression, long avatarRevision) {
        ai.vibex.mobile.capsule.CapsuleOverlayController.updateBotIdentity(
                botId, botName, expression, avatarRevision);
    }

    // -------------------------------------------------------------------------
    // Sandboxed Tier-2 HTML canvas WebView sheet
    // -------------------------------------------------------------------------

    /** Returns pending HTML sheet JSON ({surfaceId, revision, title, originLabel, html}), or null. */
    public static native String nativeTakeHtmlSheetJson();

    /** Returns pending asynchronous MCP App bridge replies JSON array, or null. */
    public static native String nativeTakeHtmlSheetBridgeRepliesJson();

    /** Forwards a `vibex:action` or `vibex:mcp_request` bridge event from the sandboxed WebView sheet to Rust. */
    public static native void nativeHtmlSheetAction(
            String surfaceId, int revision, String actionId, String valuesJson);

    // -------------------------------------------------------------------------
    // Android Live Updates / Promoted Ongoing Notifications bridge
    // -------------------------------------------------------------------------

    /** Requests opening a session tapped on a Live Update or lock-screen notification. */
    public static native void nativeLiveActivityOpenSession(String sessionId);

    /** Delivers an Approve / Deny quick action tapped on a Live Update notification. */
    public static native void nativeLiveActivityPermissionAction(
            String sessionId, String requestId, String providerOptionId, boolean approve);

    /** Records that the user explicitly dismissed a transient Live Update notification. */
    public static native void nativeLiveActivityDismissed(String leadKey);

    /** Reports Android Live Updates system capability and permission JSON to Rust. */
    public static native void nativeLiveActivitySystemStatus(String statusJson);

    /** Rasterizes a bundled Agent brand SVG mark to PNG bytes for notification icons, or null. */
    public static native byte[] nativeRenderAgentIconPng(
            String agentId, String agentName, int sizePx, boolean monoWhite, boolean darkMode);

    /** Rasterizes a Bot's volumetric 3D avatar pose to PNG bytes for notification icons, or null. */
    public static native byte[] nativeRenderBotAvatarPng(
            String botId,
            String expression,
            int frameIndex,
            int sizePx,
            boolean monoWhite,
            boolean darkMode);

    /**
     * Projects one live 3D Bot frame into a compact binary vector buffer for
     * direct hardware-accelerated Canvas drawing inside the floating capsule.
     */
    public static native byte[] nativeProjectBotAvatarFrame(
            String botId,
            String expression,
            float timeSecs,
            boolean happyBoost,
            float gazeX,
            float gazeY,
            boolean hasGaze,
            boolean darkMode,
            boolean reducedMotion);

    /** Invoked by Rust via JNI whenever the Live Updates snapshot changes. */
    public static void updateLiveActivity(String payloadJson) {
        ai.vibex.mobile.live.LiveActivityController.onSnapshotJson(payloadJson);
    }

    /** Invoked by Rust via JNI to present a rich native Agent or Bot notification. */
    public static void showAgentNotification(String payloadJson) {
        ai.vibex.mobile.live.AgentNotificationController.onPayloadJson(payloadJson);
    }

    /** Invoked by Rust via JNI to clear regular notifications for an opened/resolved session. */
    public static void cancelAgentNotificationsForSession(String sessionId) {
        ai.vibex.mobile.live.AgentNotificationController.cancelForSession(sessionId);
    }
}
