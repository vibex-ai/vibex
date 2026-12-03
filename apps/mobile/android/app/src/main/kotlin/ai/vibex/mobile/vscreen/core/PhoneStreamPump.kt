package ai.vibex.mobile.vscreen.core

import ai.vibex.mobile.NativeHost
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Hands live screen frames from [VScreenEngine] to the Rust host, which puts
 * them on the Remote v2 binary channel.
 *
 * A stream is only open while the reader is actually looking at the panel, so
 * this pump is started and stopped by the stream lifecycle rather than living
 * for the whole app. It never queues: a frame is handed to Rust and forgotten,
 * and the next one is encoded when the drain thread produces it. A slow
 * connection therefore shows an older picture instead of building a backlog of
 * frames nobody will look at.
 */
internal object PhoneStreamPump {
    private const val TAG = "VibexPhoneStream"

    private val running = AtomicBoolean(false)

    /** Set once the host has been told a stream is open. */
    @Volatile
    private var started: Boolean = false

    fun start() {
        if (!running.compareAndSet(false, true)) {
            started = true
            return
        }
        started = true
        try {
            NativeHost.nativeOnPhoneStreamState(true)
        } catch (t: Throwable) {
            Log.w(TAG, "nativeOnPhoneStreamState(true) failed", t)
        }
    }

    fun stop() {
        if (!running.compareAndSet(true, false)) {
            return
        }
        started = false
        try {
            NativeHost.nativeOnPhoneStreamState(false)
        } catch (t: Throwable) {
            Log.w(TAG, "nativeOnPhoneStreamState(false) failed", t)
        }
    }

    /**
     * Publishes one encoded frame.
     *
     * Called on the drain thread. Any failure is swallowed: a dropped frame
     * costs one stale picture, and throwing here would take down the drain that
     * the rest of the virtual screen depends on.
     */
    fun publish(streamId: String, sequence: Long, jpeg: ByteArray) {
        if (!started || jpeg.isEmpty()) {
            return
        }
        try {
            NativeHost.nativeOnPhoneStreamFrame(streamId, sequence, jpeg)
        } catch (t: Throwable) {
            Log.w(TAG, "nativeOnPhoneStreamFrame failed", t)
        }
    }
}
