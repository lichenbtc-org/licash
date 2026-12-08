package org.licash.wallet

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class TapTest {
    private val note = "licash:bearer:abc123"
    private val long = "b".repeat(8200)

    private fun h(hex: String): ByteArray = hex.replace(" ", "").chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    private fun text(s: String) = s.toByteArray()

    /** A record, short form: its header flags, type, and payload. */
    private fun record(head: Int, type: String, payload: ByteArray) =
        byteArrayOf(head.toByte(), type.length.toByte(), payload.size.toByte()) + type.toByteArray() + payload

    private fun uriRecord(head: Int, text: String, prefix: Int = 0) = record(head, "U", byteArrayOf(prefix.toByte()) + text(text))

    private fun textRecord(head: Int, status: Int, language: String, body: ByteArray) =
        record(head, "T", byteArrayOf(status.toByte()) + language.toByteArray() + body)

    @Test
    fun a_text_is_presented_as_one_uri_record_and_read_back() {
        val short = ndefUri(note)
        assertArrayEquals(h("D1 01 15 55 00") + text(note), short)
        assertEquals(note, ndefText(short))
        // Trimmed, as what is scanned is.
        assertEquals(note, ndefText(ndefUri("  $note\n")))

        // 255 bytes of payload in the short form, 256 in the long one.
        val edge = "a".repeat(254)
        assertEquals(0xD1.toByte(), ndefUri(edge)[0])
        assertEquals(edge, ndefText(ndefUri(edge)))
        val over = "a".repeat(255)
        assertArrayEquals(h("C1 01 00 00 01 00 55 00") + text(over), ndefUri(over))
        assertEquals(over, ndefText(ndefUri(over)))

        assertEquals(long, ndefText(ndefUri(long)))
        assertEquals("héllo ₿", ndefText(ndefUri("héllo ₿")))
    }

    @Test
    fun a_message_is_read_strictly() {
        val good = uriRecord(0xD1, note)
        assertEquals(note, ndefText(good))
        // Chunked, cut short, longer than said, no end, no start, nothing.
        assertNull(ndefText(uriRecord(0xF1, note)))
        assertNull(ndefText(good.copyOf(good.size - 1)))
        assertNull(ndefText(good.copyOf(3)))
        assertNull(ndefText(good + 0))
        assertNull(ndefText(uriRecord(0x91, note)))
        assertNull(ndefText(uriRecord(0x51, note)))
        assertNull(ndefText(ByteArray(0)))
        // A long form claiming more than there is, or more than an int.
        assertNull(ndefText(h("C1 01 00 00 01 00 55 00") + text("short")))
        assertNull(ndefText(h("C1 01 FF FF FF FF 55 00") + text("short")))
        // Not a URI with no prefix, not a Text, or empty.
        assertNull(ndefText(uriRecord(0xD1, "example.com", prefix = 4)))
        assertNull(ndefText(record(0xD1, "Sp", text(note))))
        assertNull(ndefText(record(0xD2, "text/plain", text(note))))
        assertNull(ndefText(uriRecord(0xD1, "  ")))
        assertNull(ndefText(textRecord(0xD1, 0x02, "en", ByteArray(0))))
        // A language longer than the record.
        assertNull(ndefText(record(0xD1, "T", byteArrayOf(0x3F))))
    }

    @Test
    fun a_text_record_is_read_as_utf8_or_utf16() {
        assertEquals(note, ndefText(textRecord(0xD1, 0x02, "en", text(note))))
        val utf16 = h("FE FF") + note.toByteArray(Charsets.UTF_16BE)
        assertEquals(note, ndefText(textRecord(0xD1, 0x82, "en", utf16)))
    }

    @Test
    fun the_first_uri_record_is_preferred_to_a_text_one_and_ids_are_passed_over() {
        val first = textRecord(0x91, 0x02, "en", text("from the text"))
        assertEquals("from the uri", ndefText(first + uriRecord(0x51, "from the uri")))
        assertEquals("from the text", ndefText(first + record(0x52, "text/plain", text("other"))))
        // A record with an id: IL set, its length after the payload's.
        val withId = h("D9 01 03 01 55") + text("i") + byteArrayOf(0x00) + text("ab")
        assertEquals("ab", ndefText(withId))
    }

    @Test
    fun the_standard_exchange_of_a_reader_is_answered_exactly() {
        val tag = Type4Tag(ndefUri(note)) {}
        assertArrayEquals(h("90 00"), tag.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01 00")))
        assertArrayEquals(h("90 00"), tag.answer(h("00 A4 00 0C 02 E1 03")))
        assertArrayEquals(h("00 0F 20 00 F0 00 FF 04 06 E1 04 00 1B 00 FF 90 00"), tag.answer(h("00 B0 00 00 0F")))
        assertArrayEquals(h("90 00"), tag.answer(h("00 A4 00 0C 02 E1 04")))
        assertArrayEquals(h("00 19 90 00"), tag.answer(h("00 B0 00 00 02")))
        assertArrayEquals(h("D1 01 15 55 00") + text(note) + h("90 00"), tag.answer(h("00 B0 00 02 19")))
        // The same with P2 00 and no Le on the selects, as some readers send them.
        val other = Type4Tag(ndefUri(note)) {}
        assertArrayEquals(h("90 00"), other.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01")))
        assertArrayEquals(h("90 00"), other.answer(h("00 A4 00 00 02 E1 04 00")))
        // The capability container grows with the file.
        val big = Type4Tag(ndefUri(long)) {}
        big.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01 00"))
        big.answer(h("00 A4 00 0C 02 E1 03"))
        assertArrayEquals(h("00 0F 20 00 F0 00 FF 04 06 E1 04 20 12 00 FF 90 00"), big.answer(h("00 B0 00 00 0F")))
    }

    @Test
    fun what_is_not_asked_as_a_reader_does_is_refused() {
        val tag = Type4Tag(ndefUri(note)) {}
        // No file, no application.
        assertArrayEquals(h("69 86"), tag.answer(h("00 B0 00 00 02")))
        assertArrayEquals(h("6A 82"), tag.answer(h("00 A4 00 0C 02 E1 04")))
        // Another application: deselected too.
        assertArrayEquals(h("90 00"), tag.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01 00")))
        assertArrayEquals(h("6A 82"), tag.answer(h("00 A4 04 00 07 F0 4C 49 43 41 53 48 00")))
        assertArrayEquals(h("6A 82"), tag.answer(h("00 A4 00 0C 02 E1 04")))
        assertArrayEquals(h("6A 82"), tag.answer(h("00 A4 04 00 06 D2 76 00 00 85 01 00")))
        // Another file.
        tag.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01 00"))
        assertArrayEquals(h("6A 82"), tag.answer(h("00 A4 00 0C 02 E1 05")))
        assertArrayEquals(h("6A 82"), tag.answer(h("00 A4 00 0C 02 3F 00")))
        // Bad lengths, classes, instructions: nothing is written.
        assertArrayEquals(h("67 00"), tag.answer(h("00 A4 00")))
        assertArrayEquals(h("67 00"), tag.answer(h("00 A4 00 0C 02 E1")))
        assertArrayEquals(h("6E 00"), tag.answer(h("80 B0 00 00 02")))
        assertArrayEquals(h("6D 00"), tag.answer(h("00 D6 00 00 02 00 00")))
        assertArrayEquals(h("6D 00"), tag.answer(h("00 20 00 00")))
    }

    @Test
    fun reading_past_the_file_is_refused_and_a_read_is_never_longer_than_said() {
        val tag = Type4Tag(ndefUri(note)) {}
        tag.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01 00"))
        tag.answer(h("00 A4 00 0C 02 E1 04"))
        // Beyond the end, or with the top bit of the offset set; at the end, nothing.
        assertArrayEquals(h("6B 00"), tag.answer(h("00 B0 00 FF 01")))
        assertArrayEquals(h("6B 00"), tag.answer(h("00 B0 00 1C 01")))
        assertArrayEquals(h("6B 00"), tag.answer(h("00 B0 80 00 01")))
        assertArrayEquals(h("90 00"), tag.answer(h("00 B0 00 1B 01")))
        // Past the end of what is left: what is left.
        assertArrayEquals(h("33 90 00"), tag.answer(h("00 B0 00 1A 05")))

        val big = Type4Tag(ndefUri(long)) {}
        big.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01 00"))
        big.answer(h("00 A4 00 0C 02 E1 04"))
        // Le 0 is 256, Le FF is 255: 240 each, the MLe said.
        assertEquals(240 + 2, big.answer(h("00 B0 00 02 00")).size)
        assertEquals(240 + 2, big.answer(h("00 B0 00 02 FF")).size)
        // No Le at all is 256 as well.
        assertEquals(240 + 2, big.answer(h("00 B0 00 02")).size)
        assertEquals(10 + 2, big.answer(h("00 B0 00 02 0A")).size)
        // A high offset.
        val at = 0x1000
        assertArrayEquals(
            ndefUri(long).copyOfRange(at - 2, at + 10) + h("90 00"),
            big.answer(byteArrayOf(0x00, 0xB0.toByte(), (at shr 8).toByte(), at.toByte(), 12)),
        )
    }

    @Test
    fun a_reader_reads_the_text_back_and_the_tag_says_so_once_all_was_read() {
        for (shown in listOf(note, "x".repeat(238), "x".repeat(239), "x".repeat(300), long)) {
            var reads = 0
            val tag = Type4Tag(ndefUri(shown)) { reads++ }
            assertEquals(shown, ndefRead(tag::answer))
            assertEquals(1, reads)
            // Read again: the same, told once only.
            assertEquals(shown, ndefRead(tag::answer))
            assertEquals(1, reads)
        }
    }

    @Test
    fun a_tag_says_nothing_of_a_partial_read() {
        var reads = 0
        val tag = Type4Tag(ndefUri(note)) { reads++ }
        tag.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01 00"))
        // The capability container is not the note.
        tag.answer(h("00 A4 00 0C 02 E1 03"))
        tag.answer(h("00 B0 00 00 0F"))
        tag.answer(h("00 A4 00 0C 02 E1 04"))
        tag.answer(h("00 B0 00 00 02"))
        assertEquals(0, reads)
        // All but the last byte, then the last.
        tag.answer(h("00 B0 00 02 18"))
        assertEquals(0, reads)
        tag.answer(h("00 B0 00 1A 01"))
        assertEquals(1, reads)
        tag.answer(h("00 B0 00 00 1B"))
        assertEquals(1, reads)

        // Skipped bytes are not read: the length and the last byte only.
        var skipped = 0
        val other = Type4Tag(ndefUri(note)) { skipped++ }
        other.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01 00"))
        other.answer(h("00 A4 00 0C 02 E1 04"))
        other.answer(h("00 B0 00 00 02"))
        other.answer(h("00 B0 00 1A 01"))
        assertEquals(0, skipped)
    }

    @Test
    fun deactivated_forgets_what_was_selected() {
        var reads = 0
        val tag = Type4Tag(ndefUri(note)) { reads++ }
        tag.answer(h("00 A4 04 00 07 D2 76 00 00 85 01 01 00"))
        tag.answer(h("00 A4 00 0C 02 E1 04"))
        tag.deactivated()
        assertArrayEquals(h("69 86"), tag.answer(h("00 B0 00 00 02")))
        assertArrayEquals(h("6A 82"), tag.answer(h("00 A4 00 0C 02 E1 04")))
        // A whole read after it still works, and counts.
        assertEquals(note, ndefRead(tag::answer))
        assertEquals(1, reads)
    }

    @Test
    fun a_reader_takes_nothing_that_is_not_a_tag_as_it_should_be() {
        // Nothing presented here.
        assertNull(ndefRead { h("6A 82") })
        assertNull(ndefRead { h("6D 00") })
        assertNull(ndefRead { ByteArray(0) })
        // More than it takes.
        assertNull(ndefRead(Type4Tag(ndefUri("x".repeat(20_000))) {}::answer))
        // A tag of another kind in the file: no text there.
        assertNull(ndefRead(Type4Tag(uriRecord(0xD1, "example.com", prefix = 4)) {}::answer))
        // Answers cut short or not as asked.
        val tag = Type4Tag(ndefUri(note)) {}
        assertNull(ndefRead { if (it[1] == 0xB0.toByte() && it.size == 5 && it[4] == 0x02.toByte()) h("90 00") else tag.answer(it) })
        assertNull(ndefRead { if (it[1] == 0xB0.toByte() && it.size == 5 && it[4] == 0x0F.toByte()) h("00 90 00") else tag.answer(it) })
        // A capability container of another mapping version.
        assertNull(
            ndefRead {
                tag.answer(it).let { a -> if (a.size == 17) a.also { cc -> cc[2] = 0x10 } else a }
            },
        )
    }

    @Test
    fun a_message_too_large_for_a_file_is_refused() {
        assertThrows(IllegalArgumentException::class.java) { Type4Tag(ByteArray(0x7FFE)) {} }
        Type4Tag(ByteArray(0x7FFD)) {}
    }
}
