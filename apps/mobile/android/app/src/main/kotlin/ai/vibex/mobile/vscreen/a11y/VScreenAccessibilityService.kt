package ai.vibex.mobile.vscreen.a11y

import ai.vibex.mobile.capsule.CapsuleOverlayController
import ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher
import ai.vibex.mobile.vscreen.ui.VScreenOverlay
import android.accessibilityservice.AccessibilityService
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.util.Log
import android.view.Display
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityWindowInfo
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicReference

/**
 * Read-only AccessibilityService used for two strictly scoped purposes on the
 * virtual display (`displayId > 0`):
 *
 * 1. Extracting a compact numbered UI tree of windows belonging ONLY to the
 *    virtual display (`window.displayId == displayId`). Never reads display 0.
 * 2. Hosting `TYPE_ACCESSIBILITY_OVERLAY` previews when enabled, supporting
 *    explicit user-triggered main-screen capture for the floating capsule, and
 *    providing `ACTION_SET_TEXT` / `ACTION_CLICK` fallback for targeted
 *    virtual-display nodes.
 */
class VScreenAccessibilityService : AccessibilityService() {

    companion object {
        private const val TAG = "VibexVScreenA11y"
        private val activeInstance = AtomicReference<VScreenAccessibilityService?>(null)

        // Maps ephemeral observe node IDs (n1, n2, ...) to node lookup metadata
        // from the most recent dumpUiTree call for a given displayId.
        private val nodeCache = ConcurrentHashMap<String, NodeLocator>()
        @Volatile
        private var cachedDisplayId: Int = -1

        val instance: VScreenAccessibilityService?
            get() = activeInstance.get()

        fun isConnected(): Boolean = activeInstance.get() != null
    }

    private val cacheLock = Any()
    private var activeCacheUsers = 0

    data class NodeLocator(
        val displayId: Int,
        val bounds: Rect,
        val resourceId: String?,
        val text: String?,
        val contentDesc: String?,
        val className: String?,
    )

    override fun onServiceConnected() {
        super.onServiceConnected()
        // Keep AccessibilityCache disabled while idle on Android 13+ so
        // system_server does not wake or flood a backgrounded/frozen Vibex
        // process with CACHE_CRITICAL_EVENTS_MASK (incl. TYPE_WINDOW_CONTENT_CHANGED)
        // Binder IPCs. Active pull-on-demand queries re-enable it transiently
        // via withTemporaryCache for batched descendant prefetching.
        setCacheEnabledSafely(false)
        activeInstance.set(this)
        Log.i(TAG, "VScreenAccessibilityService connected")
        try {
            CapsuleOverlayController.onAccessibilityChanged(this)
        } catch (_: Throwable) {
        }
        notifyReadinessSafely()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        // Strictly pull-on-demand during observe; no continuous scraping.
    }

    override fun onInterrupt() {
        // No-op
    }

    override fun onUnbind(intent: Intent?): Boolean {
        detachInstance("unbound")
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        detachInstance("destroyed")
        super.onDestroy()
    }

    private fun detachInstance(reason: String) {
        val cleared = activeInstance.compareAndSet(this, null)
        if (cleared) {
            nodeCache.clear()
            Log.i(TAG, "VScreenAccessibilityService $reason")
        }
        try {
            VScreenOverlay.onAccessibilityServiceDisconnected(this)
        } catch (_: Throwable) {
        }
        try {
            CapsuleOverlayController.onAccessibilityChanged(this)
        } catch (_: Throwable) {
        }
        if (cleared) {
            notifyReadinessSafely()
        }
    }

    private fun notifyReadinessSafely() {
        try {
            PhoneRpcDispatcher.emitReadinessChanged()
        } catch (_: Throwable) {
            // Safe when onServiceConnected runs during cold start before MainActivity/NativeHost.
        }
    }

    private fun setCacheEnabledSafely(enabled: Boolean) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            try {
                setCacheEnabled(enabled)
            } catch (t: Throwable) {
                Log.d(TAG, "setCacheEnabled($enabled) skipped: ${t.message}")
            }
        }
    }

    /**
     * Enables AccessibilityCache strictly for the duration of a pull-on-demand
     * traversal so `getChild()` benefits from batched descendant prefetching,
     * then disables and wipes it in `finally` to prevent background IPC flood
     * and guarantee fresh windows on every observe.
     */
    private inline fun <T> withTemporaryCache(block: () -> T): T {
        synchronized(cacheLock) {
            if (activeCacheUsers == 0) {
                setCacheEnabledSafely(true)
            }
            activeCacheUsers += 1
        }
        return try {
            block()
        } finally {
            synchronized(cacheLock) {
                activeCacheUsers = (activeCacheUsers - 1).coerceAtLeast(0)
                if (activeCacheUsers == 0) {
                    setCacheEnabledSafely(false)
                }
            }
        }
    }

    /**
     * Extracts up to [maxNodes] interactive / meaningful UI nodes strictly from
     * windows belonging to [displayId] (never `displayId <= 0`).
     */
    fun dumpUiTree(displayId: Int, maxNodes: Int = 80): JSONArray {
        val result = JSONArray()
        if (displayId <= 0) return result

        return withTemporaryCache {
            val matchingWindows = collectWindowsForDisplay(displayId)
            nodeCache.clear()
            cachedDisplayId = displayId

            var nextId = 1
            val limit = maxNodes.coerceIn(1, 200)
            for (window in matchingWindows) {
                val root = try {
                    window.root
                } catch (_: Throwable) {
                    null
                } ?: continue
                try {
                    nextId = walkNode(root, displayId, result, nextId, limit, 0)
                } finally {
                    recycleQuietly(root)
                }
                if (result.length() >= limit) break
            }
            result
        }
    }

    /**
     * Tier-1 text injection: sets text directly on a virtual-display node via
     * `ACTION_SET_TEXT` without touching the system clipboard.
     */
    fun setTextOnNode(displayId: Int, nodeId: String?, text: String): Boolean {
        if (displayId <= 0) return false
        return withTemporaryCache {
            val target = if (!nodeId.isNullOrBlank()) {
                findMatchingNode(displayId, nodeId)
            } else {
                findFocusedEditableNode(displayId)
            } ?: return@withTemporaryCache false
            try {
                val args = Bundle().apply {
                    putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text)
                }
                target.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
            } catch (t: Throwable) {
                Log.w(TAG, "ACTION_SET_TEXT failed", t)
                false
            } finally {
                recycleQuietly(target)
            }
        }
    }

    /**
     * Fallback click via `ACTION_CLICK` (also works when screen is off or
     * when a node target is requested directly).
     */
    fun clickNodeFallback(displayId: Int, nodeId: String): Boolean {
        if (displayId <= 0) return false
        return withTemporaryCache {
            val target = findMatchingNode(displayId, nodeId) ?: return@withTemporaryCache false
            try {
                var current: AccessibilityNodeInfo? = target
                while (current != null) {
                    if (current.isClickable) {
                        val ok = current.performAction(AccessibilityNodeInfo.ACTION_CLICK)
                        if (current !== target) recycleQuietly(current)
                        return@withTemporaryCache ok
                    }
                    val parent = current.parent
                    if (current !== target) recycleQuietly(current)
                    current = parent
                }
                target.performAction(AccessibilityNodeInfo.ACTION_CLICK)
            } catch (t: Throwable) {
                Log.w(TAG, "ACTION_CLICK failed", t)
                false
            } finally {
                recycleQuietly(target)
            }
        }
    }

    fun resolveNodeCenter(displayId: Int, nodeId: String): Pair<Float, Float>? {
        if (displayId <= 0 || cachedDisplayId != displayId) return null
        val key = nodeId.trim().removePrefix("n")
        val loc = nodeCache[key] ?: return null
        if (loc.bounds.isEmpty) return null
        return Pair(loc.bounds.exactCenterX(), loc.bounds.exactCenterY())
    }

    private fun collectWindowsForDisplay(displayId: Int): List<AccessibilityWindowInfo> {
        val out = mutableListOf<AccessibilityWindowInfo>()
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val perDisplay = windowsOnAllDisplays
                val list = perDisplay.get(displayId)
                if (list != null) {
                    out.addAll(list)
                    return out
                }
            }
            for (w in windows) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && w.displayId == displayId) {
                    out.add(w)
                }
            }
        } catch (t: Throwable) {
            Log.w(TAG, "collectWindowsForDisplay($displayId) failed", t)
        }
        return out
    }

    private fun walkNode(
        node: AccessibilityNodeInfo,
        displayId: Int,
        out: JSONArray,
        nextIdStart: Int,
        limit: Int,
        depth: Int,
    ): Int {
        var nextId = nextIdStart
        if (out.length() >= limit || depth > 36) return nextId
        if (!node.isVisibleToUser) return nextId

        val rect = Rect()
        node.getBoundsInScreen(rect)
        val text = node.text?.toString()?.trim().orEmpty()
        val desc = node.contentDescription?.toString()?.trim().orEmpty()
        val resId = node.viewIdResourceName?.trim().orEmpty()
        val cls = node.className?.toString().orEmpty()
        val interesting = node.isClickable ||
            node.isEditable ||
            node.isScrollable ||
            node.isCheckable ||
            node.isFocused ||
            text.isNotEmpty() ||
            desc.isNotEmpty()

        if (interesting && !rect.isEmpty && rect.width() > 2 && rect.height() > 2) {
            val idInt = nextId
            val idKey = idInt.toString()
            nextId += 1
            nodeCache[idKey] = NodeLocator(
                displayId = displayId,
                bounds = Rect(rect),
                resourceId = resId.ifEmpty { null },
                text = text.ifEmpty { null },
                contentDesc = desc.ifEmpty { null },
                className = cls.ifEmpty { null },
            )
            val obj = JSONObject().apply {
                put("id", idInt)
                put("role", simplifyRole(cls))
                if (text.isNotEmpty()) put("text", text.take(240))
                if (desc.isNotEmpty()) put("content_desc", desc.take(240))
                if (resId.isNotEmpty()) put("resource_id", resId.substringAfterLast('/'))
                put("bounds", JSONObject().apply {
                    put("left", rect.left)
                    put("top", rect.top)
                    put("right", rect.right)
                    put("bottom", rect.bottom)
                })
                put("clickable", node.isClickable)
                put("editable", node.isEditable)
                put("scrollable", node.isScrollable)
                if (node.isCheckable) put("checked", node.isChecked)
                put("focused", node.isFocused)
            }
            out.put(obj)
            if (out.length() >= limit) return nextId
        }

        val childCount = node.childCount
        for (i in 0 until childCount) {
            if (out.length() >= limit) break
            val child = try {
                node.getChild(i)
            } catch (_: Throwable) {
                null
            } ?: continue
            try {
                nextId = walkNode(child, displayId, out, nextId, limit, depth + 1)
            } finally {
                recycleQuietly(child)
            }
        }
        return nextId
    }

    private fun findFocusedEditableNode(displayId: Int): AccessibilityNodeInfo? {
        for (w in collectWindowsForDisplay(displayId)) {
            val root = try { w.root } catch (_: Throwable) { null } ?: continue
            val focused = try {
                root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
            } catch (_: Throwable) {
                null
            }
            if (focused != null && focused.isEditable) {
                if (focused !== root) recycleQuietly(root)
                return focused
            }
            if (focused != null && focused !== root) recycleQuietly(focused)
            val editable = findFirstMatching(root) { it.isEditable && it.isVisibleToUser }
            if (editable !== root) recycleQuietly(root)
            if (editable != null) return editable
        }
        return null
    }

    private fun findMatchingNode(displayId: Int, nodeId: String): AccessibilityNodeInfo? {
        val key = nodeId.trim().removePrefix("n")
        val locator = nodeCache[key] ?: return null
        if (locator.displayId != displayId) return null
        for (w in collectWindowsForDisplay(displayId)) {
            val root = try { w.root } catch (_: Throwable) { null } ?: continue
            val found = findFirstMatching(root) { candidate ->
                val rect = Rect()
                candidate.getBoundsInScreen(rect)
                val sameBounds = kotlin.math.abs(rect.left - locator.bounds.left) <= 4 &&
                    kotlin.math.abs(rect.top - locator.bounds.top) <= 4 &&
                    kotlin.math.abs(rect.right - locator.bounds.right) <= 4 &&
                    kotlin.math.abs(rect.bottom - locator.bounds.bottom) <= 4
                if (!sameBounds) return@findFirstMatching false
                if (locator.resourceId != null && candidate.viewIdResourceName != locator.resourceId) {
                    return@findFirstMatching false
                }
                true
            }
            if (found !== root) recycleQuietly(root)
            if (found != null) return found
        }
        return null
    }

    private fun findFirstMatching(
        node: AccessibilityNodeInfo,
        predicate: (AccessibilityNodeInfo) -> Boolean,
    ): AccessibilityNodeInfo? {
        if (predicate(node)) return node
        for (i in 0 until node.childCount) {
            val child = try { node.getChild(i) } catch (_: Throwable) { null } ?: continue
            val match = findFirstMatching(child, predicate)
            if (match != null) {
                if (match !== child) recycleQuietly(child)
                return match
            }
            recycleQuietly(child)
        }
        return null
    }

    private fun simplifyRole(className: String): String {
        val simple = className.substringAfterLast('.')
        return when {
            simple.contains("Button", ignoreCase = true) -> "button"
            simple.contains("EditText", ignoreCase = true) -> "edit_text"
            simple.contains("TextView", ignoreCase = true) -> "text"
            simple.contains("Image", ignoreCase = true) -> "image"
            simple.contains("CheckBox", ignoreCase = true) -> "checkbox"
            simple.contains("Switch", ignoreCase = true) -> "switch"
            simple.contains("RecyclerView", ignoreCase = true) ||
                simple.contains("ListView", ignoreCase = true) ||
                simple.contains("ScrollView", ignoreCase = true) -> "scroll"
            simple.isNotEmpty() -> simple.lowercase()
            else -> "view"
        }
    }

    /**
     * Captures the user's main display (`Display.DEFAULT_DISPLAY`) strictly on
     * explicit user action (for example the floating capsule's "Ask this screen"
     * button). Requires Android 11+ (`takeScreenshot`).
     */
    fun captureMainScreenBitmap(onResult: (Bitmap?, Int) -> Unit) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            onResult(null, -1)
            return
        }
        try {
            takeScreenshot(
                Display.DEFAULT_DISPLAY,
                mainExecutor,
                object : TakeScreenshotCallback {
                    override fun onSuccess(screenshot: ScreenshotResult) {
                        val hb = screenshot.hardwareBuffer
                        val copy = try {
                            val wrapped = Bitmap.wrapHardwareBuffer(hb, screenshot.colorSpace)
                            val software = wrapped?.copy(Bitmap.Config.ARGB_8888, false)
                            wrapped?.recycle()
                            software
                        } catch (t: Throwable) {
                            Log.w(TAG, "captureMainScreenBitmap wrap failed", t)
                            null
                        } finally {
                            try {
                                hb.close()
                            } catch (_: Throwable) {
                            }
                        }
                        onResult(copy, if (copy != null) 0 else -2)
                    }

                    override fun onFailure(errorCode: Int) {
                        Log.w(TAG, "takeScreenshot failed with errorCode=$errorCode")
                        onResult(null, errorCode)
                    }
                },
            )
        } catch (t: Throwable) {
            Log.w(TAG, "takeScreenshot threw", t)
            onResult(null, -3)
        }
    }

    @Suppress("DEPRECATION")
    private fun recycleQuietly(node: AccessibilityNodeInfo) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            try {
                node.recycle()
            } catch (_: Throwable) {
                // Ignore
            }
        }
    }
}
