package ai.vibex.mobile.capsule

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder

class CapsuleBotFrameDecoderTest {

    @Test
    fun decodesVolumetric3DBotFrameWithRibbonsGradientSlicesAndEyes() {
        val bytes = buildSampleVolumetricPacket()
        val frame = CapsuleBotFrameDecoder.decode(bytes) as? DecodedBotFrame.Volumetric
        assertNotNull("valid volumetric v1 packet should decode", frame)
        frame!!

        assertEquals(1, frame.backRibbons.size)
        assertEquals(2.8f, frame.backRibbons[0].strokeWidth, 1e-4f)
        assertEquals(0xCC38BDF8.toInt(), frame.backRibbons[0].startArgb)
        assertEquals(4, frame.backRibbons[0].coords.size)

        assertEquals(2, frame.slices.size)
        val solid = frame.slices[0]
        assertFalse(solid.evenOdd)
        assertNull(solid.gradient)
        assertEquals(0xFF1E293B.toInt(), solid.fillArgb)
        assertEquals(1, solid.loops.size)
        assertEquals(6, solid.loops[0].size)

        val gradient = frame.slices[1]
        assertTrue(gradient.evenOdd)
        assertNotNull(gradient.gradient)
        assertEquals(48f, gradient.gradient!!.centerX, 1e-4f)
        assertEquals(36f, gradient.gradient!!.radius, 1e-4f)
        assertEquals(0xFF60A5FA.toInt(), gradient.gradient!!.innerArgb)

        assertEquals(2, frame.eyes.size)
        val filledEye = frame.eyes[0] as DecodedBotFrame.Eye.Filled
        assertTrue(filledEye.hasCatchlight)
        assertEquals(2.2f, filledEye.catchlightRadius, 1e-4f)
        assertEquals(6, filledEye.coords.size)

        val strokedEye = frame.eyes[1] as DecodedBotFrame.Eye.Stroked
        assertEquals(3.5f, strokedEye.strokeWidth, 1e-4f)
        assertEquals(4, strokedEye.coords.size)

        assertEquals(1, frame.frontRibbons.size)
    }

    @Test
    fun decodesEmojiBotFrame() {
        val emojiUtf8 = "🤖".toByteArray(Charsets.UTF_8)
        val buf = ByteBuffer.allocate(12 + emojiUtf8.size).order(ByteOrder.LITTLE_ENDIAN)
        buf.put(1) // version
        buf.put(1) // kind = emoji
        buf.putInt(0xFF0F172A.toInt())
        buf.putInt(0xFF38BDF8.toInt())
        buf.putShort(emojiUtf8.size.toShort())
        buf.put(emojiUtf8)

        val decoded = CapsuleBotFrameDecoder.decode(buf.array()) as? DecodedBotFrame.Emoji
        assertNotNull(decoded)
        assertEquals(0xFF0F172A.toInt(), decoded!!.bgArgb)
        assertEquals(0xFF38BDF8.toInt(), decoded.borderArgb)
        assertEquals("🤖", decoded.emoji)
    }

    @Test
    fun rejectsMalformedOrUnsupportedVersionPacketsSafely() {
        assertNull(CapsuleBotFrameDecoder.decode(null))
        assertNull(CapsuleBotFrameDecoder.decode(ByteArray(0)))
        assertNull(CapsuleBotFrameDecoder.decode(byteArrayOf(99, 0)))
        assertNull(CapsuleBotFrameDecoder.decode(byteArrayOf(1, 7)))
        // Truncated volumetric packet
        assertNull(CapsuleBotFrameDecoder.decode(byteArrayOf(1, 0, 1, 0)))
    }

    @Test
    fun mapsCapsuleStatesToBotExpressionsAndTracksBotIdentity() {
        val bot = CapsuleStatus.BotIdentity(
            botId = "bot_nova",
            botName = "Nova",
            expression = "paused",
            avatarRevision = 4L,
        )
        assertEquals("working", CapsuleStatus.effectiveBotExpression(CapsuleStatus.State.RUNNING, bot))
        assertEquals("needs_you", CapsuleStatus.effectiveBotExpression(CapsuleStatus.State.APPROVAL_NEEDED, bot))
        assertEquals("needs_you", CapsuleStatus.effectiveBotExpression(CapsuleStatus.State.QUESTION_NEEDED, bot))
        assertEquals("needs_you", CapsuleStatus.effectiveBotExpression(CapsuleStatus.State.FAILED, bot))
        assertEquals("celebration", CapsuleStatus.effectiveBotExpression(CapsuleStatus.State.COMPLETED, bot))
        assertEquals("paused", CapsuleStatus.effectiveBotExpression(CapsuleStatus.State.IDLE, bot))
        assertEquals("idle", CapsuleStatus.effectiveBotExpression(CapsuleStatus.State.IDLE, bot.copy(expression = "")))

        CapsuleStatus.updateBot("bot_nova", "Nova", "working", 4L)
        val runningSnap = CapsuleStatus.update("running", "Daily digest", "s_bot_1")
        assertEquals("bot_nova", runningSnap.bot?.botId)
        assertEquals("Nova", runningSnap.bot?.botName)

        // Clearing session_id (e.g. disconnect) clears Bot identity cleanly.
        val disconnectedSnap = CapsuleStatus.update("idle", "", "")
        assertNull(disconnectedSnap.bot)
    }

    private fun buildSampleVolumetricPacket(): ByteArray {
        val out = ByteArrayOutputStream()
        fun putU8(v: Int) = out.write(v and 0xFF)
        fun putU16(v: Int) {
            out.write(v and 0xFF)
            out.write((v ushr 8) and 0xFF)
        }
        fun putI32(v: Int) {
            val b = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(v).array()
            out.write(b)
        }
        fun putF32(v: Float) {
            val b = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putFloat(v).array()
            out.write(b)
        }

        // Header
        putU8(1)
        putU8(0)

        // Back ribbons (1)
        putU16(1)
        putF32(2.8f)
        putI32(0xCC38BDF8.toInt())
        putI32(0xCC818CF8.toInt())
        putU16(2)
        putF32(10f); putF32(20f)
        putF32(80f); putF32(30f)

        // Slices (2: solid NonZero + radial-gradient EvenOdd)
        putU16(2)
        // Slice 0
        putU8(0)
        putI32(0xFF1E293B.toInt())
        putU16(1)
        putU16(3)
        putF32(20f); putF32(20f)
        putF32(80f); putF32(20f)
        putF32(50f); putF32(80f)
        // Slice 1
        putU8(3) // evenOdd | hasGrad
        putI32(0xFF3B82F6.toInt())
        putF32(48f); putF32(44f); putF32(36f)
        putI32(0xFF60A5FA.toInt()); putI32(0xFF2563EB.toInt()); putI32(0xFF1E3A8A.toInt())
        putU16(1)
        putU16(3)
        putF32(30f); putF32(30f)
        putF32(70f); putF32(30f)
        putF32(50f); putF32(70f)

        // Eyes (2: filled w/ catchlight + stroked)
        putU16(2)
        putU8(0)
        putI32(0xFFFFFFFF.toInt())
        putU8(1)
        putF32(41f); putF32(45f); putF32(2.2f); putI32(0xCCFFFFFF.toInt())
        putU16(3)
        putF32(38f); putF32(44f)
        putF32(44f); putF32(44f)
        putF32(41f); putF32(50f)

        putU8(1)
        putF32(3.5f)
        putI32(0xFFFFFFFF.toInt())
        putU16(2)
        putF32(55f); putF32(48f)
        putF32(63f); putF32(48f)

        // Front ribbons (1)
        putU16(1)
        putF32(3.0f)
        putI32(0xEE38BDF8.toInt())
        putI32(0xEE22C55E.toInt())
        putU16(2)
        putF32(15f); putF32(65f)
        putF32(85f); putF32(55f)

        return out.toByteArray()
    }
}
