package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.ViaProvider
import org.licash.core.InvoiceQuote
import org.licash.core.Rate

class FeesTest {
    @Test
    fun relative_fees_round_up_and_add_the_base_like_the_sdk() {
        assertEquals(0uL, relativeFee(0uL, 5_000uL))
        assertEquals(1uL, relativeFee(1uL, 1uL))
        assertEquals(50uL, relativeFee(10_000uL, 5_000uL))
        assertEquals(60uL, feeDue(10_000uL, Rate(10uL, 5_000uL)))
        assertEquals(11uL, feeDue(1uL, Rate(10uL, 1uL)))
        assertEquals(ULong.MAX_VALUE, feeDue(ULong.MAX_VALUE, Rate(ULong.MAX_VALUE, ULong.MAX_VALUE)))
    }

    @Test
    fun historical_fees_never_invent_a_rate_or_a_recipient_split() {
        val fee = recordedFee(1_000uL, 12uL)
        assertNull(fee.rate)
        assertTrue(fee.components.isEmpty())
        assertTrue(fee.explanation.contains("not saved"))
        assertEquals(0uL, recordedFee(1_000uL, 0uL).fee)
        assertTrue(recordedFee(1_000uL, 0uL).explanation.contains("may not be final"))
    }

    @Test
    fun a_payout_splits_its_fee_by_who_gets_it_leaving_out_parts_of_zero() {
        val quoted = payoutFee(10_000uL, 160uL, hub = 10uL, provider = 100uL, network = 50uL, quoted = true)
        assertEquals(listOf("Hub" to 10uL, "Payout provider" to 100uL, "Bitcoin network" to 50uL), quoted.components)
        assertTrue(quoted.explanation.contains("its own coin"))
        // Before its lock is made, the hub has charged nothing yet.
        val recorded = payoutFee(10_000uL, 150uL, hub = 0uL, provider = 100uL, network = 50uL, quoted = false)
        assertEquals(listOf("Payout provider" to 100uL, "Bitcoin network" to 50uL), recorded.components)
        assertTrue(recorded.explanation.contains("not saved"))
        assertNull(recorded.rate)
    }

    @Test
    fun parts_that_do_not_add_up_to_the_fee_are_not_shown() {
        assertTrue(payoutFee(10_000uL, 99uL, 10uL, 100uL, 50uL, quoted = false).components.isEmpty())
        assertTrue(payoutFee(10_000uL, 0uL, 0uL, 0uL, 0uL, quoted = true).components.isEmpty())
        assertTrue(feeParts(ULong.MAX_VALUE - 1uL, listOf("a" to ULong.MAX_VALUE, "b" to 1uL)).isEmpty())
        assertEquals(listOf("Hub" to 1uL, "Swap provider" to 4uL), swapFee(300uL, 5uL, hub = 1uL, provider = 4uL).components)
        assertEquals(recordedFee(300uL, 5uL), swapFee(300uL, 5uL, hub = 1uL, provider = 3uL))
    }

    @Test
    fun a_fee_above_the_usual_is_said_not_refused() {
        assertNull(highFee(110_000uL, 1_000_000uL, 110_000uL))
        assertEquals(
            "High fee: 50% of the amount, more than the usual 110 sat. Pay only if that's fine with you.",
            highFee(500_000uL, 1_000_000uL, 110_000uL),
        )
        // A usual fee under a sat, in its decimals.
        assertEquals(
            "High fee: 50% of the amount, more than the usual 0.1 sat. Pay only if that's fine with you.",
            highFee(500uL, 1_000uL, 100uL),
        )
    }

    @Test
    fun an_invoice_through_a_provider_splits_its_fee() {
        val provider = ViaProvider(url = "https://swaps.example", name = null, feeMsat = 12_500uL, lockFeeMsat = 100uL, refundBlocks = 200u)
        val quote = InvoiceQuote(hub = "https://hub.example", amountMsat = 1_000_000uL, feeMsat = 12_600uL, description = null, provider = provider)
        val via = invoiceFee(quote)
        assertEquals(listOf("Hub" to 100uL, "Swap provider" to 12_500uL), via.components)
        assertTrue(via.explanation.contains("routing"))
    }

    @Test
    fun the_lines_under_more_add_up_to_the_fee() {
        // A base of 1 sat, 0.01% of 100,000 sat (10 sat), and 3 notes at 0.1 sat: 11.3 sat in all.
        val fee = FeeBreakdown(100_000_000uL, 11_300uL, rate = Rate(1_000uL, 100uL), noteMsat = 100uL)
        val lines = moreLines(fee)!!
        assertEquals(
            listOf("Base fee" to 1_000uL, "0.01% × 100,000 sat" to 10_000uL, "3 notes × 0.1 sat" to 300uL),
            lines,
        )
        assertEquals(fee.fee, lines.sumOf { it.second })
        // What the terms leave over is rounding, said as such.
        val more = moreLines(fee.copy(fee = 11_350uL))!!
        assertEquals("Rounding" to 50uL, more.last())
        assertEquals(11_350uL, more.sumOf { it.second })
        // Lines of nothing are left out, and one note is a note.
        assertEquals(
            listOf("0.01% × 100,000 sat" to 10_000uL, "1 note × 0.1 sat" to 100uL),
            moreLines(FeeBreakdown(100_000_000uL, 10_100uL, rate = Rate(0uL, 100uL), noteMsat = 100uL)),
        )
    }

    @Test
    fun more_is_hidden_when_its_lines_would_not_add_up() {
        assertNull(moreLines(FeeBreakdown(100_000uL, 50uL)))
        // The terms alone are more than the fee.
        assertNull(moreLines(FeeBreakdown(100_000uL, 50uL, rate = Rate(1_000uL, 0uL))))
        assertNull(moreLines(FeeBreakdown(100_000uL, 0uL, rate = Rate(0uL, 0uL))))
    }
}
