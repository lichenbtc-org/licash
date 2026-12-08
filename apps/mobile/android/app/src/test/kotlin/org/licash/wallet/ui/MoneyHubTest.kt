package org.licash.wallet.ui

import org.junit.Assert.assertEquals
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
    fun the_button_opens_a_new_contract_only_once_all_that_is_held_is_protected() {
        assertEquals("Protect", protectLabel(HubCover(held = 0uL, covered = 0uL, caps = 0uL, notes = 0uL)))
        assertEquals("Protect", protectLabel(HubCover(held = 5_000uL, covered = 0uL, caps = 0uL, notes = 2uL)))
        assertEquals("Protect", protectLabel(HubCover(held = 5_000uL, covered = 3_000uL, caps = 4_096uL, notes = 2uL)))
        assertEquals("Open a new contract", protectLabel(HubCover(held = 3_000uL, covered = 3_000uL, caps = 4_096uL, notes = 2uL)))
        assertEquals("Open a new contract", protectLabel(HubCover(held = 3_000uL, covered = 3_000uL, caps = 3_000uL, notes = 2uL)))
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
