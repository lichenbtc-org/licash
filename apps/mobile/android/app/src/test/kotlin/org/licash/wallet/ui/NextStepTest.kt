package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.Balance
import org.licash.core.Contract
import org.licash.core.ContractState
import org.licash.core.Hub
import org.licash.core.NoOffer
import org.licash.core.Rate
import org.licash.wallet.ChainStatus
import org.licash.wallet.Ui

class NextStepTest {
    private val one = "https://one.example"
    private val two = "https://two.example"

    private fun contract(hub: String, until: UInt, state: ContractState = ContractState.Protecting) = Contract(
        id = "c$until", hub = hub, state = state, mock = false, cap = 131_071uL, price = 1_000uL, funded = 0uL,
        fundedReceived = false, paidFrom = 50_000uL, protectsUntil = until, closesAt = until + 100u, funding = null,
        createdAt = 0L, coversMsat = 0uL, step = null, transfer = null,
    )

    private fun hub() = Hub(
        url = one, feeBaseMsat = 0uL, feePpm = 0uL, feeOutputMsat = 0uL, deposits = null, silent = false, mailbox = false,
        lockFee = Rate(0uL, 0uL), refundFee = Rate(0uL, 0uL), depositFee = null,
        contracts = null,
    )

    private val held = Ui(
        wallet = true,
        hubs = listOf(hub()),
        balance = Balance(10_000uL, 0uL, 0uL, 0uL, 0uL, 0uL, 0uL),
        chain = ChainStatus(height = 10_000),
    )

    @Test
    fun a_vault_ending_soon_is_renewed_unless_another_takes_over() {
        val soon = contract(one, 11_000u)
        assertEquals(Next.Renew(one, 1_000u), renewing(listOf(soon), 10_000u, null))
        // Past two weeks of blocks: not yet.
        assertNull(renewing(listOf(contract(one, 12_100u)), 10_000u, null))
        // Ended already, or the chain's height unknown: nothing to say.
        assertNull(renewing(listOf(contract(one, 9_000u)), 10_000u, null))
        assertNull(renewing(listOf(soon), 0u, null))
        // A new one opening, confirming or protecting longer at that hub.
        assertNull(renewing(listOf(soon), 10_000u, "$one/"))
        assertNull(renewing(listOf(soon, contract(one, 0u, ContractState.Confirming)), 10_000u, null))
        assertNull(renewing(listOf(soon, contract(one, 20_000u)), 10_000u, null))
        // At another hub: no help. The soonest first.
        assertEquals(
            Next.Renew(two, 500u),
            renewing(listOf(soon, contract(two, 10_500u), contract(one, 20_000u)), 10_000u, null),
        )
    }

    @Test
    fun one_step_at_a_time_the_most_pressing_first() {
        val protect = Next.Protect(one, 5_000uL)
        assertEquals(Next.Fund, nextStep(held, true, 1_000uL, true, protect))
        assertEquals(Next.OnBitcoin(1_000uL), nextStep(held, false, 1_000uL, true, protect))
        // Why no vault is offered for it, once the wallet looked, goes with it.
        assertEquals(
            Next.OnBitcoin(1_000uL, NoOffer.TooLittle),
            nextStep(held.copy(noOffer = NoOffer.TooLittle), false, 1_000uL, true, protect),
        )
        assertEquals(Next.Backup, nextStep(held, false, null, true, protect))
        // Nothing held: no backup to nag about yet.
        assertEquals(protect, nextStep(held.copy(balance = Balance(0uL, 0uL, 0uL, 0uL, 0uL, 0uL, 0uL)), false, null, true, protect))
        val ending = held.copy(contracts = listOf(contract(one, 10_100u)))
        assertEquals(Next.Renew(one, 100u), nextStep(ending, false, null, false, protect))
        assertEquals(protect, nextStep(held, false, null, false, protect))
        assertNull(nextStep(held, false, null, false, null))
    }

    @Test
    fun each_step_says_what_to_do_in_a_line() {
        assertNull(stepWords(Next.Fund))
        assertEquals(
            StepWords("Your contract at One ends in 7 days", "Open a new one to stay protected.", "Renew"),
            stepWords(Next.Renew(one, 1_008u), "One"),
        )
        assertEquals("Back up", stepWords(Next.Backup)?.action)
        assertEquals("5,000 sat at One not protected", stepWords(Next.Protect(one, 5_000uL), "One")?.title)
        // The first vault: paid from the balance, no deposit needed.
        assertEquals(
            "Open a contract paid from your balance: no deposit needed.",
            stepWords(Next.Protect(one, 5_000uL, first = true), "One")?.line,
        )
    }

    @Test
    fun bitcoin_no_vault_is_offered_for_says_only_the_reason_the_wallet_found() {
        // Not looked yet, or looking: no reason claimed, "too little" least of all.
        val unknown = stepWords(Next.OnBitcoin(105_898uL))
        assertEquals("105,898 sat onchain", unknown?.title)
        assertEquals("See it", unknown?.action)
        assertEquals("Not in your balance yet. Protect it with a contract, or add it to pay with it.", unknown?.line)
        assertFalse(unknown!!.line.contains("little"))
        assertEquals(unknown.line, notOffered(NoOffer.NoCoin))
        // Each reason found, in its own words.
        assertEquals("Too little for a contract. Add it to your balance to pay with it.", notOffered(NoOffer.TooLittle))
        assertEquals("None of your hubs opens contracts. Add it to your balance to pay with it.", notOffered(NoOffer.NoHub))
        assertEquals(
            "You have a contract at hub.example already. Add it to your balance to pay with it.",
            notOffered(NoOffer.Busy("https://hub.example", closing = false)),
        )
        assertEquals(
            "Your contract at hub.example is still closing. Add it to your balance, or protect it once that is over.",
            notOffered(NoOffer.Busy("https://hub.example/", closing = true)),
        )
        assertEquals("A contract would cost more than half of it. Add it to your balance to pay with it.", notOffered(NoOffer.Costly))
        assertEquals("No contract takes this coin whole. See what each hub offers.", notOffered(NoOffer.NoFit))
        assertEquals(
            "hub.example offers no contract right now. Try later, or add it to your balance.",
            notOffered(NoOffer.Unanswered("https://hub.example")),
        )
        assertEquals(notOffered(NoOffer.Costly), stepWords(Next.OnBitcoin(40_000uL, NoOffer.Costly))?.line)
    }
}
