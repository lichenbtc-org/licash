package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Contract
import org.licash.core.ContractState

class MoneyHubTest {
    private fun contract(state: ContractState, funded: ULong, received: Boolean = false) = Contract(
        id = "c0", hub = "https://hub.example", state = state, mock = false, cap = 131_071uL, coversMsat = 0uL,
        price = 23_024uL, funded = funded, fundedReceived = received, paidFrom = 23_300uL, protectsUntil = 5_000u,
        closesAt = 5_500u, funding = null, createdAt = 0L, step = null, transfer = null,
    )

    @Test
    fun the_button_says_protect_only_for_what_a_contract_could_cover() {
        // Nothing held: nothing to protect, a new contract is a fresh one.
        assertEquals("New contract", protectLabel(HubCover(held = 0uL, covered = 0uL, caps = 0uL, notes = 0uL), null))
        assertEquals("New contract", protectLabel(HubCover(held = 0uL, covered = 0uL, caps = 0uL, notes = 0uL), 131_071uL))
        // Less than the hub's smallest contract (0.313 sat held reads as none at all).
        assertEquals("New contract", protectLabel(HubCover(held = 100uL, covered = 0uL, caps = 0uL, notes = 1uL), 131_071uL))
        assertEquals("Protect", protectLabel(HubCover(held = 131_071uL, covered = 0uL, caps = 0uL, notes = 1uL), 131_071uL))
        // Its smallest not known: any amount not protected is something to protect.
        assertEquals("Protect", protectLabel(HubCover(held = 5_000uL, covered = 0uL, caps = 0uL, notes = 2uL), null))
        assertEquals("Protect", protectLabel(HubCover(held = 5_000uL, covered = 3_000uL, caps = 4_096uL, notes = 2uL), null))
        assertEquals("New contract", protectLabel(HubCover(held = 3_000uL, covered = 3_000uL, caps = 4_096uL, notes = 2uL), null))
        assertEquals("New contract", protectLabel(HubCover(held = 3_000uL, covered = 3_000uL, caps = 3_000uL, notes = 2uL), null))
    }

    @Test
    fun a_cash_out_needs_the_least_payout() {
        assertFalse(canCashOut(0uL))
        // 0.313 sat.
        assertFalse(canCashOut(313uL))
        assertFalse(canCashOut(511_999uL))
        assertTrue(canCashOut(512_000uL))
        assertEquals("Cash out takes at least 512 sat.", CASH_OUT_LEAST)
    }

    @Test
    fun a_contract_opening_shows_what_it_will_put_in_until_something_is_there() {
        val opening = contract(ContractState.Opening, 276uL)
        assertEquals(276_000uL, incomingMsat(listOf(opening), 0uL))
        assertEquals(552_000uL, incomingMsat(listOf(opening, opening), 0uL))
        // Something there already: the balance is what it is.
        assertEquals(0uL, incomingMsat(listOf(opening), 1uL))
        // Nothing to put in, or already in, or not opening.
        assertEquals(0uL, incomingMsat(listOf(contract(ContractState.Opening, 0uL)), 0uL))
        assertEquals(0uL, incomingMsat(listOf(contract(ContractState.Opening, 276uL, received = true)), 0uL))
        assertEquals(0uL, incomingMsat(listOf(contract(ContractState.Protecting, 276uL)), 0uL))
        assertEquals(0uL, incomingMsat(emptyList(), 0uL))
    }
}
