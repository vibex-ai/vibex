package ai.vibex.mobile

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import android.util.Log
import android.webkit.MimeTypeMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.util.concurrent.Executors

/**
 * Handles Android system share intents (ACTION_SEND / ACTION_SEND_MULTIPLE) for
 * text, images, screenshots, and arbitrary files, staging them into app cache
 * and handing them to the Rust composer via [NativeHost].
 */
object ShareIntakeHelper {
    private const val TAG = "VibexShareIntake"
    private const val MAX_FILES = 9
    private const val MAX_FILE_BYTES = 20L * 1024L * 1024L
    private const val STAGING_DIR = "shared_intake"

    private val ioExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "vibex-share-intake").apply { isDaemon = true }
    }

    @JvmStatic
    fun handleIntent(context: Context, intent: Intent?) {
        if (intent == null) return
        val action = intent.action ?: return
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) {
            return
        }

        val sharedText = extractText(intent)
        if (sharedText != null) {
            NativeHost.nativeShareText(sharedText)
        }

        val uris = extractUris(intent)
        if (uris.isEmpty()) {
            return
        }

        val appCtx = context.applicationContext
        val fallbackMime = intent.type
        ioExecutor.execute {
            stageAndDeliver(appCtx, uris, fallbackMime)
        }
    }

    /**
     * Delivers already-staged local files (e.g. from screenshot capture or annotation)
     * straight into the active session composer.
     */
    @JvmStatic
    fun deliverStagedFiles(files: List<StagedFile>) {
        if (files.isEmpty()) return
        val array = JSONArray()
        for (item in files.take(MAX_FILES)) {
            array.put(
                JSONObject()
                    .put("path", item.path)
                    .put("label", item.label)
                    .put("mimeType", item.mimeType)
            )
        }
        NativeHost.nativeShareFiles(array.toString())
    }

    data class StagedFile(
        val path: String,
        val label: String,
        val mimeType: String,
    )

    private fun extractText(intent: Intent): String? {
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.trim().orEmpty()
        val subject = intent.getCharSequenceExtra(Intent.EXTRA_SUBJECT)?.toString()?.trim().orEmpty()
        val combined = when {
            text.isNotEmpty() && subject.isNotEmpty() && !text.startsWith(subject) ->
                "$subject\n$text"
            text.isNotEmpty() -> text
            subject.isNotEmpty() -> subject
            else -> ""
        }
        return combined.ifEmpty { null }
    }

    @Suppress("DEPRECATION")
    private fun extractUris(intent: Intent): List<Uri> {
        val result = LinkedHashSet<Uri>()
        when (intent.action) {
            Intent.ACTION_SEND -> {
                val single: Uri? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
                if (single != null) result.add(single)
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                val list: ArrayList<Uri>? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                }
                if (list != null) {
                    for (u in list) {
                        if (result.size >= MAX_FILES) break
                        result.add(u)
                    }
                }
            }
        }
        val clip = intent.clipData
        if (clip != null) {
            for (i in 0 until clip.itemCount) {
                if (result.size >= MAX_FILES) break
                val u = clip.getItemAt(i)?.uri
                if (u != null) result.add(u)
            }
        }
        return result.take(MAX_FILES)
    }

    private fun isBlockedLoopbackUri(context: Context, uri: Uri): Boolean {
        val scheme = uri.scheme?.lowercase() ?: return true
        if (scheme == ContentResolver.SCHEME_CONTENT) {
            val authority = uri.authority?.lowercase().orEmpty()
            val pkg = context.packageName.lowercase()
            if (authority == pkg || authority.startsWith("$pkg.")) {
                return true
            }
            return false
        }
        if (scheme == ContentResolver.SCHEME_FILE) {
            val rawPath = uri.path ?: return true
            val canonical = try {
                File(rawPath).canonicalPath
            } catch (_: Exception) {
                return true
            }
            val privateRoots = listOfNotNull(
                context.dataDir?.canonicalPath,
                context.filesDir?.canonicalPath,
                context.cacheDir?.canonicalPath,
            )
            if (privateRoots.any { root -> canonical == root || canonical.startsWith("$root/") }) {
                return true
            }
            return false
        }
        return true
    }

    private fun stageAndDeliver(context: Context, uris: List<Uri>, fallbackMime: String?) {
        val stagingDir = File(context.cacheDir, STAGING_DIR)
        if (!stagingDir.exists() && !stagingDir.mkdirs()) {
            Log.w(TAG, "failed to create staging dir")
            return
        }
        pruneOldStagedFiles(stagingDir)

        val staged = ArrayList<StagedFile>(uris.size)
        val ts = System.currentTimeMillis()
        for ((index, uri) in uris.withIndex()) {
            if (isBlockedLoopbackUri(context, uri)) {
                Log.w(TAG, "rejected loopback or unsupported share URI: $uri")
                continue
            }
            try {
                val (displayName, resolvedMime) = resolveMetadata(context, uri, fallbackMime)
                val safeExt = resolveExtension(displayName, resolvedMime)
                val destName = "share-$ts-${index + 1}$safeExt"
                val dest = File(stagingDir, destName)
                val copied = copyCapped(context, uri, dest)
                if (!copied) {
                    dest.delete()
                    continue
                }
                staged.add(
                    StagedFile(
                        path = dest.absolutePath,
                        label = displayName.ifBlank { destName },
                        mimeType = resolvedMime,
                    )
                )
            } catch (err: Exception) {
                Log.w(TAG, "failed to stage shared URI $uri: ${err.message}")
            }
        }
        if (staged.isNotEmpty()) {
            deliverStagedFiles(staged)
        }
    }

    private fun resolveMetadata(
        context: Context,
        uri: Uri,
        fallbackMime: String?,
    ): Pair<String, String> {
        var name = ""
        if (uri.scheme == ContentResolver.SCHEME_CONTENT) {
            try {
                context.contentResolver.query(
                    uri,
                    arrayOf(OpenableColumns.DISPLAY_NAME),
                    null,
                    null,
                    null,
                )?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        if (idx >= 0) {
                            name = cursor.getString(idx).orEmpty()
                        }
                    }
                }
            } catch (_: Exception) {
            }
        }
        if (name.isBlank()) {
            name = uri.lastPathSegment?.substringAfterLast('/')?.trim().orEmpty()
        }
        name = name.replace(Regex("[/\\\\\\u0000]"), "_").trim()

        var mime = try {
            context.contentResolver.getType(uri)
        } catch (_: Exception) {
            null
        }
        if (mime.isNullOrBlank() || mime == "*/*") {
            val ext = name.substringAfterLast('.', "").lowercase()
            if (ext.isNotEmpty()) {
                mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
            }
        }
        if (mime.isNullOrBlank() || mime == "*/*") {
            mime = if (!fallbackMime.isNullOrBlank() && fallbackMime != "*/*") {
                fallbackMime
            } else {
                "application/octet-stream"
            }
        }
        if (name.isBlank()) {
            val ext = MimeTypeMap.getSingleton().getExtensionFromMimeType(mime).orEmpty()
            name = if (ext.isNotEmpty()) "shared.$ext" else "shared-file"
        }
        return name to mime
    }

    private fun resolveExtension(displayName: String, mimeType: String): String {
        val rawExt = displayName.substringAfterLast('.', "")
            .lowercase()
            .filter { it.isLetterOrDigit() }
            .take(8)
        if (rawExt.isNotEmpty()) {
            return ".$rawExt"
        }
        val mapped = MimeTypeMap.getSingleton().getExtensionFromMimeType(mimeType)
            ?.lowercase()
            ?.filter { it.isLetterOrDigit() }
            ?.take(8)
            .orEmpty()
        return if (mapped.isNotEmpty()) ".$mapped" else ".bin"
    }

    private fun copyCapped(context: Context, uri: Uri, dest: File): Boolean {
        val input = context.contentResolver.openInputStream(uri) ?: return false
        input.use { stream ->
            FileOutputStream(dest).use { out ->
                val buffer = ByteArray(16 * 1024)
                var total = 0L
                while (true) {
                    val read = stream.read(buffer)
                    if (read < 0) break
                    total += read
                    if (total > MAX_FILE_BYTES) {
                        Log.w(TAG, "shared file exceeds 20 MiB limit: $uri")
                        return false
                    }
                    out.write(buffer, 0, read)
                }
                out.flush()
                return total > 0L
            }
        }
    }

    private fun pruneOldStagedFiles(dir: File) {
        val cutoff = System.currentTimeMillis() - 60L * 60L * 1000L
        dir.listFiles()?.forEach { file ->
            if (file.isFile && file.lastModified() < cutoff) {
                file.delete()
            }
        }
    }
}
