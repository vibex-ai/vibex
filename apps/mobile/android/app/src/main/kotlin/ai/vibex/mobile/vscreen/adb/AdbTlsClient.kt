package ai.vibex.mobile.vscreen.adb

import android.content.Context
import android.util.Log
import java.io.ByteArrayOutputStream
import java.io.Closeable
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.SSLSocket

/**
 * Lightweight AOSP ADB over mutual TLS 1.3 client (`_adb-tls-connect._tcp.`) capable
 * of executing local `uid=2000 (shell)` commands on the device without external apps.
 */
class AdbTlsClient private constructor(
    private val socket: Socket,
    private val input: DataInputStream,
    private val output: DataOutputStream,
    val banner: String,
) : Closeable {

    private val streamIdCounter = AtomicInteger(1)

    /**
     * Runs a shell command on `adbd` via `shell:<command>` and returns captured stdout/stderr.
     * If [stdinBytes] is provided, it is written to the remote shell stream as soon as `OKAY`
     * arrives.
     */
    fun execShell(
        command: String,
        stdinBytes: ByteArray? = null,
        maxWaitMs: Int = 10_000,
    ): String {
        socket.soTimeout = maxWaitMs
        val localId = streamIdCounter.incrementAndGet()
        val dest = "shell:$command\u0000".toByteArray(Charsets.UTF_8)
        writeMessage(output, A_OPEN, localId, 0, dest)

        var remoteId = 0
        var stdinSent = false
        val out = ByteArrayOutputStream()

        while (true) {
            val msg = readMessage(input)
            when (msg.command) {
                A_OKAY -> {
                    if (msg.arg1 == localId) {
                        remoteId = msg.arg0
                        if (stdinBytes != null && !stdinSent) {
                            stdinSent = true
                            writeMessage(output, A_WRTE, localId, remoteId, stdinBytes)
                        }
                    }
                }

                A_WRTE -> {
                    if (msg.arg1 == localId) {
                        remoteId = msg.arg0
                        if (msg.data.isNotEmpty()) {
                            out.write(msg.data)
                        }
                        writeMessage(output, A_OKAY, localId, remoteId, ByteArray(0))
                    }
                }

                A_CLSE -> {
                    if (msg.arg1 == localId) {
                        if (remoteId != 0) {
                            try {
                                writeMessage(output, A_CLSE, localId, remoteId, ByteArray(0))
                            } catch (_: Throwable) {
                            }
                        }
                        break
                    }
                }

                else -> {
                    // Ignore unrelated multiplex frames.
                }
            }
        }
        return out.toString(Charsets.UTF_8.name())
    }

    override fun close() {
        try {
            socket.close()
        } catch (_: Throwable) {
        }
    }

    private data class AdbMessage(
        val command: Int,
        val arg0: Int,
        val arg1: Int,
        val data: ByteArray,
    )

    companion object {
        private const val TAG = "VibexAdbTls"

        private const val A_CNXN = 0x4E584E43 // "CNXN"
        private const val A_AUTH = 0x48545541 // "AUTH"
        private const val A_STLS = 0x534C5453 // "STLS"
        private const val A_OPEN = 0x4E45504F // "OPEN"
        private const val A_OKAY = 0x59414B4F // "OKAY"
        private const val A_CLSE = 0x45534C43 // "CLSE"
        private const val A_WRTE = 0x45545257 // "WRTE"

        private const val A_VERSION = 0x01000001
        private const val A_STLS_VERSION = 0x01000000
        private const val MAX_PAYLOAD = 1024 * 1024
        private const val HEADER_SIZE = 24

        fun connect(context: Context, host: String, port: Int, timeoutMs: Int = 6_000): AdbTlsClient {
            val identity = AdbKeyStore.getOrCreateIdentity(context)
            val sslContext = AdbKeyStore.createSslContext(identity)
            val candidates = listOf(host, "127.0.0.1").distinct()
            var lastError: Throwable? = null
            for (targetHost in candidates) {
                try {
                    return connectOnce(sslContext, targetHost, port, timeoutMs)
                } catch (t: Throwable) {
                    lastError = t
                    Log.w(TAG, "ADB TLS connect to $targetHost:$port failed: ${t.message}")
                }
            }
            throw (lastError ?: IllegalStateException("Failed to connect to local ADB TLS service"))
        }

        private fun connectOnce(
            sslContext: javax.net.ssl.SSLContext,
            host: String,
            port: Int,
            timeoutMs: Int,
        ): AdbTlsClient {
            val rawSocket = Socket()
            rawSocket.connect(InetSocketAddress(host, port), timeoutMs)
            rawSocket.soTimeout = timeoutMs
            rawSocket.tcpNoDelay = true

            var activeSocket: Socket = rawSocket
            try {
                var input = DataInputStream(rawSocket.inputStream)
                var output = DataOutputStream(rawSocket.outputStream)

                val hostBanner = "host::features=shell_v2,cmd\u0000".toByteArray(Charsets.UTF_8)
                writeMessage(output, A_CNXN, A_VERSION, MAX_PAYLOAD, hostBanner)

                val reply = readMessage(input)
                when (reply.command) {
                    A_STLS -> {
                        writeMessage(output, A_STLS, A_STLS_VERSION, 0, ByteArray(0))
                        val sslSocket = sslContext.socketFactory.createSocket(
                            rawSocket,
                            host,
                            port,
                            true,
                        ) as SSLSocket
                        activeSocket = sslSocket
                        sslSocket.soTimeout = timeoutMs
                        sslSocket.enabledProtocols = arrayOf("TLSv1.3")
                        sslSocket.startHandshake()
                        input = DataInputStream(sslSocket.inputStream)
                        output = DataOutputStream(sslSocket.outputStream)

                        val cnxn = readMessage(input)
                        if (cnxn.command != A_CNXN) {
                            throw IllegalStateException(
                                "Expected encrypted CNXN after TLS upgrade, got 0x${cnxn.command.toString(16)}",
                            )
                        }
                        val banner = String(cnxn.data, Charsets.UTF_8).trimEnd('\u0000')
                        Log.i(TAG, "ADB TLS connected to $host:$port ($banner)")
                        return AdbTlsClient(sslSocket, input, output, banner)
                    }

                    A_CNXN -> {
                        val banner = String(reply.data, Charsets.UTF_8).trimEnd('\u0000')
                        return AdbTlsClient(rawSocket, input, output, banner)
                    }

                    A_AUTH -> {
                        throw SecurityException("Device requested legacy AUTH; wireless pairing is required")
                    }

                    else -> {
                        throw IllegalStateException("Unexpected ADB handshake command 0x${reply.command.toString(16)}")
                    }
                }
            } catch (t: Throwable) {
                try {
                    activeSocket.close()
                } catch (_: Throwable) {
                }
                throw t
            }
        }

        private fun writeMessage(
            output: DataOutputStream,
            command: Int,
            arg0: Int,
            arg1: Int,
            data: ByteArray,
        ) {
            var sum = 0
            for (b in data) {
                sum += b.toInt() and 0xFF
            }
            val header = ByteBuffer.allocate(HEADER_SIZE).order(ByteOrder.LITTLE_ENDIAN)
                .putInt(command)
                .putInt(arg0)
                .putInt(arg1)
                .putInt(data.size)
                .putInt(sum)
                .putInt(command.inv())
                .array()
            output.write(header)
            if (data.isNotEmpty()) {
                output.write(data)
            }
            output.flush()
        }

        private fun readMessage(input: DataInputStream): AdbMessage {
            val headerBytes = ByteArray(HEADER_SIZE)
            input.readFully(headerBytes)
            val buf = ByteBuffer.wrap(headerBytes).order(ByteOrder.LITTLE_ENDIAN)
            val cmd = buf.int
            val arg0 = buf.int
            val arg1 = buf.int
            val dataLen = buf.int
            @Suppress("UNUSED_VARIABLE")
            val crc = buf.int
            val magic = buf.int
            if (magic != cmd.inv()) {
                throw IllegalStateException("Corrupted ADB frame magic for cmd=0x${cmd.toString(16)}")
            }
            if (dataLen < 0 || dataLen > MAX_PAYLOAD * 2) {
                throw IllegalStateException("Invalid ADB frame length $dataLen")
            }
            val data = ByteArray(dataLen)
            if (dataLen > 0) {
                input.readFully(data)
            }
            return AdbMessage(cmd, arg0, arg1, data)
        }
    }
}
