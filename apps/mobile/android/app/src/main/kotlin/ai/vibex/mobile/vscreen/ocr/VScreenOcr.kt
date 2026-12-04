package ai.vibex.mobile.vscreen.ocr

import android.content.Context
import android.graphics.Bitmap
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean

/**
 * On-device text recognition for screens whose accessibility tree says nothing.
 *
 * A game, a canvas, a WebView that publishes no nodes: the platform reports an
 * empty tree and the Agent is blind. Recognition recovers the words and their
 * boxes so the Agent can still find "Settings" or "Skip".
 *
 * Three rules hold this module together:
 *
 * * **Optional and off by default.** The recognizer and its model are a plugin,
 *   not part of the app: the model is fetched on request and kept in the app's
 *   own storage. A build that never turns this on ships no model and pays no
 *   size for it.
 * * **Only when the tree is sparse.** Recognition costs a frame and real CPU, so
 *   it runs only when the accessibility tree came back nearly empty. A screen
 *   the platform already describes is never re-read from pixels.
 * * **Labelled as a guess.** Every box this produces is marked `source: ocr`.
 *   The Agent, and the reader reading the transcript, must be able to tell a
 *   recognized word from one the platform stated.
 */
object VScreenOcr {
    private const val TAG = "VibexVScreenOcr"

    /** Where a downloaded model is kept, inside the app's own storage. */
    private const val MODEL_DIR = "vscreen-ocr"
    private const val MODEL_FILE = "det.onnx"

    /**
     * A tree with fewer nodes than this is treated as blind.
     *
     * Chosen low on purpose: a real screen almost always has a title, a button
     * and a container, so a handful of nodes means the app is publishing. Below
     * it, recognition is worth its cost.
     */
    const val SPARSE_TREE_NODE_THRESHOLD: Int = 4

    private val busy = AtomicBoolean(false)
    private val modelReady = AtomicBoolean(false)

    /** Whether the recognizer's model is present locally. */
    fun isModelDownloaded(context: Context): Boolean {
        if (modelReady.get()) return true
        val ready = modelFile(context).isFile && modelFile(context).length() > 0
        modelReady.set(ready)
        return ready
    }

    /**
     * Records a model the reader supplied, so the plugin can run.
     *
     * The app does not bundle a recognizer: a model is data, and fetching it
     * without being asked would both grow the download and pick a version on
     * the reader's behalf. The path is verified to be readable and non-empty
     * before it is adopted.
     */
    fun adoptModel(context: Context, source: File): Boolean {
        if (!source.isFile || source.length() <= 0) return false
        return try {
            val target = modelFile(context)
            target.parentFile?.mkdirs()
            source.copyTo(target, overwrite = true)
            modelReady.set(true)
            Log.i(TAG, "OCR model adopted (${target.length()} bytes)")
            true
        } catch (t: Throwable) {
            Log.w(TAG, "could not adopt the OCR model", t)
            false
        }
    }

    /** Forgets the local model, so the plugin stops running. */
    fun removeModel(context: Context) {
        modelReady.set(false)
        try {
            modelFile(context).delete()
        } catch (_: Throwable) {
        }
    }

    private fun modelFile(context: Context): File =
        File(File(context.filesDir, MODEL_DIR), MODEL_FILE)

    /**
     * Whether recognition should run for this observation.
     *
     * Both conditions matter: a model must exist, and the platform's own tree
     * must be too sparse to act on.
     */
    fun shouldRun(context: Context, accessibilityNodeCount: Int): Boolean =
        isModelDownloaded(context) && accessibilityNodeCount < SPARSE_TREE_NODE_THRESHOLD

    /**
     * Recognizes text in [frame] and returns nodes in the same shape the
     * accessibility tree uses.
     *
     * Returns an empty array when the plugin is off, busy, or fails. A failure
     * here must never fail the observation: the frame and the (empty) tree are
     * still the honest answer, and a recognition error is not something the
     * reader can act on.
     */
    fun recognize(
        context: Context,
        frame: Bitmap,
        displayId: Int,
        startId: Int = 1,
    ): JSONArray {
        val empty = JSONArray()
        if (!isModelDownloaded(context)) return empty
        // One recognition at a time: this runs on the frame drain, and a second
        // call would compete for the same CPU the stream needs.
        if (!busy.compareAndSet(false, true)) return empty
        return try {
            recognizeBlocking(context, frame, displayId, startId)
        } catch (t: Throwable) {
            Log.w(TAG, "text recognition failed", t)
            empty
        } finally {
            busy.set(false)
        }
    }

    internal data class NumberedOcrNode(
        val id: Int,
        val text: String,
        val left: Int,
        val top: Int,
        val right: Int,
        val bottom: Int,
        val clickable: Boolean,
    )

    /**
     * Filters empty/degenerate OCR boxes and assigns sequential node IDs starting
     * at [startId] so merged OCR nodes never collide with accessibility node IDs.
     */
    internal fun assignNodeIds(boxes: List<OcrTextBox>, startId: Int = 1): List<NumberedOcrNode> {
        val result = ArrayList<NumberedOcrNode>(boxes.size)
        var nextId = startId.coerceAtLeast(1)
        for (box in boxes) {
            val text = box.text.trim()
            if (text.isEmpty()) continue
            val width = box.right - box.left
            val height = box.bottom - box.top
            if (width < 4 || height < 4) continue
            result.add(
                NumberedOcrNode(
                    id = nextId,
                    text = text.take(240),
                    left = box.left,
                    top = box.top,
                    right = box.right,
                    bottom = box.bottom,
                    clickable = box.clickable,
                ),
            )
            nextId += 1
        }
        return result
    }

    /**
     * Converts recognized text boxes into the observation node JSON shape,
     * numbering from [startId] so merged nodes never collide with existing
     * accessibility node IDs.
     */
    internal fun buildNodesJson(boxes: List<OcrTextBox>, startId: Int = 1): JSONArray {
        val nodes = JSONArray()
        for (entry in assignNodeIds(boxes, startId)) {
            nodes.put(
                JSONObject().apply {
                    put("id", entry.id)
                    // The marker the transcript relies on to say this was read
                    // from pixels rather than reported by the platform.
                    put("source", "ocr")
                    put("role", "text")
                    put("text", entry.text)
                    put("bounds", JSONObject().apply {
                        put("left", entry.left)
                        put("top", entry.top)
                        put("right", entry.right)
                        put("bottom", entry.bottom)
                    })
                    put("clickable", entry.clickable)
                    put("editable", false)
                    put("scrollable", false)
                    put("focused", false)
                },
            )
        }
        return nodes
    }

    /**
     * The recognition itself.
     *
     * Kept as one clearly-marked seam. The plugin is optional, so the app must
     * build and run with no recognizer linked at all; when one is linked this is
     * the only place that changes.
     */
    private fun recognizeBlocking(
        context: Context,
        frame: Bitmap,
        displayId: Int,
        startId: Int,
    ): JSONArray {
        val boxes = VScreenOcrEngine.recognize(context, modelFile(context), frame)
        if (boxes.isEmpty()) return JSONArray()
        val nodes = buildNodesJson(boxes, startId)
        Log.i(TAG, "recognized ${nodes.length()} text boxes on display $displayId")
        return nodes
    }
}

/** One recognized line of text, in frame pixel coordinates. */
data class OcrTextBox(
    val text: String,
    val left: Int,
    val top: Int,
    val right: Int,
    val bottom: Int,
    /**
     * Whether the box looks like something to press.
     *
     * Recognition cannot know; a box whose background differs from its
     * surroundings and that is wide enough to hold a label usually is. This is
     * a hint for ordering, never a claim that a tap will work.
     */
    val clickable: Boolean = false,
)
