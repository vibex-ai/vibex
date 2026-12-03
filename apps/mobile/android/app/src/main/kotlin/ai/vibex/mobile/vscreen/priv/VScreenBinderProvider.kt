package ai.vibex.mobile.vscreen.priv

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.Binder
import android.os.Bundle
import android.os.Process
import android.util.Log

/**
 * Local Binder handoff endpoint used by [VScreenShellMain] (running at `uid=2000`
 * via built-in Wireless ADB or `su 2000`) to register its live [IVScreenPrivileged]
 * Binder with the Vibex app process.
 *
 * Security invariants:
 * - Rejects any caller whose kernel-verified UID is neither `Process.SHELL_UID` (2000) nor `0` (root).
 * - Requires a fresh single-use 256-bit token issued by [PrivilegeBridge].
 */
class VScreenBinderProvider : ContentProvider() {
    companion object {
        private const val TAG = "VibexBinderProv"
        const val METHOD_REGISTER_BINDER = "register_binder"
        const val EXTRA_TOKEN = "token"
        const val EXTRA_BINDER = "binder"
        const val EXTRA_PORT = "port"
    }

    override fun onCreate(): Boolean = true

    override fun call(method: String, arg: String?, extras: Bundle?): Bundle {
        val callerUid = Binder.getCallingUid()
        if (callerUid != Process.SHELL_UID && callerUid != 0) {
            Log.w(TAG, "Rejected unauthorized Binder registration from uid=$callerUid")
            throw SecurityException("Unauthorized caller UID $callerUid")
        }
        if (method != METHOD_REGISTER_BINDER || extras == null) {
            return Bundle().apply { putBoolean("ok", false) }
        }
        val token = extras.getString(EXTRA_TOKEN).orEmpty()
        val binder = extras.getBinder(EXTRA_BINDER)
        val port = extras.getInt(EXTRA_PORT, -1)
        val ctx = context?.applicationContext
        val accepted = if (ctx != null && binder != null && token.isNotBlank()) {
            PrivilegeBridge.onShellBinderRegistered(ctx, token, binder, port)
        } else {
            false
        }
        return Bundle().apply { putBoolean("ok", accepted) }
    }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor? = null

    override fun getType(uri: Uri): String? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = 0
    override fun update(
        uri: Uri,
        values: ContentValues?,
        selection: String?,
        selectionArgs: Array<out String>?,
    ): Int = 0
}
