package org.licash.wallet

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class TapTest {
    private val code = "licash:abc?amount=500"
    private val session = TapSession(ByteArray(8) { it.toByte() }, ByteArray(32) { (it + 1).toByte() })
    private val payment = """{"hub":"https://hub.example","signed":"ab","notes":["cd"],"unlock":"ef"}"""

    @Test
    fun the_offer_read_is_the_code_and_session_presented() {
        val offer = tapOffer(code, session)
        val read = tapped(offer)!!
        assertEquals(code, read.code)
        assertArrayEquals(session.sid, read.session!!.sid)
        assertArrayEquals(session.secret, read.session!!.secret)
        assertEquals(session.service, read.session!!.service)
        // No Bluetooth offered: the code alone, paid as scanned.
        assertEquals(Tapped(code, null), tapped(tapOffer(code, null)))
    }

    @Test
    fun an_offer_is_read_strictly_its_unknown_lines_passed_over() {
        assertNull(tapped(""))
        assertNull(tapped("not a code\nble1:00"))
        // A later version's lines, unknown: passed over.
        val later = tapOffer(code, session) + "\nble2:whatever"
        assertArrayEquals(session.secret, tapped(later)!!.session!!.secret)
        // A session not as written: none, the code paid all the same.
        assertNull(tapped("$code\nble1:00ff")!!.session)
        assertNull(tapped("$code\nble1:" + "zz".repeat(40))!!.session)
    }

    @Test
    fun each_session_is_its_own_service() {
        val a = TapSession.fresh()
        val b = TapSession.fresh()
        assertNotEquals(a.service, b.service)
        assertTrue(a.service.toString().startsWith("6c696361-7368-3031-"))
    }

    @Test
    fun a_payment_sealed_opens_with_its_session_only() {
        val blob = tapSeal(session, payment)
        assertEquals(payment, tapOpen(session, blob))
        assertFalse(String(blob).contains("hub.example"))
        assertNull(tapOpen(TapSession.fresh(), blob))
        // Its session named in what it seals: another's sid, the same secret, fails.
        val other = TapSession(ByteArray(8) { 9 }, session.secret)
        assertNull(tapOpen(other, blob))
        val tampered = blob.copyOf().also { it[20] = (it[20] + 1).toByte() }
        assertNull(tapOpen(session, tampered))
        assertNull(tapOpen(session, ByteArray(5)))
    }

    @Test
    fun the_payees_answer_is_proved_for_the_payment_it_answers() {
        val blob = tapSeal(session, payment)
        val ack = tapAck(session, TapStatus.TAKEN, blob)
        assertEquals(17, ack.size)
        assertEquals(TapStatus.TAKEN, tapAcked(session, ack, blob))
        // Forged by one without the secret, changed, or for another payment: not proved.
        assertNull(tapAcked(session, tapAck(TapSession.fresh(), TapStatus.TAKEN, blob), blob))
        assertNull(tapAcked(session, ack.copyOf().also { it[0] = TapStatus.ALREADY.toByte() }, blob))
        assertNull(tapAcked(session, ack, tapSeal(session, payment)))
        assertNull(tapAcked(session, ack.copyOf(16), blob))
        assertTrue(TapStatus.delivered(TapStatus.ALREADY))
        assertFalse(TapStatus.delivered(TapStatus.FAILED))
        assertFalse(TapStatus.delivered(null))
    }

    @Test
    fun frames_put_together_give_the_blob_and_no_more() {
        val blob = ByteArray(1000) { it.toByte() }
        for (size in listOf(20, 182, 514, 2000)) {
            val assembly = TapAssembly()
            val frames = tapFrames(blob, size)
            assertTrue(frames.all { it.size <= size })
            val whole = frames.map { assembly.add(it) }
            assertTrue(whole.dropLast(1).all { it == null })
            assertArrayEquals(blob, whole.last())
        }
        // Too large said, no length first, or more than said: refused.
        assertThrows(IllegalArgumentException::class.java) { TapAssembly().add(byteArrayOf(0, 1, 0, 1)) }
        assertThrows(IllegalArgumentException::class.java) { TapAssembly().add(byteArrayOf(1, 2, 3)) }
        val short = TapAssembly().apply { add(byteArrayOf(0, 0, 0, 2)) }
        assertThrows(IllegalArgumentException::class.java) { short.add(byteArrayOf(1, 2, 3)) }
        assertThrows(IllegalArgumentException::class.java) { short.add(ByteArray(0)) }
        // The most allowed, a byte a frame: each copied once into its place.
        val most = ByteArray(TAP_MOST) { (it * 7).toByte() }
        val bytewise = TapAssembly()
        val last = tapFrames(most, 4).let { listOf(it[0]) + most.map { b -> byteArrayOf(b) } }
            .map { bytewise.add(it) }.last()
        assertArrayEquals(most, last)
    }

    @Test
    fun the_payer_reads_what_the_payees_phone_presents_over_nfc() {
        val offer = tapOffer(code, session) + "\n" + "x".repeat(600)
        val read = tapRead { tapAnswer(it, offer.toByteArray()) }
        assertEquals(offer, read)
        // No session on the payee's phone: nothing presented.
        assertNull(tapRead { tapAnswer(it, null) })
        // Another application asked for: not this one.
        val other = byteArrayOf(0x00, 0xA4.toByte(), 0x04, 0x00, 0x02, 0x01, 0x02)
        assertArrayEquals(byteArrayOf(0x6A, 0x82.toByte()), tapAnswer(other, offer.toByteArray()))
        assertArrayEquals(byteArrayOf(0x6D, 0x00), tapAnswer(byteArrayOf(0x00, 0x01), offer.toByteArray()))
    }
}
