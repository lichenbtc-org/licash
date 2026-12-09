package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class BreakdownTest {
    @Test
    fun a_coin_paying_for_a_contract_is_split_into_parts_adding_up_to_it() {
        // The Mutinynet terms: 10,000 opening fee, 30 sat of interest, a reserve of 25,000, a coin of 100,000.
        val slices = coinSlices(100_000uL, 10_000uL, 30uL, 25_000uL, 64_970uL)
        assertEquals(
            listOf("Opening fee", "Interest", "Reserve, stays yours", "Into your balance"),
            slices.map { it.label },
        )
        assertEquals(100_000uL, slices.fold(0uL) { sum, s -> sum + s.weight })
        assertEquals("64,970 sat", slices.last().value)
    }

    @Test
    fun parts_of_nothing_are_left_out_and_what_is_left_over_pays_the_network() {
        val slices = coinSlices(50_000uL, 10_000uL, 0uL, 25_000uL, 14_700uL)
        assertEquals(listOf("Opening fee", "Reserve, stays yours", "Into your balance", "Network fee"), slices.map { it.label })
        assertEquals(300uL, slices.last().weight)
        assertEquals(50_000uL, slices.fold(0uL) { sum, s -> sum + s.weight })
        assertTrue(coinSlices(50_000uL, 10_000uL, 0uL, 25_000uL, 15_000uL).none { it.label == "Network fee" })
    }

    @Test
    fun a_fee_is_split_by_who_gets_it() {
        val slices = feeSlices(listOf("Hub" to 100uL, "Provider" to 0uL, "Network" to 50uL)) { "$it msat" }
        assertEquals(listOf("Hub", "Network"), slices.map { it.label })
        assertEquals(listOf("100 msat", "50 msat"), slices.map { it.value })
        assertEquals(2, slices.map { it.part }.distinct().size)
    }

    @Test
    fun the_hub_a_provider_and_the_network_each_have_a_color_of_their_own() {
        val slices = feeSlices(listOf("Hub" to 100uL, "Swap provider" to 50uL, "Bitcoin network" to 20uL)) { "$it" }
        assertEquals(listOf(Part.HUB, Part.PROVIDER, Part.NETWORK), slices.map { it.part })
        assertEquals(Part.PROVIDER, feePart("Payout provider"))
        assertEquals(Part.HUB, feePart("Hub (estimate)"))
        assertEquals(Part.FEE, feePart("Total fee"))
    }
}
