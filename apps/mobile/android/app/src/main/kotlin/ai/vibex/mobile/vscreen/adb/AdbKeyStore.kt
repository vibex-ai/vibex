package ai.vibex.mobile.vscreen.adb

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.provider.Settings
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.math.BigInteger
import java.net.Socket
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.KeyFactory
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.Principal
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.Signature
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.security.interfaces.RSAPublicKey
import java.security.spec.PKCS8EncodedKeySpec
import java.security.spec.X509EncodedKeySpec
import javax.crypto.Cipher
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLEngine
import javax.net.ssl.X509ExtendedKeyManager
import javax.net.ssl.X509TrustManager

/**
 * Manages the persistent RSA-2048 identity, self-signed X.509 v3 client certificate,
 * and AOSP ADB RSA public-key wire encoding used by the built-in wireless and local
 * TCP ADB clients.
 */
object AdbKeyStore {
    const val DEFAULT_LOCAL_TCP_PORT = 5555

    private const val DIR_NAME = "vscreen_adb"
    private const val PRIVATE_KEY_FILE = "adb_key.pk8"
    private const val PUBLIC_KEY_FILE = "adb_pub.der"
    private const val CERT_FILE = "adb_cert.der"
    private const val PREFS_NAME = "vibex_vscreen_adb"
    private const val KEY_PAIRED = "wireless_adb_paired"
    private const val KEY_LOCAL_TCP_AUTHORIZED = "local_adb_tcp_authorized"
    private const val KEY_LOCAL_TCP_PORT = "local_adb_tcp_port"
    private const val KEY_DAEMON_SECRET = "shell_daemon_secret"
    private const val KEY_DAEMON_PORT = "shell_daemon_port"

    private const val RSA_MODULUS_BITS = 2048
    private const val RSA_MODULUS_BYTES = RSA_MODULUS_BITS / 8 // 256
    private const val RSA_MODULUS_WORDS = RSA_MODULUS_BYTES / 4 // 64
    private const val ADB_PUBKEY_STRUCT_BYTES = 4 + 4 + RSA_MODULUS_BYTES + RSA_MODULUS_BYTES + 4 // 524

    // DER-encoded ASN.1 DigestInfo prefix for SHA-1 (RFC 8017 §9.2):
    // SEQUENCE { SEQUENCE { OID 1.3.14.3.2.26 (sha1), NULL }, OCTET STRING (20 bytes) }
    internal val SHA1_DIGEST_INFO_PREFIX = byteArrayOf(
        0x30, 0x21,
        0x30, 0x09,
        0x06, 0x05, 0x2B, 0x0E, 0x03, 0x02, 0x1A,
        0x05, 0x00,
        0x04, 0x14,
    )

    data class Identity(
        val keyPair: KeyPair,
        val certificate: X509Certificate,
    ) {
        /**
         * Encodes the RSA-2048 public key in the AOSP `RSAPublicKey` binary struct,
         * Base64-encoded with the `" vibex@android\u0000"` suffix expected by `adbd`.
         */
        fun toAdbPublicKeyString(): String {
            val rsaPub = keyPair.public as RSAPublicKey
            val raw = encodeAdbRsaPublicKey(rsaPub)
            val b64 = java.util.Base64.getEncoder().encodeToString(raw)
            return "$b64 vibex@android\u0000"
        }
    }

    @Volatile
    private var cachedIdentity: Identity? = null

    fun getOrCreateIdentity(context: Context): Identity {
        cachedIdentity?.let { return it }
        synchronized(this) {
            cachedIdentity?.let { return it }
            val dir = File(context.applicationContext.filesDir, DIR_NAME).apply { mkdirs() }
            val privFile = File(dir, PRIVATE_KEY_FILE)
            val pubFile = File(dir, PUBLIC_KEY_FILE)
            val certFile = File(dir, CERT_FILE)

            val loaded = if (privFile.exists() && pubFile.exists() && certFile.exists()) {
                try {
                    val kf = KeyFactory.getInstance("RSA")
                    val priv = kf.generatePrivate(PKCS8EncodedKeySpec(privFile.readBytes()))
                    val pub = kf.generatePublic(X509EncodedKeySpec(pubFile.readBytes()))
                    val cf = CertificateFactory.getInstance("X.509")
                    val cert = cf.generateCertificate(ByteArrayInputStream(certFile.readBytes())) as X509Certificate
                    cert.verify(pub)
                    Identity(KeyPair(pub, priv), cert)
                } catch (_: Throwable) {
                    null
                }
            } else {
                null
            }

            val identity = loaded ?: generateIdentity().also { created ->
                privFile.writeBytes(created.keyPair.private.encoded)
                pubFile.writeBytes(created.keyPair.public.encoded)
                certFile.writeBytes(created.certificate.encoded)
                // If identity was regenerated, prior adbd pairing and local TCP grants are invalidated.
                setPaired(context, false)
                setLocalTcpAuthorized(context, false)
            }
            cachedIdentity = identity
            return identity
        }
    }

    /**
     * Signs an `adbd` classic `ADB_AUTH_TOKEN` challenge using PKCS#1 v1.5 over the
     * raw SHA-1 DigestInfo + token payload (`adbd` verifies the 20-byte token directly
     * as a pre-computed SHA-1 digest via `RSA_verify(NID_sha1, token, ...)`).
     */
    fun signAdbAuthToken(identity: Identity, token: ByteArray): ByteArray {
        require(token.size == 20) { "Expected 20-byte ADB auth token, got ${token.size}" }
        val payload = ByteArray(SHA1_DIGEST_INFO_PREFIX.size + token.size)
        System.arraycopy(SHA1_DIGEST_INFO_PREFIX, 0, payload, 0, SHA1_DIGEST_INFO_PREFIX.size)
        System.arraycopy(token, 0, payload, SHA1_DIGEST_INFO_PREFIX.size, token.size)
        val cipher = Cipher.getInstance("RSA/ECB/PKCS1Padding")
        cipher.init(Cipher.ENCRYPT_MODE, identity.keyPair.private)
        return cipher.doFinal(payload)
    }

    fun isPaired(context: Context): Boolean =
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_PAIRED, false)

    fun setPaired(context: Context, paired: Boolean) {
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_PAIRED, paired)
            .apply()
    }

    fun isLocalTcpAuthorized(context: Context): Boolean =
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_LOCAL_TCP_AUTHORIZED, false)

    fun setLocalTcpAuthorized(context: Context, authorized: Boolean) {
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_LOCAL_TCP_AUTHORIZED, authorized)
            .apply()
    }

    fun getLocalTcpPort(context: Context): Int {
        val sysPort = readSystemAdbTcpPort()
        if (sysPort != null) return sysPort
        val saved = context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getInt(KEY_LOCAL_TCP_PORT, DEFAULT_LOCAL_TCP_PORT)
        return if (saved in 1..65535) saved else DEFAULT_LOCAL_TCP_PORT
    }

    fun setLocalTcpPort(context: Context, port: Int) {
        if (port !in 1..65535) return
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putInt(KEY_LOCAL_TCP_PORT, port)
            .apply()
    }

    @SuppressLint("PrivateApi")
    fun readSystemAdbTcpPort(): Int? {
        return try {
            val sp = Class.forName("android.os.SystemProperties")
            val get = sp.getMethod("get", String::class.java, String::class.java)
            val raw = (get.invoke(null, "service.adb.tcp.port", "") as? String)?.trim().orEmpty()
            val port = raw.toIntOrNull()
            if (port != null && port in 1..65535) port else null
        } catch (_: Throwable) {
            null
        }
    }

    fun isUsbDebuggingEnabled(context: Context): Boolean = try {
        Settings.Global.getInt(context.applicationContext.contentResolver, Settings.Global.ADB_ENABLED, 0) == 1
    } catch (_: Throwable) {
        false
    }

    fun isWirelessDebuggingEnabled(context: Context): Boolean = try {
        Settings.Global.getInt(context.applicationContext.contentResolver, "adb_wifi_enabled", 0) == 1
    } catch (_: Throwable) {
        false
    }

    fun hasWriteSecureSettings(context: Context): Boolean = try {
        context.applicationContext.checkSelfPermission(Manifest.permission.WRITE_SECURE_SETTINGS) ==
            PackageManager.PERMISSION_GRANTED
    } catch (_: Throwable) {
        false
    }

    fun tryEnableWirelessDebugging(context: Context): Boolean {
        val app = context.applicationContext
        if (!hasWriteSecureSettings(app)) return false
        return try {
            Settings.Global.putInt(app.contentResolver, "adb_wifi_enabled", 1)
        } catch (_: Throwable) {
            false
        }
    }

    fun isWifiConnected(context: Context): Boolean {
        val cm = context.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
            ?: return false
        return try {
            val active = cm.activeNetwork ?: return false
            val caps = cm.getNetworkCapabilities(active) ?: return false
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
        } catch (_: Throwable) {
            false
        }
    }

    fun getOrCreateDaemonSecret(context: Context): String {
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val existing = prefs.getString(KEY_DAEMON_SECRET, null)
        if (!existing.isNullOrBlank() && existing.length >= 32) {
            return existing
        }
        val bytes = ByteArray(32)
        SecureRandom().nextBytes(bytes)
        val hex = bytes.joinToString("") { "%02x".format(it) }
        prefs.edit().putString(KEY_DAEMON_SECRET, hex).apply()
        return hex
    }

    fun getLastDaemonPort(context: Context): Int =
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getInt(KEY_DAEMON_PORT, -1)

    fun setLastDaemonPort(context: Context, port: Int) {
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putInt(KEY_DAEMON_PORT, port)
            .apply()
    }

    /**
     * Creates a TLS 1.3 [SSLContext] configured with our persistent client certificate.
     * The server certificate is not PKI-verified because `adbd` generates ephemeral
     * self-signed certificates; authentication happens via SPAKE2 (during pairing) and
     * `adbd` client-certificate verification (during connect).
     */
    fun createSslContext(identity: Identity): SSLContext {
        val keyManager = object : X509ExtendedKeyManager() {
            private val alias = "vibex-adb"

            override fun getClientAliases(keyType: String?, issuers: Array<out Principal>?): Array<String> =
                arrayOf(alias)

            override fun chooseClientAlias(
                keyType: Array<out String>?,
                issuers: Array<out Principal>?,
                socket: Socket?,
            ): String = alias

            override fun chooseEngineClientAlias(
                keyType: Array<out String>?,
                issuers: Array<out Principal>?,
                engine: SSLEngine?,
            ): String = alias

            override fun getServerAliases(keyType: String?, issuers: Array<out Principal>?): Array<String> =
                emptyArray()

            override fun chooseServerAlias(
                keyType: String?,
                issuers: Array<out Principal>?,
                socket: Socket?,
            ): String? = null

            override fun getCertificateChain(alias: String?): Array<X509Certificate> =
                arrayOf(identity.certificate)

            override fun getPrivateKey(alias: String?): PrivateKey =
                identity.keyPair.private
        }

        val trustAll = object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {}
            override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {}
            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
        }

        val ctx = SSLContext.getInstance("TLSv1.3")
        ctx.init(arrayOf(keyManager), arrayOf(trustAll), SecureRandom())
        return ctx
    }

    /**
     * Generates a fresh RSA-2048 keypair and self-signed X.509 v3 certificate in pure JDK/Kotlin
     * without external crypto providers.
     */
    fun generateIdentity(): Identity {
        val kpg = KeyPairGenerator.getInstance("RSA")
        kpg.initialize(RSA_MODULUS_BITS, SecureRandom())
        val kp = kpg.generateKeyPair()
        val cert = buildSelfSignedX509(kp, "Vibex")
        return Identity(kp, cert)
    }

    /**
     * Encodes an RSA-2048 public key into AOSP's 524-byte `RSAPublicKey` structure:
     * `len (u32 LE) | n0inv (u32 LE) | n (256B LE) | rr (256B LE) | exponent (u32 LE)`.
     */
    fun encodeAdbRsaPublicKey(publicKey: RSAPublicKey): ByteArray {
        val n = publicKey.modulus
        val e = publicKey.publicExponent.toInt()
        val r32 = BigInteger.ONE.shiftLeft(32)
        val n0 = n.mod(r32)
        val n0inv = r32.subtract(n0.modInverse(r32)).mod(r32).toLong().toInt()
        val r = BigInteger.ONE.shiftLeft(RSA_MODULUS_BITS)
        val rr = r.multiply(r).mod(n)

        val buf = ByteBuffer.allocate(ADB_PUBKEY_STRUCT_BYTES).order(ByteOrder.LITTLE_ENDIAN)
        buf.putInt(RSA_MODULUS_WORDS)
        buf.putInt(n0inv)
        buf.put(toFixedLittleEndian(n, RSA_MODULUS_BYTES))
        buf.put(toFixedLittleEndian(rr, RSA_MODULUS_BYTES))
        buf.putInt(e)
        return buf.array()
    }

    private fun toFixedLittleEndian(value: BigInteger, length: Int): ByteArray {
        val bigEndian = value.toByteArray()
        val out = ByteArray(length)
        var dst = 0
        for (src in bigEndian.size - 1 downTo 0) {
            if (dst >= length) break
            out[dst++] = bigEndian[src]
        }
        return out
    }

    // -------------------------------------------------------------------------
    // Minimal DER ASN.1 self-signed X.509 v3 certificate builder
    // -------------------------------------------------------------------------

    private fun buildSelfSignedX509(keyPair: KeyPair, commonName: String): X509Certificate {
        val serialBytes = ByteArray(8)
        SecureRandom().nextBytes(serialBytes)
        serialBytes[0] = (serialBytes[0].toInt() and 0x7F).toByte()
        if (serialBytes.all { it == 0.toByte() }) serialBytes[7] = 1
        val serial = BigInteger(1, serialBytes)

        // sha256WithRSAEncryption OID 1.2.840.113549.1.1.11
        val sha256WithRsaAlgId = derSequence(
            derOid(byteArrayOf(0x2A, 0x86.toByte(), 0x48, 0x86.toByte(), 0xF7.toByte(), 0x0D, 0x01, 0x01, 0x0B)),
            derNull(),
        )

        // CN=<commonName> (OID 2.5.4.3 = 0x55 0x04 0x03)
        val name = derSequence(
            derSet(
                derSequence(
                    derOid(byteArrayOf(0x55, 0x04, 0x03)),
                    derUtf8String(commonName),
                ),
            ),
        )

        val validity = derSequence(
            derUtcTime("200101000000Z"),
            derUtcTime("491231235959Z"),
        )

        val versionV3 = derExplicitTag(0, derInteger(BigInteger.valueOf(2)))
        val tbs = derSequence(
            versionV3,
            derInteger(serial),
            sha256WithRsaAlgId,
            name,
            validity,
            name,
            keyPair.public.encoded,
        )

        val signer = Signature.getInstance("SHA256withRSA")
        signer.initSign(keyPair.private)
        signer.update(tbs)
        val sigBytes = signer.sign()

        val certDer = derSequence(
            tbs,
            sha256WithRsaAlgId,
            derBitString(sigBytes),
        )

        val cf = CertificateFactory.getInstance("X.509")
        val cert = cf.generateCertificate(ByteArrayInputStream(certDer)) as X509Certificate
        cert.verify(keyPair.public)
        return cert
    }

    private fun derTag(tag: Int, content: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        out.write(tag)
        val len = content.size
        when {
            len < 0x80 -> out.write(len)
            len < 0x100 -> {
                out.write(0x81)
                out.write(len)
            }
            len < 0x10000 -> {
                out.write(0x82)
                out.write((len shr 8) and 0xFF)
                out.write(len and 0xFF)
            }
            else -> {
                out.write(0x83)
                out.write((len shr 16) and 0xFF)
                out.write((len shr 8) and 0xFF)
                out.write(len and 0xFF)
            }
        }
        out.write(content)
        return out.toByteArray()
    }

    private fun derSequence(vararg elements: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        for (el in elements) out.write(el)
        return derTag(0x30, out.toByteArray())
    }

    private fun derSet(vararg elements: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        for (el in elements) out.write(el)
        return derTag(0x31, out.toByteArray())
    }

    private fun derExplicitTag(tagNumber: Int, inner: ByteArray): ByteArray =
        derTag(0xA0 or tagNumber, inner)

    private fun derInteger(value: BigInteger): ByteArray =
        derTag(0x02, value.toByteArray())

    private fun derBitString(bytes: ByteArray): ByteArray {
        val content = ByteArray(bytes.size + 1)
        content[0] = 0 // 0 unused bits
        System.arraycopy(bytes, 0, content, 1, bytes.size)
        return derTag(0x03, content)
    }

    private fun derNull(): ByteArray = byteArrayOf(0x05, 0x00)

    private fun derOid(encodedOidBytes: ByteArray): ByteArray =
        derTag(0x06, encodedOidBytes)

    private fun derUtf8String(value: String): ByteArray =
        derTag(0x0C, value.toByteArray(Charsets.UTF_8))

    private fun derUtcTime(value: String): ByteArray =
        derTag(0x17, value.toByteArray(Charsets.US_ASCII))
}
