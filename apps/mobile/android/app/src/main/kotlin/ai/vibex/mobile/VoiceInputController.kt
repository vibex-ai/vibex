package ai.vibex.mobile

import android.Manifest
import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.MediaRecorder
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.speech.RecognitionListener
import android.speech.RecognitionService
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.util.Log
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.ln

/**
 * Owns Android hold-to-talk voice input on the main thread.
 *
 * Uses a real system [SpeechRecognizer] when a functional [RecognitionService]
 * is configured on the device, filtering out known non-functional stub services.
 * When no usable system recognizer exists (common on regional ROMs without
 * Google Speech Services) or the recognizer fails to become ready, seamlessly
 * falls back to local AAC microphone recording (`.m4a`) delivered as a voice
 * attachment so hold-to-talk always captures the user's speech.
 */
class VoiceInputController(context: Context) {
    companion object {
        const val AUDIO_PERMISSION_REQUEST = 45
        private const val TAG = "VibexVoice"
        private const val READY_WATCHDOG_MS = 700L
        private const val STOP_WATCHDOG_MS = 1800L
        private const val METER_INTERVAL_MS = 120L
        private const val MIN_AUDIO_DURATION_MS = 320L
        private const val STAGING_DIR = "shared_intake"

        private val STUB_RECOGNIZER_PACKAGES = setOf(
            "com.facebook.aura",
            "com.facebook.katana",
            "com.facebook.orca",
            "com.facebook.services",
        )

        private val PREFERRED_RECOGNIZER_PREFIXES = listOf(
            "com.google.android.tts",
            "com.google.android.as",
            "com.google.android.googlequicksearchbox",
            "com.samsung.android",
            "com.iflytek",
            "com.baidu",
            "com.sogou",
            "com.heytap",
            "com.coloros",
            "com.oppo",
            "com.xiaomi",
            "com.huawei",
        )
    }

    private enum class Mode {
        NONE,
        SPEECH_RECOGNIZER,
        AUDIO_RECORDER,
    }

    private val appContext = context.applicationContext
    private val mainHandler = Handler(Looper.getMainLooper())

    private var mode = Mode.NONE
    private var recognizer: SpeechRecognizer? = null
    private var speechReady = false
    private var listening = false
    private var cancelled = false
    private var lastPartial = ""
    private var resultDelivered = false
    private var startedAtMs = 0L
    private var lastRmsLevel = 0

    private var mediaRecorder: MediaRecorder? = null
    private var recordingFile: File? = null

    private val readyWatchdog = Runnable {
        if (listening && mode == Mode.SPEECH_RECOGNIZER && !speechReady && !cancelled && !resultDelivered) {
            Log.i(TAG, "SpeechRecognizer did not become ready within ${READY_WATCHDOG_MS}ms; switching to audio recorder")
            switchToAudioRecorderFallback()
        }
    }

    private val stopWatchdog = Runnable {
        if (!resultDelivered && mode == Mode.SPEECH_RECOGNIZER) {
            resultDelivered = true
            listening = false
            mode = Mode.NONE
            mainHandler.removeCallbacks(meterTick)
            val fallback = lastPartial.trim()
            lastPartial = ""
            if (!cancelled && fallback.isNotEmpty()) {
                NativeHost.nativeVoiceFinal(fallback)
            } else {
                NativeHost.nativeVoiceEnded()
            }
        }
    }

    private val meterTick = object : Runnable {
        override fun run() {
            if (!listening || cancelled || resultDelivered) return
            val elapsed = (SystemClock.elapsedRealtime() - startedAtMs).coerceAtLeast(0L)
            val level = when (mode) {
                Mode.AUDIO_RECORDER -> {
                    val amp = try {
                        mediaRecorder?.maxAmplitude ?: 0
                    } catch (_: Throwable) {
                        0
                    }
                    normalizeAmplitude(amp)
                }
                Mode.SPEECH_RECOGNIZER -> lastRmsLevel
                Mode.NONE -> 0
            }
            NativeHost.nativeVoiceRecording(elapsed, level)
            mainHandler.postDelayed(this, METER_INTERVAL_MS)
        }
    }

    fun isAvailable(): Boolean {
        if (resolveRealRecognitionService() != null) return true
        return try {
            appContext.packageManager.hasSystemFeature(PackageManager.FEATURE_MICROPHONE)
        } catch (_: Throwable) {
            true
        }
    }

    fun start(activity: Activity) {
        mainHandler.post {
            if (!isAvailable()) {
                NativeHost.nativeVoiceError("Microphone is unavailable on this device")
                return@post
            }
            if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO)
                != PackageManager.PERMISSION_GRANTED
            ) {
                activity.requestPermissions(
                    arrayOf(Manifest.permission.RECORD_AUDIO),
                    AUDIO_PERMISSION_REQUEST,
                )
                // Release the active hold state while the system permission prompt is visible.
                NativeHost.nativeVoiceEnded()
                return@post
            }
            startInternal()
        }
    }

    fun stop() {
        mainHandler.post {
            if (!listening) {
                NativeHost.nativeVoiceEnded()
                return@post
            }
            mainHandler.removeCallbacks(readyWatchdog)
            mainHandler.removeCallbacks(meterTick)
            when (mode) {
                Mode.AUDIO_RECORDER -> finishAudioRecording(deliver = true)
                Mode.SPEECH_RECOGNIZER -> {
                    mainHandler.removeCallbacks(stopWatchdog)
                    if (!speechReady && lastPartial.isEmpty()) {
                        // Recognizer never actually started listening.
                        cleanupRecognizer()
                        listening = false
                        mode = Mode.NONE
                        resultDelivered = true
                        NativeHost.nativeVoiceEnded()
                    } else {
                        try {
                            recognizer?.stopListening()
                        } catch (_: Throwable) {
                        }
                        mainHandler.postDelayed(stopWatchdog, STOP_WATCHDOG_MS)
                    }
                }
                Mode.NONE -> {
                    listening = false
                    NativeHost.nativeVoiceEnded()
                }
            }
        }
    }

    fun cancel() {
        mainHandler.post {
            cancelled = true
            listening = false
            resultDelivered = true
            lastPartial = ""
            mainHandler.removeCallbacks(readyWatchdog)
            mainHandler.removeCallbacks(stopWatchdog)
            mainHandler.removeCallbacks(meterTick)
            when (mode) {
                Mode.AUDIO_RECORDER -> finishAudioRecording(deliver = false)
                Mode.SPEECH_RECOGNIZER -> {
                    try {
                        recognizer?.cancel()
                    } catch (_: Throwable) {
                    }
                    mode = Mode.NONE
                    NativeHost.nativeVoiceEnded()
                }
                Mode.NONE -> NativeHost.nativeVoiceEnded()
            }
        }
    }

    fun onPermissionResult(granted: Boolean) {
        if (!granted) {
            NativeHost.nativeVoiceError("Microphone permission was denied")
        }
    }

    fun destroy() {
        mainHandler.post {
            mainHandler.removeCallbacks(readyWatchdog)
            mainHandler.removeCallbacks(stopWatchdog)
            mainHandler.removeCallbacks(meterTick)
            listening = false
            cancelled = true
            resultDelivered = true
            releaseMediaRecorder(deleteFile = true)
            cleanupRecognizer()
            mode = Mode.NONE
        }
    }

    private fun startInternal() {
        mainHandler.removeCallbacks(readyWatchdog)
        mainHandler.removeCallbacks(stopWatchdog)
        mainHandler.removeCallbacks(meterTick)
        releaseMediaRecorder(deleteFile = true)

        cancelled = false
        resultDelivered = false
        speechReady = false
        lastPartial = ""
        lastRmsLevel = 0
        startedAtMs = SystemClock.elapsedRealtime()
        listening = true

        val serviceComponent = resolveRealRecognitionService()
        if (serviceComponent != null && startSpeechRecognizer(serviceComponent)) {
            return
        }

        // No functional system RecognitionService (e.g. China ROM without Google Speech);
        // record a clean AAC voice clip directly from the microphone.
        if (!startAudioRecorder()) {
            listening = false
            resultDelivered = true
            mode = Mode.NONE
            NativeHost.nativeVoiceError("Failed to start microphone recording")
        }
    }

    private fun startSpeechRecognizer(component: ComponentName): Boolean {
        return try {
            cleanupRecognizer()
            val sr = SpeechRecognizer.createSpeechRecognizer(appContext, component)
            sr.setRecognitionListener(listener)
            recognizer = sr
            mode = Mode.SPEECH_RECOGNIZER

            val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
                putExtra(
                    RecognizerIntent.EXTRA_LANGUAGE_MODEL,
                    RecognizerIntent.LANGUAGE_MODEL_FREE_FORM,
                )
                putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
                putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag())
                putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, appContext.packageName)
            }
            sr.startListening(intent)
            mainHandler.postDelayed(readyWatchdog, READY_WATCHDOG_MS)
            mainHandler.postDelayed(meterTick, METER_INTERVAL_MS)
            true
        } catch (err: Throwable) {
            Log.w(TAG, "SpeechRecognizer start failed: ${err.message}")
            cleanupRecognizer()
            mode = Mode.NONE
            false
        }
    }

    private fun switchToAudioRecorderFallback() {
        cleanupRecognizer()
        mode = Mode.NONE
        startedAtMs = SystemClock.elapsedRealtime()
        if (!startAudioRecorder()) {
            listening = false
            resultDelivered = true
            NativeHost.nativeVoiceError("Voice input failed to initialize")
        }
    }

    @Suppress("DEPRECATION")
    private fun startAudioRecorder(): Boolean {
        return try {
            val dir = File(appContext.cacheDir, STAGING_DIR)
            if (!dir.exists()) dir.mkdirs()
            val stamp = SimpleDateFormat("MMdd-HHmmss", Locale.US).format(Date())
            val outFile = File(dir, "voice-$stamp.m4a")
            val recorder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                MediaRecorder(appContext)
            } else {
                MediaRecorder()
            }
            recorder.setAudioSource(MediaRecorder.AudioSource.MIC)
            recorder.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
            recorder.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
            recorder.setAudioChannels(1)
            recorder.setAudioSamplingRate(16_000)
            recorder.setAudioEncodingBitRate(32_000)
            recorder.setOutputFile(outFile.absolutePath)
            recorder.prepare()
            recorder.start()

            mediaRecorder = recorder
            recordingFile = outFile
            mode = Mode.AUDIO_RECORDER
            startedAtMs = SystemClock.elapsedRealtime()
            NativeHost.nativeVoiceRecording(0L, 10)
            mainHandler.removeCallbacks(meterTick)
            mainHandler.postDelayed(meterTick, METER_INTERVAL_MS)
            true
        } catch (err: Throwable) {
            Log.w(TAG, "MediaRecorder start failed: ${err.message}")
            releaseMediaRecorder(deleteFile = true)
            false
        }
    }

    private fun finishAudioRecording(deliver: Boolean) {
        val elapsed = (SystemClock.elapsedRealtime() - startedAtMs).coerceAtLeast(0L)
        val file = recordingFile
        val stoppedOk = stopMediaRecorderCleanly()
        listening = false
        mode = Mode.NONE
        resultDelivered = true

        if (!deliver || cancelled || !stoppedOk || elapsed < MIN_AUDIO_DURATION_MS || file == null || !file.exists() || file.length() < 256L) {
            try {
                file?.delete()
            } catch (_: Throwable) {
            }
            recordingFile = null
            NativeHost.nativeVoiceEnded()
            return
        }

        recordingFile = null
        NativeHost.nativeVoiceAudioClip(file.absolutePath, file.name, "audio/mp4")
    }

    private fun stopMediaRecorderCleanly(): Boolean {
        val rec = mediaRecorder ?: return false
        mediaRecorder = null
        return try {
            rec.stop()
            true
        } catch (err: Throwable) {
            Log.d(TAG, "MediaRecorder.stop failed (short recording): ${err.message}")
            false
        } finally {
            try {
                rec.reset()
            } catch (_: Throwable) {
            }
            try {
                rec.release()
            } catch (_: Throwable) {
            }
        }
    }

    private fun releaseMediaRecorder(deleteFile: Boolean) {
        val rec = mediaRecorder
        mediaRecorder = null
        if (rec != null) {
            try {
                rec.stop()
            } catch (_: Throwable) {
            }
            try {
                rec.reset()
            } catch (_: Throwable) {
            }
            try {
                rec.release()
            } catch (_: Throwable) {
            }
        }
        if (deleteFile) {
            try {
                recordingFile?.delete()
            } catch (_: Throwable) {
            }
            recordingFile = null
        }
    }

    private fun cleanupRecognizer() {
        val sr = recognizer
        recognizer = null
        if (sr != null) {
            try {
                sr.cancel()
            } catch (_: Throwable) {
            }
            try {
                sr.destroy()
            } catch (_: Throwable) {
            }
        }
    }

    private fun resolveRealRecognitionService(): ComponentName? {
        return try {
            val pm = appContext.packageManager
            val configured = Settings.Secure.getString(
                appContext.contentResolver,
                "voice_recognition_service",
            )?.trim().orEmpty()
            if (configured.isNotEmpty()) {
                val cn = ComponentName.unflattenFromString(configured)
                if (cn != null && !isStubPackage(cn.packageName)) {
                    val resolved = pm.resolveService(
                        Intent(RecognitionService.SERVICE_INTERFACE).setComponent(cn),
                        0,
                    )
                    if (resolved != null) return cn
                }
            }

            val services = pm.queryIntentServices(
                Intent(RecognitionService.SERVICE_INTERFACE),
                0,
            )
            val candidates = services
                .mapNotNull { info ->
                    val si = info.serviceInfo ?: return@mapNotNull null
                    if (isStubPackage(si.packageName)) return@mapNotNull null
                    ComponentName(si.packageName, si.name)
                }
            if (candidates.isEmpty()) return null

            for (prefix in PREFERRED_RECOGNIZER_PREFIXES) {
                val match = candidates.firstOrNull { it.packageName.startsWith(prefix) }
                if (match != null) return match
            }
            candidates.first()
        } catch (err: Throwable) {
            Log.d(TAG, "resolveRealRecognitionService failed: ${err.message}")
            null
        }
    }

    private fun isStubPackage(pkg: String): Boolean {
        if (pkg in STUB_RECOGNIZER_PACKAGES) return true
        return pkg.startsWith("com.facebook.aura")
    }

    private fun normalizeAmplitude(rawAmplitude: Int): Int {
        if (rawAmplitude <= 120) return 6
        val norm = (ln(rawAmplitude.toDouble() / 120.0) / ln(32767.0 / 120.0))
            .coerceIn(0.0, 1.0)
        return (6 + norm * 94.0).toInt().coerceIn(6, 100)
    }

    private val listener = object : RecognitionListener {
        override fun onReadyForSpeech(params: Bundle?) {
            speechReady = true
            mainHandler.removeCallbacks(readyWatchdog)
        }

        override fun onBeginningOfSpeech() {}

        override fun onRmsChanged(rmsdB: Float) {
            // Typical SpeechRecognizer RMS range is -2..10 dB.
            lastRmsLevel = (((rmsdB + 2f) / 12f).coerceIn(0f, 1f) * 100f).toInt()
        }

        override fun onBufferReceived(buffer: ByteArray?) {}
        override fun onEndOfSpeech() {}
        override fun onEvent(eventType: Int, params: Bundle?) {}

        override fun onPartialResults(partialResults: Bundle?) {
            if (cancelled || resultDelivered) return
            speechReady = true
            mainHandler.removeCallbacks(readyWatchdog)
            val text = partialResults
                ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                ?.firstOrNull()
                ?.trim()
                .orEmpty()
            if (text.isNotEmpty()) {
                lastPartial = text
                NativeHost.nativeVoicePartial(text)
            }
        }

        override fun onResults(results: Bundle?) {
            mainHandler.removeCallbacks(readyWatchdog)
            mainHandler.removeCallbacks(stopWatchdog)
            mainHandler.removeCallbacks(meterTick)
            listening = false
            mode = Mode.NONE
            if (resultDelivered) return
            resultDelivered = true
            if (cancelled) {
                lastPartial = ""
                NativeHost.nativeVoiceEnded()
                return
            }
            val text = results
                ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                ?.firstOrNull()
                ?.trim()
                .orEmpty()
                .ifEmpty { lastPartial.trim() }
            lastPartial = ""
            if (text.isNotEmpty()) {
                NativeHost.nativeVoiceFinal(text)
            } else {
                NativeHost.nativeVoiceEnded()
            }
        }

        override fun onError(error: Int) {
            mainHandler.removeCallbacks(readyWatchdog)
            mainHandler.removeCallbacks(stopWatchdog)
            if (cancelled || resultDelivered) return

            // If SpeechRecognizer failed before capturing any speech, seamlessly
            // fall back to local AAC microphone recording so the user isn't stuck.
            if (!speechReady && lastPartial.isEmpty() && listening) {
                Log.w(TAG, "SpeechRecognizer failed early (error=$error); falling back to audio recorder")
                switchToAudioRecorderFallback()
                return
            }

            mainHandler.removeCallbacks(meterTick)
            listening = false
            mode = Mode.NONE
            resultDelivered = true
            val fallback = lastPartial.trim()
            lastPartial = ""
            if (error == SpeechRecognizer.ERROR_NO_MATCH ||
                error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT ||
                error == SpeechRecognizer.ERROR_CLIENT
            ) {
                if (fallback.isNotEmpty()) {
                    NativeHost.nativeVoiceFinal(fallback)
                } else {
                    NativeHost.nativeVoiceEnded()
                }
                return
            }
            val message = when (error) {
                SpeechRecognizer.ERROR_AUDIO -> "Audio recording error"
                SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> "Microphone permission required"
                SpeechRecognizer.ERROR_NETWORK,
                SpeechRecognizer.ERROR_NETWORK_TIMEOUT -> "Speech recognition network error"
                SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> "Speech recognizer is busy"
                SpeechRecognizer.ERROR_SERVER -> "Speech recognition service error"
                else -> "Speech recognition failed ($error)"
            }
            NativeHost.nativeVoiceError(message)
        }
    }
}
