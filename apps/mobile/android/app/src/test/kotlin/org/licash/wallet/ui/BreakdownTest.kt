package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class BreakdownTest {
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
