package ai.vibex.mobile.vscreen.adb

import java.math.BigInteger
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * Pure-Kotlin implementation of the Ed25519 SPAKE2 key exchange and HKDF-SHA256 +
 * AES-128-GCM pairing cipher compatible with Android's wireless debugging `adbd`
 * (`pairing_auth` / BoringSSL `SPAKE2` over Curve25519).
 */
class Spake25519(
    private val role: Role,
    private val myName: ByteArray,
    private val theirName: ByteArray,
) {
    enum class Role { ALICE, BOB }

    private var state = State.INIT
    private var privateKey: BigInteger = BigInteger.ZERO
    private var passwordScalar: BigInteger = BigInteger.ZERO
    private var passwordHash: ByteArray = ByteArray(0)
    private var myMsg: ByteArray = ByteArray(0)

    private enum class State { INIT, MSG_GENERATED, KEY_GENERATED }

    fun generateMessage(password: ByteArray): ByteArray {
        check(state == State.INIT) { "SPAKE2 message already generated" }

        // private_key = (rand512 mod L) * 8 (clears cofactor on peer point)
        val rand64 = ByteArray(64)
        SecureRandom().nextBytes(rand64)
        val privReduced = fromLittleEndian(rand64).mod(L)
        privateKey = privReduced.shiftLeft(3)

        // P = private_key * B
        val pPoint = scalarMult(BASE_B, privateKey)

        // password_hash = SHA-512(password)
        passwordHash = sha512(password)
        // password_scalar = (password_hash mod L), then add multiples of L so bottom 3 bits are 0
        var w = fromLittleEndian(passwordHash).mod(L)
        if (w.testBit(0)) w = w.add(L)
        if (w.testBit(1)) w = w.add(L.shiftLeft(1))
        if (w.testBit(2)) w = w.add(L.shiftLeft(2))
        require(w.and(BigInteger.valueOf(7)) == BigInteger.ZERO)
        passwordScalar = w

        val maskBase = if (role == Role.ALICE) POINT_M else POINT_N
        val mask = scalarMult(maskBase, passwordScalar)
        val pStar = add(pPoint, mask)
        myMsg = encodePoint(pStar)
        state = State.MSG_GENERATED
        return myMsg.copyOf()
    }

    fun processMessage(theirMsg: ByteArray): ByteArray {
        check(state == State.MSG_GENERATED) { "SPAKE2 generateMessage must run first" }
        require(theirMsg.size == 32) { "Expected 32-byte SPAKE2 peer message, got ${theirMsg.size}" }

        val qStar = decodePoint(theirMsg)
            ?: throw IllegalArgumentException("Invalid Ed25519 point received in SPAKE2 message")

        val peerMaskBase = if (role == Role.ALICE) POINT_N else POINT_M
        val peerMask = scalarMult(peerMaskBase, passwordScalar)
        val qExt = add(qStar, negate(peerMask))
        val dhShared = scalarMult(qExt, privateKey)
        val dhSharedEncoded = encodePoint(dhShared)

        val md = MessageDigest.getInstance("SHA-512")
        if (role == Role.ALICE) {
            updateWithLengthPrefix(md, myName)
            updateWithLengthPrefix(md, theirName)
            updateWithLengthPrefix(md, myMsg)
            updateWithLengthPrefix(md, theirMsg)
        } else {
            updateWithLengthPrefix(md, theirName)
            updateWithLengthPrefix(md, myName)
            updateWithLengthPrefix(md, theirMsg)
            updateWithLengthPrefix(md, myMsg)
        }
        updateWithLengthPrefix(md, dhSharedEncoded)
        updateWithLengthPrefix(md, passwordHash)

        state = State.KEY_GENERATED
        return md.digest() // 64 bytes (SPAKE2_MAX_KEY_SIZE)
    }

    companion object {
        // Ed25519 prime field p = 2^255 - 19
        internal val P: BigInteger = BigInteger.ONE.shiftLeft(255).subtract(BigInteger.valueOf(19))

        // Ed25519 prime subgroup order L = 2^252 + 27742317777372353535851937790883648493
        internal val L: BigInteger = BigInteger.ONE.shiftLeft(252)
            .add(BigInteger("27742317777372353535851937790883648493"))

        // Twisted Edwards parameter d = -121665 / 121666 mod p
        internal val D: BigInteger = BigInteger.valueOf(-121665)
            .multiply(BigInteger.valueOf(121666).modInverse(P))
            .mod(P)

        private val TWO_D: BigInteger = D.shiftLeft(1).mod(P)

        // sqrt(-1) mod p = 2^((p - 1) / 4) mod p
        private val SQRT_M1: BigInteger = BigInteger.valueOf(2)
            .modPow(P.subtract(BigInteger.ONE).shiftRight(2), P)

        // (p + 3) / 8
        private val P_PLUS_3_DIV_8: BigInteger = P.add(BigInteger.valueOf(3)).shiftRight(3)

        internal data class ExtPoint(
            val x: BigInteger,
            val y: BigInteger,
            val z: BigInteger,
            val t: BigInteger,
        )

        private val IDENTITY = ExtPoint(BigInteger.ZERO, BigInteger.ONE, BigInteger.ONE, BigInteger.ZERO)

        // Standard Ed25519 base point B
        internal val BASE_B: ExtPoint = run {
            val by = BigInteger.valueOf(4).multiply(BigInteger.valueOf(5).modInverse(P)).mod(P)
            val bx = BigInteger("15112221349535400772501151409588531511454012693041857206046113283949847762202")
            fromAffine(bx, by)
        }

        // BoringSSL SPAKE25519 generator points M and N
        internal val POINT_M: ExtPoint = fromAffine(
            BigInteger("31406539342727633121250288103050113562375374900226415211311216773867585644232"),
            BigInteger("21177308356423958466833845032658859666296341766942662650232962324899758529114"),
        )

        internal val POINT_N: ExtPoint = fromAffine(
            BigInteger("49918732221787544735331783592030787422991506689877079631459872391322455579424"),
            BigInteger("54629554431565467720832445949441049581317094546788069926228343916274969994000"),
        )

        internal fun fromAffine(x: BigInteger, y: BigInteger): ExtPoint {
            val xm = x.mod(P)
            val ym = y.mod(P)
            return ExtPoint(xm, ym, BigInteger.ONE, xm.multiply(ym).mod(P))
        }

        internal fun negate(pt: ExtPoint): ExtPoint =
            ExtPoint(
                if (pt.x.signum() == 0) BigInteger.ZERO else P.subtract(pt.x),
                pt.y,
                pt.z,
                if (pt.t.signum() == 0) BigInteger.ZERO else P.subtract(pt.t),
            )

        // Complete unified extended-coordinate addition for twisted Edwards curve a = -1.
        internal fun add(p1: ExtPoint, p2: ExtPoint): ExtPoint {
            val a = p1.y.subtract(p1.x).multiply(p2.y.subtract(p2.x)).mod(P)
            val b = p1.y.add(p1.x).multiply(p2.y.add(p2.x)).mod(P)
            val c = p1.t.multiply(TWO_D).mod(P).multiply(p2.t).mod(P)
            val d = p1.z.shiftLeft(1).multiply(p2.z).mod(P)
            val e = b.subtract(a).mod(P)
            val f = d.subtract(c).mod(P)
            val g = d.add(c).mod(P)
            val h = b.add(a).mod(P)
            return ExtPoint(
                x = e.multiply(f).mod(P),
                y = g.multiply(h).mod(P),
                z = f.multiply(g).mod(P),
                t = e.multiply(h).mod(P),
            )
        }

        internal fun scalarMult(point: ExtPoint, scalar: BigInteger): ExtPoint {
            var acc = IDENTITY
            var addend = point
            var k = scalar
            while (k.signum() > 0) {
                if (k.testBit(0)) {
                    acc = add(acc, addend)
                }
                addend = add(addend, addend)
                k = k.shiftRight(1)
            }
            return acc
        }

        internal fun encodePoint(pt: ExtPoint): ByteArray {
            val zInv = pt.z.modInverse(P)
            val x = pt.x.multiply(zInv).mod(P)
            val y = pt.y.multiply(zInv).mod(P)
            val out = toLittleEndian32(y)
            if (x.testBit(0)) {
                out[31] = (out[31].toInt() or 0x80).toByte()
            }
            return out
        }

        internal fun decodePoint(encoded: ByteArray): ExtPoint? {
            if (encoded.size != 32) return null
            val signBit = (encoded[31].toInt() ushr 7) and 1
            val yBytes = encoded.copyOf()
            yBytes[31] = (yBytes[31].toInt() and 0x7F).toByte()
            val y = fromLittleEndian(yBytes)
            if (y >= P) return null

            val y2 = y.multiply(y).mod(P)
            val u = y2.subtract(BigInteger.ONE).mod(P)
            val v = D.multiply(y2).add(BigInteger.ONE).mod(P)
            val x2 = u.multiply(v.modInverse(P)).mod(P)

            var x = x2.modPow(P_PLUS_3_DIV_8, P)
            if (x.multiply(x).mod(P) != x2) {
                x = x.multiply(SQRT_M1).mod(P)
                if (x.multiply(x).mod(P) != x2) {
                    return null
                }
            }
            if (x.signum() == 0 && signBit == 1) {
                return null
            }
            if (x.testBit(0) != (signBit == 1)) {
                x = P.subtract(x).mod(P)
            }
            // Verify -x^2 + y^2 == 1 + d*x^2*y^2 (mod p)
            val lhs = y2.subtract(x.multiply(x)).mod(P)
            val rhs = BigInteger.ONE.add(D.multiply(x.multiply(x).mod(P)).mod(P).multiply(y2)).mod(P)
            if (lhs != rhs) return null
            return fromAffine(x, y)
        }

        private fun fromLittleEndian(bytes: ByteArray): BigInteger {
            val be = ByteArray(bytes.size)
            for (i in bytes.indices) {
                be[bytes.size - 1 - i] = bytes[i]
            }
            return BigInteger(1, be)
        }

        private fun toLittleEndian32(value: BigInteger): ByteArray {
            val be = value.toByteArray()
            val out = ByteArray(32)
            var dst = 0
            for (src in be.size - 1 downTo 0) {
                if (dst >= 32) break
                out[dst++] = be[src]
            }
            return out
        }

        private fun sha512(data: ByteArray): ByteArray =
            MessageDigest.getInstance("SHA-512").digest(data)

        private fun updateWithLengthPrefix(md: MessageDigest, data: ByteArray) {
            val lenLe = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN)
                .putLong(data.size.toLong())
                .array()
            md.update(lenLe)
            md.update(data)
        }
    }
}

/**
 * AOSP `pairing_auth` AES-128-GCM symmetric cipher derived from SPAKE2 keying material via
 * HKDF-SHA256 (`salt = ""`, `info = "adb pairing_auth aes-128-gcm key"`, 16-byte key) with
 * separate 64-bit little-endian monotonic sequence counters padded to 12-byte GCM nonces.
 */
class AdbPairingCipher(keyMaterial: ByteArray) {
    private val keySpec: SecretKeySpec
    private var encSequence: Long = 0L
    private var decSequence: Long = 0L

    init {
        val info = "adb pairing_auth aes-128-gcm key".toByteArray(Charsets.US_ASCII)
        val keyBytes = hkdfSha256(ikm = keyMaterial, salt = ByteArray(0), info = info, length = 16)
        keySpec = SecretKeySpec(keyBytes, "AES")
    }

    fun encrypt(plaintext: ByteArray): ByteArray {
        val nonce = buildNonce(encSequence)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, keySpec, GCMParameterSpec(128, nonce))
        val out = cipher.doFinal(plaintext)
        encSequence += 1L
        return out
    }

    fun decrypt(ciphertext: ByteArray): ByteArray {
        val nonce = buildNonce(decSequence)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, keySpec, GCMParameterSpec(128, nonce))
        val out = cipher.doFinal(ciphertext)
        decSequence += 1L
        return out
    }

    companion object {
        private fun buildNonce(seq: Long): ByteArray {
            val buf = ByteBuffer.allocate(12).order(ByteOrder.LITTLE_ENDIAN)
            buf.putLong(seq)
            buf.putInt(0)
            return buf.array()
        }

        internal fun hkdfSha256(ikm: ByteArray, salt: ByteArray, info: ByteArray, length: Int): ByteArray {
            val actualSalt = if (salt.isEmpty()) ByteArray(32) else salt
            val prk = hmacSha256(actualSalt, ikm)
            val result = ByteArray(length)
            var t = ByteArray(0)
            var offset = 0
            var counter = 1
            while (offset < length) {
                val input = ByteArray(t.size + info.size + 1)
                System.arraycopy(t, 0, input, 0, t.size)
                System.arraycopy(info, 0, input, t.size, info.size)
                input[t.size + info.size] = counter.toByte()
                t = hmacSha256(prk, input)
                val copyLen = minOf(t.size, length - offset)
                System.arraycopy(t, 0, result, offset, copyLen)
                offset += copyLen
                counter += 1
            }
            return result
        }

        private fun hmacSha256(key: ByteArray, data: ByteArray): ByteArray {
            val mac = Mac.getInstance("HmacSHA256")
            mac.init(SecretKeySpec(key, "HmacSHA256"))
            return mac.doFinal(data)
        }
    }
}
