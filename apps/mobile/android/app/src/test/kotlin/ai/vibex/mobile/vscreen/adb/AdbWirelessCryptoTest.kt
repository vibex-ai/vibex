package ai.vibex.mobile.vscreen.adb

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.math.BigInteger
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.interfaces.RSAPublicKey
import java.util.Base64

class AdbWirelessCryptoTest {

    private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }

    @Test
    fun spake25519GeneratorPointsMatchBoringSslVectors() {
        val mHex = Spake25519.encodePoint(Spake25519.POINT_M).toHex()
        val nHex = Spake25519.encodePoint(Spake25519.POINT_N).toHex()
        assertEquals(
            "5ada7e4bf6ddd9adb6626d32131c6b5c51a1e347a3478f53cfcf441b88eed12e",
            mHex,
        )
        assertEquals(
            "10e3df0ae37d8e7a99b5fe74b44672103dbddcbd06af680d71329a11693bc778",
            nHex,
        )

        val decodedM = Spake25519.decodePoint(Spake25519.encodePoint(Spake25519.POINT_M))
        val decodedN = Spake25519.decodePoint(Spake25519.encodePoint(Spake25519.POINT_N))
        assertNotNull(decodedM)
        assertNotNull(decodedN)
        assertEquals(mHex, Spake25519.encodePoint(decodedM!!).toHex())
        assertEquals(nHex, Spake25519.encodePoint(decodedN!!).toHex())
    }

    @Test
    fun spake25519AliceBobExchangeAndAesGcmRoundTrip() {
        val clientName = "adb pair client\u0000".toByteArray(Charsets.US_ASCII)
        val serverName = "adb pair server\u0000".toByteArray(Charsets.US_ASCII)
        val password = ("123456".toByteArray(Charsets.UTF_8)) + ByteArray(64) { it.toByte() }

        val alice = Spake25519(Spake25519.Role.ALICE, clientName, serverName)
        val bob = Spake25519(Spake25519.Role.BOB, serverName, clientName)

        val aliceMsg = alice.generateMessage(password)
        val bobMsg = bob.generateMessage(password)
        assertEquals(32, aliceMsg.size)
        assertEquals(32, bobMsg.size)

        val aliceKey = alice.processMessage(bobMsg)
        val bobKey = bob.processMessage(aliceMsg)
        assertEquals(64, aliceKey.size)
        assertArrayEquals(aliceKey, bobKey)

        val aliceCipher = AdbPairingCipher(aliceKey)
        val bobCipher = AdbPairingCipher(bobKey)

        val peerInfo = ByteArray(8192) { idx -> (idx % 251).toByte() }
        val sealed1 = aliceCipher.encrypt(peerInfo)
        assertEquals(8192 + 16, sealed1.size)
        val opened1 = bobCipher.decrypt(sealed1)
        assertArrayEquals(peerInfo, opened1)

        val sealed2 = bobCipher.encrypt("device-guid-test".toByteArray(Charsets.UTF_8))
        val opened2 = aliceCipher.decrypt(sealed2)
        assertEquals("device-guid-test", String(opened2, Charsets.UTF_8))
    }

    @Test
    fun spake25519MismatchedPasswordFailsAuth() {
        val clientName = "adb pair client\u0000".toByteArray(Charsets.US_ASCII)
        val serverName = "adb pair server\u0000".toByteArray(Charsets.US_ASCII)

        val alice = Spake25519(Spake25519.Role.ALICE, clientName, serverName)
        val bob = Spake25519(Spake25519.Role.BOB, serverName, clientName)

        val aliceMsg = alice.generateMessage("111111".toByteArray())
        val bobMsg = bob.generateMessage("222222".toByteArray())

        val aliceKey = alice.processMessage(bobMsg)
        val bobKey = bob.processMessage(aliceMsg)
        assertFalse(aliceKey.contentEquals(bobKey))

        val aliceCipher = AdbPairingCipher(aliceKey)
        val bobCipher = AdbPairingCipher(bobKey)
        val sealed = aliceCipher.encrypt("secret".toByteArray())
        var failed = false
        try {
            bobCipher.decrypt(sealed)
        } catch (_: Throwable) {
            failed = true
        }
        assertTrue(failed)
    }

    @Test
    fun adbKeyStoreGeneratesValidX509AndRsaPubKeyStruct() {
        val identity = AdbKeyStore.generateIdentity()
        identity.certificate.verify(identity.keyPair.public)
        assertEquals(3, identity.certificate.version)

        val rsaPub = identity.keyPair.public as RSAPublicKey
        val raw = AdbKeyStore.encodeAdbRsaPublicKey(rsaPub)
        assertEquals(524, raw.size)

        val buf = ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals(64, buf.int)
        val n0invUnsigned = buf.int.toLong() and 0xFFFFFFFFL
        val r32 = BigInteger.ONE.shiftLeft(32)
        val n0 = rsaPub.modulus.mod(r32)
        val check = n0.multiply(BigInteger.valueOf(n0invUnsigned)).add(BigInteger.ONE).mod(r32)
        assertEquals(BigInteger.ZERO, check)

        val adbPubStr = identity.toAdbPublicKeyString()
        assertTrue(adbPubStr.endsWith(" vibex@android\u0000"))
        val b64 = adbPubStr.substringBefore(' ')
        assertArrayEquals(raw, Base64.getDecoder().decode(b64))
    }

    @Test
    fun parsePairingInputAcceptsCodeAndOptionalPort() {
        assertEquals(null to "482910", WirelessAdbCoordinator.parsePairingInput("482910"))
        assertEquals(null to "482910", WirelessAdbCoordinator.parsePairingInput(" 482 910 "))
        assertEquals(33553 to "482910", WirelessAdbCoordinator.parsePairingInput("33553:482910"))
        assertEquals(33553 to "482910", WirelessAdbCoordinator.parsePairingInput("33553 482910"))
        assertEquals(null, WirelessAdbCoordinator.parsePairingInput("12345"))
        assertEquals(null, WirelessAdbCoordinator.parsePairingInput("99999:482910"))
    }
}
