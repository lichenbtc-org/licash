package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Balance
import org.licash.core.Contract
import org.licash.core.ContractRange
import org.licash.core.ContractState
import org.licash.core.ContractTerms
import org.licash.core.Hub
import org.licash.core.Kind
import org.licash.core.OpeningStep
import org.licash.core.PaidContract
import org.licash.core.Rate
import org.licash.core.State
import org.licash.wallet.Ui

class FundingTest {
    private fun hub() = Hub(
        url = "https://hub.example", feeBaseMsat = 0uL, feePpm = 0uL, feeOutputMsat = 0uL, deposits = null, silent = false,
        mailbox = false,
        lockFee = Rate(0uL, 0uL), refundFee = Rate(0uL, 0uL), depositFee = null,
        contracts = null,
    )

    private fun line(kind: Kind) =
        Activity(id = "a", kind = kind, state = State.DONE, amountMsat = 50_000_000uL, feeMsat = 0uL, detail = "", at = null)

    /** Notes in msat, coins on Bitcoin in sat. */
    private fun balance(notes: ULong = 0uL, onchain: ULong = 0uL, kept: ULong = 0uL) =
        Balance(notes, 0uL, onchain, 0uL, kept, 0uL, 0uL)

    private val fresh = Ui(wallet = true, hubs = listOf(hub()))

    @Test
    fun only_a_wallet_that_never_held_notes_is_guided() {
        assertTrue(guiding(fresh))
        // Its first coin, on its way or in a block, and the vault opening: still guided.
        assertTrue(guiding(fresh.copy(history = listOf(line(Kind.ONCHAIN), line(Kind.CONTRACT)))))
        // No hub yet: choosing one comes first.
        assertFalse(guiding(fresh.copy(hubs = emptyList())))
        // Notes held, or ever paid in or out: an existing wallet, not guided.
        assertFalse(guiding(fresh.copy(balance = balance(notes = 1uL))))
        for (kind in listOf(Kind.RECEIVED, Kind.SENT, Kind.PAYOUT, Kind.MOVED, Kind.INVOICE, Kind.LIGHTNING)) {
            assertFalse("$kind", guiding(fresh.copy(history = listOf(line(kind)))))
        }
    }

    private fun contract(createdAt: Long, state: ContractState) = Contract(
        id = "c$createdAt", hub = "https://hub.example", state = state, mock = false, cap = 131_071uL, price = 1_000uL,
        funded = 0uL, fundedReceived = false, paidFrom = 50_000uL, protectsUntil = 2_000u, closesAt = 2_100u,
        funding = null, createdAt = createdAt, coversMsat = 0uL, step = null, transfer = null,
    )

    @Test
    fun the_first_funding_goes_from_waiting_to_ready() {
        assertEquals(FundingStage.WAITING, stage(fresh))
        assertEquals(FundingStage.SEEN, stage(fresh.copy(incoming = listOf(line(Kind.ONCHAIN)))))
        assertEquals(FundingStage.IN_BLOCK, stage(fresh.copy(balance = balance(onchain = 50_000uL))))
        // Cashed out to itself, kept: not a first funding to protect.
        assertEquals(FundingStage.WAITING, stage(fresh.copy(balance = balance(onchain = 50_000uL, kept = 50_000uL))))
        assertEquals(FundingStage.OPENING, stage(fresh.copy(balance = balance(onchain = 50_000uL), opening = "https://hub.example")))
        assertEquals(listOf("Waiting", "Seen", "In a block", "Opening contract", "Ready"), FundingStage.entries.map { it.title })
        // One block is all a deposit is said to need: how deep it is, under its details.
        assertEquals("50,000 sat on its way. One block is enough, about 10 minutes.", stageSays(FundingStage.SEEN, 50_000uL))
        assertFalse(FundingStage.entries.any { stageSays(it, 1uL).contains("confirmation", ignoreCase = true) })
    }

    @Test
    fun a_vault_guided_to_keeps_its_steps_in_sight_until_it_protects() {
        val guided = fresh.copy(guideSince = 200L)
        // Signed, its coin spent, nothing on Bitcoin any more: still opening, not back to waiting.
        for (state in listOf(ContractState.Opening, ContractState.Confirming)) {
            val setUp = guided.copy(contracts = listOf(contract(300L, state)))
            assertEquals("$state", FundingStage.OPENING, stage(setUp))
            assertEquals(300L, guidedVault(setUp, 200L)?.createdAt)
        }
        // It protects: ready, whatever arrived on Bitcoin since.
        val ready = guided.copy(contracts = listOf(contract(300L, ContractState.Protecting)), balance = balance(onchain = 9_000uL))
        assertEquals(FundingStage.READY, stage(ready))
        // One from before the guide is not its vault, nor one that failed, nor any never guided.
        assertNull(guidedVault(guided.copy(contracts = listOf(contract(100L, ContractState.Protecting))), 200L))
        assertNull(guidedVault(guided.copy(contracts = listOf(contract(300L, ContractState.Failed("no")))), 200L))
        assertNull(guidedVault(ready, null))
        assertEquals(FundingStage.IN_BLOCK, stage(ready.copy(guideSince = null)))
        // The newest of those since.
        val two = guided.copy(contracts = listOf(contract(300L, ContractState.Protecting), contract(400L, ContractState.Opening)))
        assertEquals(400L, guidedVault(two, 200L)?.createdAt)
    }

    @Test
    fun a_step_is_done_once_passed_and_in_a_block_as_soon_as_reached() {
        val marks = { at: FundingStage -> FundingStage.entries.map { markOf(it, at) } }
        assertEquals(listOf(Mark.NOW, Mark.NEXT, Mark.NEXT, Mark.NEXT, Mark.NEXT), marks(FundingStage.WAITING))
        assertEquals(listOf(Mark.DONE, Mark.NOW, Mark.NEXT, Mark.NEXT, Mark.NEXT), marks(FundingStage.SEEN))
        // In a block: nothing more is waited for there, so it does not keep spinning.
        assertEquals(listOf(Mark.DONE, Mark.DONE, Mark.DONE, Mark.NEXT, Mark.NEXT), marks(FundingStage.IN_BLOCK))
        assertEquals(listOf(Mark.DONE, Mark.DONE, Mark.DONE, Mark.NOW, Mark.NEXT), marks(FundingStage.OPENING))
        assertEquals(List(5) { Mark.DONE }, marks(FundingStage.READY))
    }

    @Test
    fun a_first_deposit_is_asked_as_one_figure() {
        assertEquals(50_000uL, FIRST_DEPOSIT)
        assertEquals("Send at least 50,000 sat.", HOW_MUCH)
    }

    @Test
    fun a_first_deposit_at_a_hub_with_no_reserve_has_no_part_held_back() {
        val range = ContractRange(131_071uL, 16_777_215uL, 432u, 52_560u, 2u, 0uL, 10_000uL, 200_000u, 0u, 52_560u)
        assertEquals(DepositSplit(10_000uL, 0uL, 40_000uL, false), depositSplit(50_000uL, range))
        assertNull(depositSplit(10_000uL, range))
    }

    @Test
    fun a_first_deposit_says_where_it_goes_as_the_hub_prices_it() {
        val range = ContractRange(131_071uL, 16_777_215uL, 432u, 52_560u, 2u, 25_000uL, 10_000uL, 200_000u, 0u, 52_560u)
        // Its parts: the hub's fee, her reserve held, and the rest to spend.
        assertEquals(DepositSplit(fee = 10_000uL, reserve = 25_000uL, spend = 15_000uL, interest = false), depositSplit(50_000uL, range))
        // A hub charging interest on her part says it comes off too.
        assertTrue(depositSplit(50_000uL, range.copy(ppmYearFunded = 5_000u))!!.interest)
        // A deposit paying for no more than the reserve and fee says nothing.
        assertNull(depositSplit(35_000uL, range))
        // The first hub opening vaults, as its terms last said; none without.
        assertNull(firstRange(Ui(hubs = listOf(hub()))))
    }

    @Test
    fun a_first_vault_is_paid_from_the_balance_where_it_covers_the_reserve_and_fee() {
        val range = ContractRange(131_071uL, 16_777_215uL, 432u, 52_560u, 2u, 25_000uL, 10_000uL, 200_000u, 0u, 52_560u)
        val terms = ContractTerms(cap = 131_071uL, price = 35_000uL, blocks = 432u, mock = false, range = range, funds = null, full = false)
        val opens = fresh.copy(hubs = listOf(hub().copy(contracts = terms)))
        assertEquals("https://hub.example", balanceHub(opens.copy(balance = balance(notes = 40_000_000uL))))
        // Too little for the reserve and fee, a hub opening none, or one full: a deposit instead.
        assertNull(balanceHub(opens.copy(balance = balance(notes = 35_000_000uL))))
        assertNull(balanceHub(fresh.copy(balance = balance(notes = 40_000_000uL))))
        val full = fresh.copy(hubs = listOf(hub().copy(contracts = terms.copy(full = true))), balance = balance(notes = 40_000_000uL))
        assertNull(balanceHub(full))
        // Paid for, its coin on its way: being opened.
        val paid = opens.copy(paid = listOf(PaidContract(ticket = "t", hub = "https://hub.example", value = 36_000uL)))
        assertEquals(FundingStage.OPENING, stage(paid, since = 1L))
    }

    @Test
    fun a_vault_is_said_on_once_seen_turning_on() {
        val on = contract(10, ContractState.Protecting)
        // Not at the first look: on before the app was opened.
        assertNull(turnedOn(emptyMap(), listOf(on)))
        assertEquals(on, turnedOn(mapOf("c10" to ContractState.Confirming), listOf(on)))
        assertEquals(on, turnedOn(mapOf("c10" to ContractState.Opening), listOf(on)))
        // Seen on already: not again.
        assertNull(turnedOn(mapOf("c10" to ContractState.Protecting), listOf(on)))
        assertNull(turnedOn(mapOf("c10" to ContractState.Confirming), listOf(contract(10, ContractState.Confirming))))
    }

    @Test
    fun the_hint_to_send_more_says_why() {
        // The vault sized by the deposit: the extra is room to swap out, for more room to receive.
        assertTrue(DEPOSIT_MORE.startsWith("Send a bit more than you expect to spend."))
        assertTrue("swap" in DEPOSIT_MORE && "receive" in DEPOSIT_MORE)
    }

    @Test
    fun a_wallet_is_set_up_until_its_vault_was_said_ready_and_not_one_in_use() {
        // No hub, or one and nothing yet: set up.
        assertTrue(setupDue(fresh.copy(hubs = emptyList())))
        assertTrue(setupDue(fresh))
        // In use, never asked: as before this, no screen of it, with a vault or without.
        val held = fresh.copy(balance = balance(notes = 10_000_000uL))
        assertFalse(setupDue(held))
        assertFalse(setupDue(held.copy(contracts = listOf(contract(100L, ContractState.Protecting)))))
        // Asked: until its vault protects, then once more, to say so.
        val asked = held.copy(guideSince = 200L)
        assertTrue(setupDue(asked))
        assertTrue(setupDue(asked.copy(contracts = listOf(contract(300L, ContractState.Opening)))))
        val ready = asked.copy(contracts = listOf(contract(300L, ContractState.Protecting)))
        assertTrue(setupDue(ready))
        assertFalse(setupDue(ready.copy(guideSince = null)))
        // Its vault ended before that was said: over.
        assertFalse(setupDue(asked.copy(contracts = listOf(contract(300L, ContractState.Closed)))))
        assertEquals("Set up your contract", setupWords(FundingStage.WAITING).title)
        // While it opens: its own title, no button (the card is tapped), and its progress.
        assertEquals("Opening your contract", setupWords(FundingStage.OPENING).title)
        assertEquals("", setupWords(FundingStage.OPENING).action)
        assertEquals("Continue", setupWords(FundingStage.IN_BLOCK).action)
        assertEquals(FundingStage.entries.size, FundingStage.entries.map { setupWords(it).line }.toSet().size)
    }

    @Test
    fun home_draws_the_progress_of_a_contract_being_opened_only_while_it_is() {
        val opening = fresh.copy(guideSince = 200L, contracts = listOf(contract(300L, ContractState.Opening)))
        assertNull(openingProgress(fresh))
        // Its step not known yet: at the start.
        assertEquals(0f, openingProgress(opening)!!, 0f)
        val at = contract(300L, ContractState.Opening).copy(step = OpeningStep.Signing, progress = 400u)
        assertEquals(0.4f, openingProgress(opening.copy(contracts = listOf(at)))!!, 1e-6f)
        // Protecting: ready, not opening.
        assertNull(openingProgress(opening.copy(contracts = listOf(contract(300L, ContractState.Protecting)))))
    }

    @Test
    fun send_takes_a_balance_or_a_vault() {
        assertFalse(canSend(fresh))
        assertTrue(canSend(fresh.copy(balance = balance(notes = 1uL))))
        assertTrue(canSend(fresh.copy(balance = balance(onchain = 1uL))))
        for (state in listOf(ContractState.Opening, ContractState.Confirming, ContractState.Protecting)) {
            assertTrue("$state", canSend(fresh.copy(contracts = listOf(contract(1L, state)))))
        }
        // One that ended or failed is no vault.
        assertFalse(canSend(fresh.copy(contracts = listOf(contract(1L, ContractState.Closed), contract(2L, ContractState.Failed("no"))))))
        assertTrue(NOTHING_TO_SEND.contains("contract"))
    }

    @Test
    fun the_guide_asked_for_again_lasts_until_a_new_vault_protects() {
        val held = fresh.copy(balance = balance(notes = 10_000_000uL), contracts = listOf(contract(100L, ContractState.Protecting)))
        // Never asked: a wallet holding notes is not guided.
        assertFalse(guiding(held))
        assertFalse(guideAsked(held, null))
        // Asked after its vault: guided, a vault being set up or failed since too.
        assertTrue(guideAsked(held, 200L))
        assertTrue(guideAsked(held.copy(contracts = held.contracts + contract(300L, ContractState.Opening)), 200L))
        assertTrue(guideAsked(held.copy(contracts = held.contracts + contract(300L, ContractState.Failed("no"))), 200L))
        // A vault asked for since then protects: done.
        assertFalse(guideAsked(held.copy(contracts = held.contracts + contract(300L, ContractState.Protecting)), 200L))
        // No hub: choosing one comes first.
        assertFalse(guideAsked(held.copy(hubs = emptyList()), 200L))
    }

    @Test
    fun the_tour_replayed_offers_the_guide_only_to_a_wallet_without_a_vault() {
        val held = fresh.copy(balance = balance(notes = 10_000_000uL))
        // Holding notes, nothing protecting: offered.
        assertTrue(guideOffered(held))
        // A vault being set up or protecting: not, so as not to fund another unasked.
        for (state in listOf(ContractState.Opening, ContractState.Confirming, ContractState.Protecting)) {
            assertFalse("$state", guideOffered(held.copy(contracts = listOf(contract(100L, state)))))
        }
        // Its vaults ended or failed: offered again.
        val over = listOf(contract(100L, ContractState.Closed), contract(200L, ContractState.Failed("no")))
        assertTrue(guideOffered(held.copy(contracts = over)))
        // No wallet, or no hub: not.
        assertFalse(guideOffered(held.copy(wallet = false)))
        assertFalse(guideOffered(held.copy(hubs = emptyList())))
    }

    @Test
    fun a_vault_waits_to_be_closed_until_the_notes_it_was_funded_with_are_received() {
        val live = contract(1, ContractState.Protecting)
        // Funded, and the driver has not recorded their receipt: a close would lose them.
        assertTrue(notesPending(live.copy(funded = 20_000uL, fundedReceived = false)))
        // Received, or never funded: nothing to wait for.
        assertFalse(notesPending(live.copy(funded = 20_000uL, fundedReceived = true)))
        assertFalse(notesPending(live.copy(funded = 0uL, fundedReceived = false)))
    }
}
