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

    @Test
    fun adbAuthTokenSignatureMatchesAospRsaDigestInfoFormat() {
        val identity = AdbKeyStore.generateIdentity()
        val token = ByteArray(20) { idx -> (idx * 13 + 7).toByte() }
        val signature = AdbKeyStore.signAdbAuthToken(identity, token)
        assertEquals(256, signature.size)

        val verifier = javax.crypto.Cipher.getInstance("RSA/ECB/PKCS1Padding")
        verifier.init(javax.crypto.Cipher.DECRYPT_MODE, identity.keyPair.public)
        val decrypted = verifier.doFinal(signature)

        val expected = AdbKeyStore.SHA1_DIGEST_INFO_PREFIX + token
        assertArrayEquals(expected, decrypted)
    }

    @Test
    fun localTcpClientAuthenticatesViaSignatureAndExecutesShellAndTcpIp() {
        val identity = AdbKeyStore.generateIdentity()
        val token = ByteArray(20) { idx -> (idx + 1).toByte() }
        val expectedSig = AdbKeyStore.signAdbAuthToken(identity, token)

        val server = java.net.ServerSocket(0, 2, java.net.InetAddress.getByName("127.0.0.1"))
        val port = server.localPort
        val serverThread = Thread {
            server.use { srv ->
                srv.accept().use { sock ->
                    val input = java.io.DataInputStream(sock.inputStream)
                    val output = java.io.DataOutputStream(sock.outputStream)

                    val cnxn = readFrame(input)
                    assertEquals(AdbTlsClient.A_CNXN, cnxn.first)

                    AdbTlsClient.writeMessage(output, AdbTlsClient.A_AUTH, AdbTlsClient.ADB_AUTH_TOKEN, 0, token)
                    val authSig = readFrame(input)
                    assertEquals(AdbTlsClient.A_AUTH, authSig.first)
                    assertEquals(AdbTlsClient.ADB_AUTH_SIGNATURE, authSig.second)
                    assertArrayEquals(expectedSig, authSig.fourth)

                    AdbTlsClient.writeMessage(
                        output,
                        AdbTlsClient.A_CNXN,
                        0x01000001,
                        1024 * 1024,
                        "device::ro.product.model=Test\u0000".toByteArray(Charsets.UTF_8),
                    )

                    // 1. Shell command
                    val shellOpen = readFrame(input)
                    assertEquals(AdbTlsClient.A_OPEN, shellOpen.first)
                    val clientStream1 = shellOpen.second
                    assertEquals("shell:echo ok\u0000", String(shellOpen.fourth, Charsets.UTF_8))
                    AdbTlsClient.writeMessage(output, AdbTlsClient.A_OKAY, 10, clientStream1, ByteArray(0))
                    AdbTlsClient.writeMessage(
                        output,
                        AdbTlsClient.A_WRTE,
                        10,
                        clientStream1,
                        "ok\n".toByteArray(Charsets.UTF_8),
                    )
                    assertEquals(AdbTlsClient.A_OKAY, readFrame(input).first)
                    AdbTlsClient.writeMessage(output, AdbTlsClient.A_CLSE, 10, clientStream1, ByteArray(0))
                    assertEquals(AdbTlsClient.A_CLSE, readFrame(input).first)

                    // 2. tcpip:5555 command followed by immediate adbd restart EOF
                    val tcpipOpen = readFrame(input)
                    assertEquals(AdbTlsClient.A_OPEN, tcpipOpen.first)
                    val clientStream2 = tcpipOpen.second
                    assertEquals("tcpip:5555\u0000", String(tcpipOpen.fourth, Charsets.UTF_8))
                    AdbTlsClient.writeMessage(output, AdbTlsClient.A_OKAY, 11, clientStream2, ByteArray(0))
                    AdbTlsClient.writeMessage(
                        output,
                        AdbTlsClient.A_WRTE,
                        11,
                        clientStream2,
                        "restarting in TCP mode port: 5555\n".toByteArray(Charsets.UTF_8),
                    )
                    assertEquals(AdbTlsClient.A_OKAY, readFrame(input).first)
                    // Close without CLSE to mimic adbd restarting itself.
                }
            }
        }
        serverThread.start()

        AdbTlsClient.connectLocalTcpWithIdentity(
            identity = identity,
            host = "127.0.0.1",
            port = port,
            allowPrompt = false,
        ).use { client ->
            assertEquals("device::ro.product.model=Test", client.banner)
            assertEquals("ok\n", client.execShell("echo ok"))
            assertEquals("restarting in TCP mode port: 5555\n", client.enableTcpIp(5555))
        }
        serverThread.join(3_000)
        assertFalse(serverThread.isAlive)
    }

    @Test
    fun localTcpClientRejectsSilentlyWhenUntrustedAndPromptsWhenAllowed() {
        val identity = AdbKeyStore.generateIdentity()
        val token1 = ByteArray(20) { 0x11 }
        val token2 = ByteArray(20) { 0x22 }

        // Case 1: allowPrompt = false must abort without sending RSAPUBLICKEY.
        run {
            val server = java.net.ServerSocket(0, 2, java.net.InetAddress.getByName("127.0.0.1"))
            val port = server.localPort
            val pubKeyReceived = java.util.concurrent.atomic.AtomicBoolean(false)
            val t = Thread {
                server.use { srv ->
                    srv.accept().use { sock ->
                        val input = java.io.DataInputStream(sock.inputStream)
                        val output = java.io.DataOutputStream(sock.outputStream)
                        readFrame(input) // CNXN
                        AdbTlsClient.writeMessage(output, AdbTlsClient.A_AUTH, AdbTlsClient.ADB_AUTH_TOKEN, 0, token1)
                        val sig = readFrame(input)
                        assertEquals(AdbTlsClient.ADB_AUTH_SIGNATURE, sig.second)
                        // Reject signature with a second token challenge.
                        AdbTlsClient.writeMessage(output, AdbTlsClient.A_AUTH, AdbTlsClient.ADB_AUTH_TOKEN, 0, token2)
                        try {
                            val next = readFrame(input)
                            if (next.first == AdbTlsClient.A_AUTH && next.second == AdbTlsClient.ADB_AUTH_RSAPUBLICKEY) {
                                pubKeyReceived.set(true)
                            }
                        } catch (_: Throwable) {
                            // Expected EOF as client closes cleanly.
                        }
                    }
                }
            }
            t.start()

            var authRequiredThrown = false
            try {
                AdbTlsClient.connectLocalTcpWithIdentity(
                    identity = identity,
                    host = "127.0.0.1",
                    port = port,
                    allowPrompt = false,
                ).close()
            } catch (_: AdbAuthRequiredException) {
                authRequiredThrown = true
            }
            t.join(3_000)
            assertTrue(authRequiredThrown)
            assertFalse(pubKeyReceived.get())
        }

        // Case 2: allowPrompt = true sends RSAPUBLICKEY, invokes callback, and succeeds on CNXN.
        run {
            val server = java.net.ServerSocket(0, 2, java.net.InetAddress.getByName("127.0.0.1"))
            val port = server.localPort
            val t = Thread {
                server.use { srv ->
                    srv.accept().use { sock ->
                        val input = java.io.DataInputStream(sock.inputStream)
                        val output = java.io.DataOutputStream(sock.outputStream)
                        readFrame(input) // CNXN
                        AdbTlsClient.writeMessage(output, AdbTlsClient.A_AUTH, AdbTlsClient.ADB_AUTH_TOKEN, 0, token1)
                        readFrame(input) // AUTH SIGNATURE
                        AdbTlsClient.writeMessage(output, AdbTlsClient.A_AUTH, AdbTlsClient.ADB_AUTH_TOKEN, 0, token2)
                        val pub = readFrame(input)
                        assertEquals(AdbTlsClient.A_AUTH, pub.first)
                        assertEquals(AdbTlsClient.ADB_AUTH_RSAPUBLICKEY, pub.second)
                        assertEquals(identity.toAdbPublicKeyString(), String(pub.fourth, Charsets.US_ASCII))
                        AdbTlsClient.writeMessage(
                            output,
                            AdbTlsClient.A_CNXN,
                            0x01000001,
                            1024 * 1024,
                            "device::approved\u0000".toByteArray(Charsets.UTF_8),
                        )
                    }
                }
            }
            t.start()

            val approvalNotified = java.util.concurrent.atomic.AtomicBoolean(false)
            AdbTlsClient.connectLocalTcpWithIdentity(
                identity = identity,
                host = "127.0.0.1",
                port = port,
                allowPrompt = true,
                onAwaitingUserApproval = { approvalNotified.set(true) },
            ).use { client ->
                assertEquals("device::approved", client.banner)
            }
            t.join(3_000)
            assertTrue(approvalNotified.get())
        }
    }

    private data class RawFrame(
        val first: Int,
        val second: Int,
        val third: Int,
        val fourth: ByteArray,
    )

    private fun readFrame(input: java.io.DataInputStream): RawFrame {
        val hdr = ByteArray(24)
        input.readFully(hdr)
        val buf = ByteBuffer.wrap(hdr).order(ByteOrder.LITTLE_ENDIAN)
        val cmd = buf.int
        val arg0 = buf.int
        val arg1 = buf.int
        val len = buf.int
        buf.int // crc
        val magic = buf.int
        assertEquals(cmd.inv(), magic)
        val data = ByteArray(len)
        if (len > 0) input.readFully(data)
        return RawFrame(cmd, arg0, arg1, data)
    }
}
