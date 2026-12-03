package ai.vibex.mobile.vscreen.ocr

import android.content.Context
import android.graphics.Bitmap
import android.util.Log
import java.io.File

/**
 * The seam where a text recognizer is linked in.
 *
 * Recognition is a plugin, not part of the app, for a measured reason: the
 * ONNX runtime alone is a ~27 MB AAR, and bundling it would grow every install
 * — including the ones that never turn this on — to pay for a fallback most
 * screens never need. So the app compiles and ships with no recognizer, and
 * [VScreenOcr] answers "nothing recognized" until an engine is registered here.
 *
 * A build that wants recognition links a recognizer (PaddleOCR's detection and
 * recognition models exported to ONNX, Apache-2.0) and calls [install] once at
 * startup with an implementation. Nothing else in the virtual-screen stack has
 * to change: the observation path already asks [VScreenOcr] whether to run and
 * merges whatever comes back, labelled `source: ocr`.
 */
object VScreenOcrEngine {
    private const val TAG = "VibexVScreenOcrEngine"

    /** What a linked recognizer implements. */
    fun interface Recognizer {
        /**
         * Recognizes text in [frame], returning boxes in frame pixel
         * coordinates.
         *
         * Called on the frame drain thread, so it must not block indefinitely
         * and must be safe to abandon: a frame that takes too long is worth
         * dropping rather than stalling the stream.
         */
        fun recognize(model: File, frame: Bitmap): List<OcrTextBox>
    }

    @Volatile
    private var recognizer: Recognizer? = null

    /** Links a recognizer. Idempotent; the last one wins. */
    fun install(recognizer: Recognizer) {
        this.recognizer = recognizer
        Log.i(TAG, "text recognizer linked")
    }

    /** Whether a recognizer is linked in this build. */
    fun isAvailable(): Boolean = recognizer != null

    /**
     * Runs the linked recognizer, or returns nothing when none is linked.
     *
     * An absent recognizer is the normal case for a default build, not an
     * error, so it is silent: logging a warning on every observation would be
     * noise about a feature the reader never asked for.
     */
    fun recognize(context: Context, model: File, frame: Bitmap): List<OcrTextBox> {
        val engine = recognizer ?: return emptyList()
        if (!model.isFile || model.length() <= 0) return emptyList()
        return engine.recognize(model, frame)
    }
}
