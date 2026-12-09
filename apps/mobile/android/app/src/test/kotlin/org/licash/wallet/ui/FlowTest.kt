package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.Kind
import org.licash.core.Linking
import org.licash.core.NoteLine
import org.licash.core.NotesOf
import org.licash.core.NotesPaid
import org.licash.core.PaidTo

class FlowTest {
    private fun note(amount: ULong) = NoteLine(
        id = "n$amount", hub = "https://hub.example", amountMsat = amount, madeBy = "p", madeByItself = false,
        spentBy = null, linking = Linking.UNLINKED, gone = false, addedAt = 0L,
    )

    private fun part(to: PaidTo, amount: ULong, notes: List<ULong>) =
        NotesPaid(to = to, hub = "https://hub.example", amountMsat = amount, notesMsat = notes)

    @Test
    fun a_note_twice_as_large_is_a_bit_longer() {
        assertEquals(0, bits(0uL))
        assertEquals(1, bits(1uL))
        assertEquals(13, bits(4_096uL))
        assertEquals(13, bits(8_191uL))
        assertEquals(14, bits(8_192uL))
        // A sat is 1,000 msat: 10 bits, and a 1 msat note 1.
        assertEquals(10, bits(1_000uL))
        assertEquals(64, bits(ULong.MAX_VALUE))
    }

    @Test
    fun a_payment_is_drawn_payee_first_its_empty_parts_left_out() {
        val flow = flowOf(
            NotesOf(
                spent = listOf(note(4_096uL), note(2_048uL)),
                made = listOf(note(1_024uL)),
                paid = listOf(
                    part(PaidTo.KEPT, 1_024uL, listOf(1_024uL)),
                    part(PaidTo.HUB, 0uL, emptyList()),
                    part(PaidTo.PAYEE, 5_000uL, listOf(4_096uL, 512uL, 256uL, 128uL, 8uL)),
                ),
            ),
        )!!
        assertEquals(listOf(4_096uL, 2_048uL), flow.spent)
        assertEquals(listOf(PaidTo.PAYEE, PaidTo.KEPT), flow.out.map { it.to })
        assertEquals(5_000uL, flow.out[0].amount)
    }

    @Test
    fun received_none_spent_the_notes_made_are_the_wallets() {
        val flow = flowOf(NotesOf(spent = emptyList(), made = listOf(note(512uL), note(8uL)), paid = emptyList()))!!
        assertEquals(emptyList<ULong>(), flow.spent)
        assertEquals(listOf(Bucket(null, 520uL, listOf(512uL, 8uL))), flow.out)
    }

    @Test
    fun the_hubs_fee_is_one_bar_not_notes_and_no_note_out() {
        val flow = flowOf(
            NotesOf(
                spent = listOf(note(4_096uL)),
                made = emptyList(),
                paid = listOf(
                    part(PaidTo.PAYEE, 2_000uL, listOf(1_024uL, 512uL, 256uL, 128uL, 64uL, 16uL)),
                    part(PaidTo.HUB, 23uL, listOf(16uL, 4uL, 2uL, 1uL)),
                    part(PaidTo.KEPT, 2_073uL, listOf(2_048uL, 16uL, 8uL, 1uL)),
                ),
            ),
        )!!
        assertEquals(Bucket(PaidTo.HUB, 23uL, emptyList()), flow.out[1])
        assertEquals("1 note in, 10 out (4 kept).", inAndOut(flow))
    }

    @Test
    fun nothing_spent_or_made_draws_nothing() {
        assertNull(flowOf(NotesOf(spent = emptyList(), made = emptyList(), paid = emptyList())))
    }

    @Test
    fun the_notes_in_and_out_are_counted_not_to_count_the_bars() {
        val paid = flowOf(
            NotesOf(
                spent = listOf(note(4_096uL), note(2_048uL)),
                made = emptyList(),
                paid = listOf(
                    part(PaidTo.PAYEE, 5_000uL, listOf(4_096uL, 512uL, 256uL, 128uL, 8uL)),
                    part(PaidTo.KEPT, 1_024uL, listOf(1_024uL)),
                ),
            ),
        )!!
        assertEquals("2 notes in, 6 out (1 kept).", inAndOut(paid))
        val received = flowOf(NotesOf(spent = emptyList(), made = listOf(note(512uL)), paid = emptyList()))!!
        assertEquals("1 note made.", inAndOut(received))
        // Under way, a part not made yet counts none, nor says none kept.
        assertEquals("1 note in, 0 out.", inAndOut(Flow(listOf(64uL), listOf(Bucket(PaidTo.PAYEE, 64uL, emptyList())))))
        // Paid exactly, nothing back: none kept said.
        assertEquals("1 note in, 1 out.", inAndOut(Flow(listOf(64uL), listOf(Bucket(PaidTo.PAYEE, 64uL, listOf(64uL))))))
        // Notes paid to itself are notes out, but only its change is kept.
        val itself = Flow(
            listOf(4_096uL),
            listOf(Bucket(PaidTo.ITSELF, 3_000uL, listOf(2_048uL, 512uL, 256uL, 128uL, 56uL)), Bucket(PaidTo.KEPT, 1_096uL, listOf(1_024uL, 72uL))),
        )
        assertEquals("1 note in, 7 out (2 kept).", inAndOut(itself))
    }

    @Test
    fun an_optimization_says_its_notes_in_and_kept() {
        val dust = List(30) { note(1uL) } + note(64uL)
        val kept = listOf(16uL, 8uL, 8uL, 8uL, 8uL, 8uL, 4uL, 4uL, 4uL, 4uL, 4uL, 4uL, 2uL, 2uL, 1uL)
        val optimized = NotesOf(
            spent = dust,
            made = emptyList(),
            paid = listOf(part(PaidTo.HUB, 1uL, listOf(1uL)), part(PaidTo.KEPT, 93uL, kept)),
        )
        // Kept known from its proposal, before its hub makes the notes.
        assertEquals("31 in, 15 kept", optimizedNotes(optimized))
        // No parts (an older record, say): the notes made.
        assertEquals("1 in, 2 kept", optimizedNotes(NotesOf(listOf(note(64uL)), listOf(note(32uL), note(31uL)), emptyList())))
        // Given up, it spent none.
        assertNull(optimizedNotes(NotesOf(spent = emptyList(), made = emptyList(), paid = emptyList())))
    }

    @Test
    fun parts_are_headed_in_a_word() {
        assertEquals("Provider", shortTo(Kind.PAYOUT, PaidTo.PAYEE))
        assertEquals("Invoice", shortTo(Kind.LIGHTNING, PaidTo.PAYEE))
        assertEquals("Payee", shortTo(Kind.SENT, PaidTo.PAYEE))
        assertEquals("Hub fee", shortTo(Kind.SENT, PaidTo.HUB))
        assertEquals("Yours", shortTo(Kind.RECEIVED, null))
    }
}
