package ai.vibex.mobile

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import java.util.Locale

/**
 * Owns Android's [SpeechRecognizer] on the main thread for hold-to-talk
 * composer dictation and capsule voice input.
 */
class VoiceInputController(context: Context) {
    companion object {
        const val AUDIO_PERMISSION_REQUEST = 45
        private const val STOP_WATCHDOG_MS = 1800L
    }

    private val appContext = context.applicationContext
    private val mainHandler = Handler(Looper.getMainLooper())
    private var recognizer: SpeechRecognizer? = null
    private var listening = false
    private var cancelled = false
    private var lastPartial = ""
    private var resultDelivered = false

    private val stopWatchdog = Runnable {
        if (!resultDelivered) {
            resultDelivered = true
            listening = false
            val fallback = lastPartial.trim()
            lastPartial = ""
            if (!cancelled && fallback.isNotEmpty()) {
                NativeHost.nativeVoiceFinal(fallback)
            } else {
                NativeHost.nativeVoiceEnded()
            }
        }
    }

    fun isAvailable(): Boolean = try {
        SpeechRecognizer.isRecognitionAvailable(appContext)
    } catch (_: Exception) {
        false
    }

    fun start(activity: Activity) {
        mainHandler.post {
            if (!isAvailable()) {
                NativeHost.nativeVoiceError("Speech recognition is not available on this device")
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
            mainHandler.removeCallbacks(stopWatchdog)
            try {
                recognizer?.stopListening()
            } catch (_: Exception) {
            }
            mainHandler.postDelayed(stopWatchdog, STOP_WATCHDOG_MS)
        }
    }

    fun cancel() {
        mainHandler.post {
            cancelled = true
            listening = false
            resultDelivered = true
            lastPartial = ""
            mainHandler.removeCallbacks(stopWatchdog)
            try {
                recognizer?.cancel()
            } catch (_: Exception) {
            }
            NativeHost.nativeVoiceEnded()
        }
    }

    fun onPermissionResult(granted: Boolean) {
        if (!granted) {
            NativeHost.nativeVoiceError("Microphone permission was denied")
        }
    }

    fun destroy() {
        mainHandler.post {
            mainHandler.removeCallbacks(stopWatchdog)
            listening = false
            try {
                recognizer?.destroy()
            } catch (_: Exception) {
            }
            recognizer = null
        }
    }

    private fun startInternal() {
        mainHandler.removeCallbacks(stopWatchdog)
        cancelled = false
        resultDelivered = false
        lastPartial = ""
        listening = true

        try {
            if (recognizer == null) {
                recognizer = SpeechRecognizer.createSpeechRecognizer(appContext).apply {
                    setRecognitionListener(listener)
                }
            } else {
                recognizer?.cancel()
            }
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
            recognizer?.startListening(intent)
        } catch (err: Exception) {
            listening = false
            resultDelivered = true
            NativeHost.nativeVoiceError(err.message ?: "Failed to start voice input")
        }
    }

    private val listener = object : RecognitionListener {
        override fun onReadyForSpeech(params: Bundle?) {}
        override fun onBeginningOfSpeech() {}
        override fun onRmsChanged(rmsdB: Float) {}
        override fun onBufferReceived(buffer: ByteArray?) {}
        override fun onEndOfSpeech() {}
        override fun onEvent(eventType: Int, params: Bundle?) {}

        override fun onPartialResults(partialResults: Bundle?) {
            if (cancelled || resultDelivered) return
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
            mainHandler.removeCallbacks(stopWatchdog)
            listening = false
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
            mainHandler.removeCallbacks(stopWatchdog)
            listening = false
            if (resultDelivered) return
            resultDelivered = true
            val fallback = lastPartial.trim()
            lastPartial = ""
            if (cancelled) {
                NativeHost.nativeVoiceEnded()
                return
            }
            if ((error == SpeechRecognizer.ERROR_NO_MATCH
                    || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT
                    || error == SpeechRecognizer.ERROR_CLIENT)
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
