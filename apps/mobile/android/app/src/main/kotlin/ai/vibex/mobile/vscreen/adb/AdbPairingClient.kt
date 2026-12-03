package ai.vibex.mobile.vscreen.adb

import android.content.Context
import android.net.ssl.SSLSockets
import android.os.Build
import android.util.Log
import org.lsposed.hiddenapibypass.HiddenApiBypass
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.ByteBuffer
import java.nio.ByteOrder
import javax.net.ssl.SSLSocket

/**
 * Implements Android 11+ Wireless Debugging pairing (`_adb-tls-pairing._tcp.`) using
 * TLS 1.3 Exported Keying Material (`"adb-label\0"`), Ed25519 SPAKE2, and HKDF-SHA256
 * AES-128-GCM `PeerInfo` exchange.
 */
object AdbPairingClient {
    private const val TAG = "VibexAdbPair"

    private const val HEADER_VERSION: Byte = 1
    private const val PACKET_TYPE_SPAKE2_MSG: Byte = 0
    private const val PACKET_TYPE_PEER_INFO: Byte = 1
    private const val HEADER_SIZE = 6
    private const val MAX_PAYLOAD_SIZE = 2 * 8192
    private const val PEER_INFO_SIZE = 8192
    private const val PEER_INFO_TYPE_RSA_PUB_KEY: Byte = 0

    private const val EXPORTED_KEY_LABEL = "adb-label\u0000"
    private const val EXPORTED_KEY_SIZE = 64

    private val CLIENT_NAME = "adb pair client\u0000".toByteArray(Charsets.US_ASCII)
    private val SERVER_NAME = "adb pair server\u0000".toByteArray(Charsets.US_ASCII)

    data class PairResult(
        val ok: Boolean,
        val message: String,
    )

    fun pair(
        context: Context,
        host: String,
        port: Int,
        pairingCode: String,
    ): PairResult {
        val code = pairingCode.trim()
        if (code.length != 6 || !code.all { it.isDigit() }) {
            return PairResult(false, "Pairing code must be 6 digits")
        }
        val identity = AdbKeyStore.getOrCreateIdentity(context)
        val sslContext = AdbKeyStore.createSslContext(identity)

        val candidates = listOf(host, "127.0.0.1").distinct()
        var lastError: Throwable? = null
        for (targetHost in candidates) {
            try {
                return pairOverSocket(context, identity, sslContext, targetHost, port, code)
            } catch (t: Throwable) {
                lastError = t
                Log.w(TAG, "Pairing attempt to $targetHost:$port failed: ${t.message}")
            }
        }
        return PairResult(false, lastError?.message ?: "Wireless debugging pairing failed")
    }

    private fun pairOverSocket(
        context: Context,
        identity: AdbKeyStore.Identity,
        sslContext: javax.net.ssl.SSLContext,
        host: String,
        port: Int,
        pairingCode: String,
    ): PairResult {
        val rawSocket = Socket()
        rawSocket.connect(InetSocketAddress(host, port), 5_000)
        rawSocket.soTimeout = 10_000
        rawSocket.tcpNoDelay = true

        val sslSocket = sslContext.socketFactory.createSocket(rawSocket, host, port, true) as SSLSocket
        sslSocket.use { sock ->
            sock.soTimeout = 10_000
            sock.enabledProtocols = arrayOf("TLSv1.3")
            sock.startHandshake()

            val ekm = exportKeyingMaterial(sock)
                ?: return PairResult(false, "Failed to export TLS 1.3 keying material")

            val password = pairingCode.toByteArray(Charsets.UTF_8) + ekm
            val spake = Spake25519(Spake25519.Role.ALICE, CLIENT_NAME, SERVER_NAME)
            val mySpakeMsg = spake.generateMessage(password)

            val input = DataInputStream(sock.inputStream)
            val output = DataOutputStream(sock.outputStream)

            // 1. Exchange SPAKE2 messages
            writePacket(output, PACKET_TYPE_SPAKE2_MSG, mySpakeMsg)
            val (peerType1, peerSpakeMsg) = readPacket(input)
            if (peerType1 != PACKET_TYPE_SPAKE2_MSG || peerSpakeMsg.size != 32) {
                return PairResult(false, "Unexpected SPAKE2 response from device (type=$peerType1 len=${peerSpakeMsg.size})")
            }

            val sharedKey = spake.processMessage(peerSpakeMsg)
            val cipher = AdbPairingCipher(sharedKey)

            // 2. Exchange AES-128-GCM encrypted PeerInfo (8192 bytes)
            val pubKeyBytes = identity.toAdbPublicKeyString().toByteArray(Charsets.US_ASCII)
            require(pubKeyBytes.size < PEER_INFO_SIZE) { "ADB public key exceeds PeerInfo capacity" }
            val myPeerInfo = ByteArray(PEER_INFO_SIZE)
            myPeerInfo[0] = PEER_INFO_TYPE_RSA_PUB_KEY
            System.arraycopy(pubKeyBytes, 0, myPeerInfo, 1, pubKeyBytes.size)

            val encryptedPeerInfo = cipher.encrypt(myPeerInfo)
            writePacket(output, PACKET_TYPE_PEER_INFO, encryptedPeerInfo)

            val (peerType2, serverEncryptedPeerInfo) = readPacket(input)
            if (peerType2 != PACKET_TYPE_PEER_INFO) {
                return PairResult(false, "Unexpected PeerInfo packet type=$peerType2")
            }
            val serverPeerInfo = try {
                cipher.decrypt(serverEncryptedPeerInfo)
            } catch (_: Throwable) {
                return PairResult(false, "Pairing code rejected by device (authentication failed)")
            }
            if (serverPeerInfo.size != PEER_INFO_SIZE) {
                return PairResult(false, "Invalid PeerInfo size (${serverPeerInfo.size})")
            }

            AdbKeyStore.setPaired(context, true)
            Log.i(TAG, "Wireless debugging pairing succeeded with $host:$port")
            return PairResult(true, "Paired with device wireless debugging")
        }
    }

    private fun writePacket(output: DataOutputStream, type: Byte, payload: ByteArray) {
        val header = ByteBuffer.allocate(HEADER_SIZE).order(ByteOrder.BIG_ENDIAN)
            .put(HEADER_VERSION)
            .put(type)
            .putInt(payload.size)
            .array()
        output.write(header)
        output.write(payload)
        output.flush()
    }

    private fun readPacket(input: DataInputStream): Pair<Byte, ByteArray> {
        val headerBytes = ByteArray(HEADER_SIZE)
        input.readFully(headerBytes)
        val buf = ByteBuffer.wrap(headerBytes).order(ByteOrder.BIG_ENDIAN)
        val version = buf.get()
        val type = buf.get()
        val len = buf.int
        if (version != HEADER_VERSION) {
            throw IllegalStateException("Unsupported ADB pairing header version: $version")
        }
        if (len <= 0 || len > MAX_PAYLOAD_SIZE) {
            throw IllegalStateException("Invalid ADB pairing payload size: $len")
        }
        val payload = ByteArray(len)
        input.readFully(payload)
        return type to payload
    }

    private fun exportKeyingMaterial(sslSocket: SSLSocket): ByteArray? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val res = SSLSockets.exportKeyingMaterial(
                sslSocket,
                EXPORTED_KEY_LABEL,
                null,
                EXPORTED_KEY_SIZE,
            )
            if (res != null && res.size == EXPORTED_KEY_SIZE) {
                return res
            }
        }
        // Android 11 (API 30) fallback via platform Conscrypt socket reflection.
        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                HiddenApiBypass.addHiddenApiExemptions("")
            }
            val method = sslSocket.javaClass.getMethod(
                "exportKeyingMaterial",
                String::class.java,
                ByteArray::class.java,
                Int::class.javaPrimitiveType,
            )
            val res = method.invoke(sslSocket, EXPORTED_KEY_LABEL, null, EXPORTED_KEY_SIZE) as? ByteArray
            if (res != null && res.size == EXPORTED_KEY_SIZE) res else null
        } catch (t: Throwable) {
            Log.e(TAG, "Conscrypt exportKeyingMaterial fallback failed", t)
            null
        }
    }
}
