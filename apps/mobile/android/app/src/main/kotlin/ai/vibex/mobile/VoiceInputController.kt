package ai.vibex.mobile

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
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
import java.io.BufferedOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.RandomAccessFile
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.ln
import kotlin.math.sqrt

/**
 * Owns Android hold-to-talk voice input on the main thread.
 *
 * Uses a real system [SpeechRecognizer] first when a functional
 * [RecognitionService] is available on the device, filtering out known
 * non-functional stub services. When no usable system recognizer exists
 * (common on regional ROMs without Google Speech Services) or the recognizer
 * fails to become ready, and desktop speech transcription is enabled
 * (`allowAudioFallback == true`), falls back to local 16 kHz mono PCM16 WAV
 * recording delivered to Rust for desktop STT transcription.
 */
class VoiceInputController(context: Context) {
    companion object {
        const val AUDIO_PERMISSION_REQUEST = 45
        private const val TAG = "VibexVoice"
        private const val READY_WATCHDOG_MS = 1500L
        private const val STOP_WATCHDOG_MS = 1800L
        private const val METER_INTERVAL_MS = 120L
        private const val MIN_AUDIO_DURATION_MS = 320L
        private const val MAX_AUDIO_DURATION_MS = 120_000L
        private const val SAMPLE_RATE_HZ = 16_000
        private const val CHANNELS = 1
        private const val BITS_PER_SAMPLE = 16
        private const val BYTES_PER_SECOND = SAMPLE_RATE_HZ * CHANNELS * (BITS_PER_SAMPLE / 8)
        private const val MIN_PCM_BYTES = 640L
        private const val MAX_PCM_BYTES = (MAX_AUDIO_DURATION_MS / 1000L) * BYTES_PER_SECOND.toLong()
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

    private class WavRecordingSession(
        val id: Long,
        val outFile: File,
        val record: AudioRecord,
        val bufferBytes: Int,
        val startedAtMs: Long,
    ) {
        val stopRequested = AtomicBoolean(false)
        val deliver = AtomicBoolean(false)
        val callerEnded = AtomicBoolean(false)
        @Volatile
        var level: Int = 6
        var thread: Thread? = null

        fun stopNow(shouldDeliver: Boolean, alreadyEndedByCaller: Boolean) {
            if (alreadyEndedByCaller) {
                callerEnded.set(true)
            }
            deliver.set(shouldDeliver)
            stopRequested.set(true)
            try {
                record.stop()
            } catch (_: Throwable) {
            }
        }
    }

    private val appContext = context.applicationContext
    private val mainHandler = Handler(Looper.getMainLooper())

    private var mode = Mode.NONE
    private var allowAudioFallback = true
    private var recognizer: SpeechRecognizer? = null
    private var speechReady = false
    private var listening = false
    private var cancelled = false
    private var lastPartial = ""
    private var resultDelivered = false
    private var startedAtMs = 0L
    private var lastRmsLevel = 0

    private var nextSessionId = 1L
    private var activeWavSession: WavRecordingSession? = null

    private val readyWatchdog = Runnable {
        if (listening && mode == Mode.SPEECH_RECOGNIZER && !speechReady && !cancelled && !resultDelivered) {
            if (allowAudioFallback) {
                Log.i(TAG, "SpeechRecognizer did not become ready within ${READY_WATCHDOG_MS}ms; switching to WAV recorder")
                switchToAudioRecorderFallback()
            } else {
                Log.w(TAG, "SpeechRecognizer did not become ready within ${READY_WATCHDOG_MS}ms and desktop STT fallback is unavailable")
                mainHandler.removeCallbacks(meterTick)
                cleanupRecognizer()
                listening = false
                mode = Mode.NONE
                resultDelivered = true
                NativeHost.nativeVoiceError("Speech recognition service did not respond")
            }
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
                Mode.AUDIO_RECORDER -> activeWavSession?.level ?: 6
                Mode.SPEECH_RECOGNIZER -> lastRmsLevel
                Mode.NONE -> 0
            }
            NativeHost.nativeVoiceRecording(elapsed, level)
            mainHandler.postDelayed(this, METER_INTERVAL_MS)
        }
    }

    fun hasSystemSpeechRecognizer(): Boolean = resolveRealRecognitionService() != null

    fun hasMicrophone(): Boolean {
        return try {
            appContext.packageManager.hasSystemFeature(PackageManager.FEATURE_MICROPHONE)
        } catch (_: Throwable) {
            true
        }
    }

    fun isAvailable(): Boolean = hasSystemSpeechRecognizer() || hasMicrophone()

    fun start(activity: Activity, allowAudioFallback: Boolean = true) {
        mainHandler.post {
            this.allowAudioFallback = allowAudioFallback
            if (!hasSystemSpeechRecognizer() && (!allowAudioFallback || !hasMicrophone())) {
                NativeHost.nativeVoiceError("Voice input is unavailable on this device")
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
            stopActiveWavSession(deliver = false, alreadyEndedByCaller = true, awaitRelease = false)
            cleanupRecognizer()
            mode = Mode.NONE
        }
    }

    private fun startInternal() {
        mainHandler.removeCallbacks(readyWatchdog)
        mainHandler.removeCallbacks(stopWatchdog)
        mainHandler.removeCallbacks(meterTick)
        stopActiveWavSession(deliver = false, alreadyEndedByCaller = true, awaitRelease = true)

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

        if (!allowAudioFallback) {
            listening = false
            resultDelivered = true
            mode = Mode.NONE
            NativeHost.nativeVoiceError("Speech recognition is unavailable on this device")
            return
        }

        // No functional system RecognitionService (e.g. China ROM without Google Speech);
        // record 16 kHz mono PCM16 WAV for desktop STT transcription.
        if (!startAudioRecorder(notifyFallback = serviceComponent != null)) {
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
        if (!startAudioRecorder(notifyFallback = true)) {
            listening = false
            resultDelivered = true
            NativeHost.nativeVoiceError("Voice input failed to initialize")
        }
    }

    @SuppressLint("MissingPermission")
    private fun createAudioRecord(bufferBytes: Int): AudioRecord? {
        val sources = intArrayOf(
            MediaRecorder.AudioSource.VOICE_RECOGNITION,
            MediaRecorder.AudioSource.MIC,
        )
        for (source in sources) {
            val candidate = try {
                AudioRecord(
                    source,
                    SAMPLE_RATE_HZ,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufferBytes,
                )
            } catch (err: Throwable) {
                Log.w(TAG, "AudioRecord init failed for source=$source: ${err.message}")
                null
            }
            if (candidate != null) {
                if (candidate.state == AudioRecord.STATE_INITIALIZED) {
                    return candidate
                }
                try {
                    candidate.release()
                } catch (_: Throwable) {
                }
            }
        }
        return null
    }

    private fun startAudioRecorder(notifyFallback: Boolean): Boolean {
        return try {
            stopActiveWavSession(deliver = false, alreadyEndedByCaller = true, awaitRelease = true)

            val minBuf = AudioRecord.getMinBufferSize(
                SAMPLE_RATE_HZ,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            if (minBuf <= 0) {
                Log.w(TAG, "AudioRecord.getMinBufferSize returned $minBuf")
                return false
            }
            val bufferBytes = maxOf(minBuf * 2, 6400)
            val record = createAudioRecord(bufferBytes) ?: return false

            val dir = File(appContext.cacheDir, STAGING_DIR)
            if (!dir.exists()) dir.mkdirs()
            val stamp = SimpleDateFormat("MMdd-HHmmss-SSS", Locale.US).format(Date())
            val outFile = File(dir, "voice-$stamp.wav")

            try {
                record.startRecording()
            } catch (err: Throwable) {
                Log.w(TAG, "AudioRecord.startRecording failed: ${err.message}")
                try {
                    record.release()
                } catch (_: Throwable) {
                }
                return false
            }
            if (record.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
                Log.w(TAG, "AudioRecord failed to enter RECORDSTATE_RECORDING")
                try {
                    record.release()
                } catch (_: Throwable) {
                }
                return false
            }

            val now = SystemClock.elapsedRealtime()
            val session = WavRecordingSession(
                id = nextSessionId++,
                outFile = outFile,
                record = record,
                bufferBytes = bufferBytes,
                startedAtMs = now,
            )
            activeWavSession = session
            mode = Mode.AUDIO_RECORDER
            startedAtMs = now
            if (notifyFallback) {
                NativeHost.nativeVoiceFallbackRecording()
            }
            NativeHost.nativeVoiceRecording(0L, 10)
            mainHandler.removeCallbacks(meterTick)
            mainHandler.postDelayed(meterTick, METER_INTERVAL_MS)

            val worker = Thread({ runWavRecordingLoop(session) }, "VibexVoiceWav-${session.id}")
            session.thread = worker
            worker.start()
            true
        } catch (err: Throwable) {
            Log.w(TAG, "WAV recorder start failed: ${err.message}")
            stopActiveWavSession(deliver = false, alreadyEndedByCaller = true, awaitRelease = false)
            false
        }
    }

    private fun runWavRecordingLoop(session: WavRecordingSession) {
        var totalPcmBytes = 0L
        var writeFailed = false
        val readBuf = ByteArray(session.bufferBytes.coerceAtMost(8192))

        try {
            BufferedOutputStream(FileOutputStream(session.outFile)).use { out ->
                writeWavHeaderPlaceholder(out)
                while (!session.stopRequested.get()) {
                    val read = session.record.read(readBuf, 0, readBuf.size)
                    if (read > 0) {
                        val aligned = read and 1.inv()
                        if (aligned > 0) {
                            out.write(readBuf, 0, aligned)
                            totalPcmBytes += aligned.toLong()
                            session.level = computePcmLevel(readBuf, aligned)
                            if (totalPcmBytes >= MAX_PCM_BYTES) {
                                session.deliver.set(true)
                                session.stopRequested.set(true)
                                break
                            }
                        }
                    } else if (read < 0) {
                        if (!session.stopRequested.get()) {
                            Log.w(TAG, "AudioRecord.read returned error code $read")
                            writeFailed = true
                        }
                        break
                    }
                }
                out.flush()
            }
        } catch (err: Throwable) {
            Log.w(TAG, "WAV recording loop failed: ${err.message}")
            writeFailed = true
        } finally {
            try {
                if (session.record.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
                    session.record.stop()
                }
            } catch (_: Throwable) {
            }
            try {
                session.record.release()
            } catch (_: Throwable) {
            }
        }

        val elapsed = (SystemClock.elapsedRealtime() - session.startedAtMs).coerceAtLeast(0L)
        val shouldDeliver = !writeFailed &&
            session.deliver.get() &&
            !session.callerEnded.get() &&
            elapsed >= MIN_AUDIO_DURATION_MS &&
            totalPcmBytes >= MIN_PCM_BYTES &&
            session.outFile.exists()

        val finalized = if (shouldDeliver) {
            patchWavHeader(session.outFile, totalPcmBytes)
        } else {
            false
        }

        if (!finalized) {
            try {
                session.outFile.delete()
            } catch (_: Throwable) {
            }
        }

        mainHandler.post {
            val isCurrent = activeWavSession?.id == session.id
            if (isCurrent) {
                activeWavSession = null
                listening = false
                mode = Mode.NONE
                mainHandler.removeCallbacks(meterTick)
            }
            if (session.callerEnded.get()) {
                return@post
            }
            if (finalized) {
                resultDelivered = true
                NativeHost.nativeVoiceAudioClip(
                    session.outFile.absolutePath,
                    session.outFile.name,
                    "audio/wav",
                )
            } else {
                resultDelivered = true
                if (writeFailed) {
                    NativeHost.nativeVoiceError("Audio recording failed")
                } else {
                    NativeHost.nativeVoiceEnded()
                }
            }
        }
    }

    private fun finishAudioRecording(deliver: Boolean) {
        val session = activeWavSession
        listening = false
        mode = Mode.NONE
        if (session == null) {
            resultDelivered = true
            NativeHost.nativeVoiceEnded()
            return
        }
        if (deliver) {
            session.stopNow(shouldDeliver = true, alreadyEndedByCaller = false)
        } else {
            activeWavSession = null
            resultDelivered = true
            session.stopNow(shouldDeliver = false, alreadyEndedByCaller = true)
            NativeHost.nativeVoiceEnded()
        }
    }

    private fun stopActiveWavSession(
        deliver: Boolean,
        alreadyEndedByCaller: Boolean,
        awaitRelease: Boolean,
    ) {
        val session = activeWavSession ?: return
        activeWavSession = null
        session.stopNow(shouldDeliver = deliver, alreadyEndedByCaller = alreadyEndedByCaller)
        if (awaitRelease) {
            try {
                session.thread?.join(250)
            } catch (_: Throwable) {
            }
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

    private fun computePcmLevel(buf: ByteArray, bytesRead: Int): Int {
        val sampleCount = bytesRead / 2
        if (sampleCount <= 0) return 6
        var sumSquares = 0.0
        var i = 0
        while (i + 1 < bytesRead) {
            val lo = buf[i].toInt() and 0xFF
            val hi = buf[i + 1].toInt()
            val sample = (hi shl 8) or lo
            sumSquares += sample.toDouble() * sample.toDouble()
            i += 2
        }
        val rms = sqrt(sumSquares / sampleCount.toDouble())
        if (rms <= 120.0) return 6
        val norm = (ln(rms / 120.0) / ln(16384.0 / 120.0)).coerceIn(0.0, 1.0)
        return (6.0 + norm * 94.0).toInt().coerceIn(6, 100)
    }

    private fun writeWavHeaderPlaceholder(out: BufferedOutputStream) {
        val header = ByteArray(44)
        // "RIFF"
        header[0] = 'R'.code.toByte()
        header[1] = 'I'.code.toByte()
        header[2] = 'F'.code.toByte()
        header[3] = 'F'.code.toByte()
        // Chunk size placeholder (filled in patchWavHeader)
        writeLeInt(header, 4, 36)
        // "WAVE"
        header[8] = 'W'.code.toByte()
        header[9] = 'A'.code.toByte()
        header[10] = 'V'.code.toByte()
        header[11] = 'E'.code.toByte()
        // "fmt "
        header[12] = 'f'.code.toByte()
        header[13] = 'm'.code.toByte()
        header[14] = 't'.code.toByte()
        header[15] = ' '.code.toByte()
        writeLeInt(header, 16, 16) // PCM fmt chunk size
        writeLeShort(header, 20, 1) // PCM format
        writeLeShort(header, 22, CHANNELS)
        writeLeInt(header, 24, SAMPLE_RATE_HZ)
        writeLeInt(header, 28, BYTES_PER_SECOND)
        writeLeShort(header, 32, CHANNELS * (BITS_PER_SAMPLE / 8))
        writeLeShort(header, 34, BITS_PER_SAMPLE)
        // "data"
        header[36] = 'd'.code.toByte()
        header[37] = 'a'.code.toByte()
        header[38] = 't'.code.toByte()
        header[39] = 'a'.code.toByte()
        writeLeInt(header, 40, 0)
        out.write(header)
    }

    private fun patchWavHeader(file: File, pcmBytes: Long): Boolean {
        return try {
            val dataSize = pcmBytes.coerceAtMost(Int.MAX_VALUE.toLong() - 36L).toInt()
            val riffSize = dataSize + 36
            val sizeBuf = ByteArray(4)
            RandomAccessFile(file, "rw").use { raf ->
                writeLeInt(sizeBuf, 0, riffSize)
                raf.seek(4L)
                raf.write(sizeBuf)
                writeLeInt(sizeBuf, 0, dataSize)
                raf.seek(40L)
                raf.write(sizeBuf)
            }
            true
        } catch (err: Throwable) {
            Log.w(TAG, "Failed to finalize WAV header: ${err.message}")
            false
        }
    }

    private fun writeLeInt(dst: ByteArray, offset: Int, value: Int) {
        dst[offset] = (value and 0xFF).toByte()
        dst[offset + 1] = ((value ushr 8) and 0xFF).toByte()
        dst[offset + 2] = ((value ushr 16) and 0xFF).toByte()
        dst[offset + 3] = ((value ushr 24) and 0xFF).toByte()
    }

    private fun writeLeShort(dst: ByteArray, offset: Int, value: Int) {
        dst[offset] = (value and 0xFF).toByte()
        dst[offset + 1] = ((value ushr 8) and 0xFF).toByte()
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

            // If SpeechRecognizer failed before capturing any speech and desktop
            // STT fallback is allowed, seamlessly fall back to local 16 kHz WAV recording.
            if (!speechReady && lastPartial.isEmpty() && listening && allowAudioFallback) {
                Log.w(TAG, "SpeechRecognizer failed early (error=$error); falling back to WAV recorder")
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
