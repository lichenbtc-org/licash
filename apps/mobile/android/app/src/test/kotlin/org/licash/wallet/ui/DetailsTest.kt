package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Details
import org.licash.core.Kind
import org.licash.core.LockStep
import org.licash.core.Onchain
import org.licash.core.PayoutSteps
import org.licash.core.State

class DetailsTest {
    private fun line(kind: Kind, state: State = State.PENDING) =
        Activity(id = "a", kind = kind, state = state, amountMsat = 1_000_000uL, feeMsat = 0uL, detail = "The hub refused", at = null)

    private fun steps(
        lock: LockStep? = LockStep.LOCKED,
        coin: String? = "c0",
        claim: String? = null,
        claimBy: UInt? = 1_000u,
        tip: UInt = 900u,
    ) = PayoutSteps(
        lock = lock, lockExpiry = 1_100u, timeout = 1_010u, claimBy = claimBy, coin = coin, coinHeight = null,
        claim = claim, claimHeight = null, depth = 1u, tip = tip,
    )

    private fun payout(steps: PayoutSteps) = Details.Payout(
        hub = "https://hub.example", provider = "https://swaps.example", address = "bc1q", coin = steps.coin,
        claim = steps.claim, failure = null, progress = steps, providerFeeMsat = 0u, claimFee = 0u, lockFeeMsat = 0u,
        quotedAmount = 0uL, quotedClaimFee = 0uL, settlementKnown = false,
    )

    private fun deposit(confirmations: UInt?, depth: UInt? = 2u) = Details.Moved(
        hub = "https://hub.example", hash = "h", provider = null, pays = null, address = "bc1q",
        payment = confirmations?.let { Onchain(txid = "t", fee = null, height = null, confirmations = it) },
        depth = depth, fundBy = null, timeout = null, refund = null, cameBack = null, refundBlocks = null, waiting = false,
    )

    private fun swap(lock: String?) = Details.Swap(
        from = "https://a.example", to = "https://b.example", provider = "https://swaps.example", lock = lock,
        theirs = null, failure = null, providerFeeMsat = 0u, lockFeeMsat = 0u, expiry = null,
    )

    @Test
    fun the_coin_that_was_sent_says_so_not_that_it_is_yours() {
        val tx = Onchain(txid = "t", fee = null, height = 800_000u, confirmations = 3u)
        val received = line(Kind.ONCHAIN, State.DONE)
        assertEquals("Sent onchain", status(received, false, Details.Coin(tx, 1u, false, null, sentBy = "s")))
        // Else as before.
        assertEquals("Yours, onchain", status(received, false, Details.Coin(tx, 1u, false, null)))
        assertEquals("Being added to your balance", status(received, false, Details.Coin(tx, 1u, false, "x")))
        // The coin that paid for a contract is spent, not the wallet's.
        assertEquals("Spent on a contract", status(received, false, Details.Coin(tx, 1u, false, null, contract = true)))
        // It stays a line of what was received.
        assertEquals("Onchain", title(received, coming = false))
        assertFalse(paid(received))
    }

    @Test
    fun a_coin_sent_whole_waits_for_a_block_then_arrived() {
        val sent = Details.SentOnchain("bc1q", Onchain(txid = "t", fee = 300uL, height = null, confirmations = 0u))
        assertEquals("Sent. Confirming, about 10 min", status(line(Kind.SENT_ONCHAIN), false, sent))
        assertEquals("Arrived", status(line(Kind.SENT_ONCHAIN, State.DONE), false, sent))
        assertEquals("Sent. Confirming, about 30 sec", status(line(Kind.SENT_ONCHAIN), false, sent, 30u))
        assertEquals("Confirming, about 30 sec", status(line(Kind.SENT_ONCHAIN), true, null, 30u))
    }

    @Test
    fun a_payout_is_on_its_way_then_sent_then_arrived() {
        val under = line(Kind.PAYOUT)
        assertEquals("On its way", status(under, false, payout(steps(coin = null))))
        assertEquals("On its way", status(under, false, payout(steps())))
        assertEquals("Sent. Confirming, about 10 min", status(under, false, payout(steps(claim = "t"))))
        assertEquals("Arrived", status(line(Kind.PAYOUT, State.DONE), false, payout(steps(claim = "t"))))
    }

    @Test
    fun a_payout_done_cut_by_the_miners_shows_its_quote_and_says_why() {
        val done = line(Kind.PAYOUT, State.DONE).copy(amountMsat = 90_000_000uL)
        val cut = payout(steps(claim = "t")).copy(quotedAmount = 100_000uL, quotedClaimFee = 300uL, claimFee = 9_000uL, settlementKnown = true)
        assertEquals(10_000_000uL, payoutShortfall(done, cut))
        assertEquals(
            "Bitcoin network fees rose after the quote: sending it cost 9,000 sat instead of 300 sat, " +
                "so 10,000 sat less arrived.",
            payoutSettlement(done, cut),
        )
        assertEquals(
            "10,000 sat less arrived than quoted.",
            payoutSettlement(done, cut.copy(claimFee = 300uL)),
        )
    }

    @Test
    fun a_payout_done_as_quoted_or_more_says_nothing() {
        val done = line(Kind.PAYOUT, State.DONE).copy(amountMsat = 100_000_000uL)
        val whole = payout(steps(claim = "t")).copy(quotedAmount = 100_000uL, quotedClaimFee = 300uL, claimFee = 300uL, settlementKnown = true)
        assertEquals(0uL, payoutShortfall(done, whole))
        assertNull(payoutSettlement(done, whole))
        val more = done.copy(amountMsat = 101_000_000uL)
        assertEquals(0uL, payoutShortfall(more, whole))
        assertNull(payoutSettlement(more, whole))
    }

    @Test
    fun a_payout_done_with_its_settlement_unknown_says_its_figures_are_the_quote() {
        val done = line(Kind.PAYOUT, State.DONE).copy(amountMsat = 90_000_000uL)
        val unknown = payout(steps(claim = "t")).copy(quotedAmount = 100_000uL, quotedClaimFee = 300uL, claimFee = 9_000uL, settlementKnown = false)
        assertEquals("Amount and fee are as quoted. What arrived and its network fee were not recorded.", payoutSettlement(done, unknown))
        // Never a reduction shown that is not known.
        assertEquals(0uL, payoutShortfall(done, unknown))
    }

    @Test
    fun a_payout_pending_or_failed_says_nothing_of_its_settlement() {
        val cut = payout(steps()).copy(quotedAmount = 100_000uL, quotedClaimFee = 300uL, claimFee = 9_000uL, settlementKnown = true)
        for (state in listOf(State.PENDING, State.FAILED)) {
            val under = line(Kind.PAYOUT, state).copy(amountMsat = 90_000_000uL)
            assertNull(payoutSettlement(under, cut))
            assertNull(payoutSettlement(under, cut.copy(settlementKnown = false)))
            assertEquals(0uL, payoutShortfall(under, cut))
        }
        assertEquals("On its way", status(line(Kind.PAYOUT), false, cut))
        assertEquals("Arrived", status(line(Kind.PAYOUT, State.DONE), false, cut.copy(claim = "t")))
    }

    @Test
    fun one_that_failed_says_why_and_what_becomes_of_the_money() {
        val failed = line(Kind.PAYOUT, State.FAILED)
        assertEquals(
            "The hub refused. Your money comes back by itself.",
            status(failed, false, payout(steps())),
        )
        assertEquals("The hub refused. Nothing was taken.", status(failed, false, payout(steps(lock = null))))
        val moved = line(Kind.SWAP, State.FAILED)
        assertEquals("The hub refused. Nothing was taken.", status(moved, false, swap(null)))
        assertEquals("The hub refused. Your money comes back by itself.", status(moved, false, swap("l")))
        assertEquals("The hub refused", status(line(Kind.SENT, State.FAILED), false, null))
    }

    @Test
    fun bitcoin_coming_in_counts_its_blocks_down_as_time() {
        val moved = line(Kind.MOVED)
        assertEquals("Confirming, about 10 min", status(line(Kind.ONCHAIN), true, null))
        assertEquals("Waiting for its payment", status(moved, false, deposit(null)))
        assertEquals("Confirming, about 20 min", status(moved, false, deposit(0u)))
        assertEquals("Confirming, about 10 min", status(moved, false, deposit(1u)))
        assertEquals("Almost there", status(moved, false, deposit(2u)))
        assertEquals("Waiting on the hub", status(moved, false, deposit(2u).copy(waiting = true)))
        assertEquals("Confirming, about 10 min", status(moved, false, deposit(1u).copy(waiting = true)))
        assertEquals("In your balance", status(line(Kind.MOVED, State.DONE), false, deposit(2u)))
    }

    @Test
    fun a_move_that_failed_says_where_its_money_is() {
        val failed = line(Kind.MOVED, State.FAILED)
        assertEquals("Not added. Nothing was taken.", status(failed, false, deposit(null)))
        assertEquals("Not added. Your money comes back by itself.", status(failed, false, deposit(1u)))
        assertEquals(
            "Not added. Your money comes back by itself in about 2 hours.",
            status(failed, false, deposit(1u).copy(refundBlocks = 12u)),
        )
        val paid = Onchain(txid = "t", fee = 400u, height = null, confirmations = 1u)
        val back = deposit(1u).copy(pays = 34_600u, payment = paid, refund = "r0", cameBack = 34_502u)
        assertEquals("Came back: 34,502 sat (498 sat in network fees)", status(failed, false, back))
        assertEquals("Came back: 34,502 sat", status(failed, false, back.copy(pays = 34_502u, payment = null)))
        assertTrue(unsigned(failed))
        assertFalse(unsigned(line(Kind.MOVED)))
    }

    @Test
    fun no_status_names_a_block_a_note_or_a_provider() {
        val all = listOf(
            status(line(Kind.PAYOUT), false, payout(steps())),
            status(line(Kind.PAYOUT, State.FAILED), false, payout(steps())),
            status(line(Kind.SWAP), false, swap("l")),
            status(line(Kind.SWAP, State.DONE), false, swap("l")),
            status(line(Kind.MOVED), false, deposit(0u)),
            status(line(Kind.CONTRACT), false, Details.Contract("https://hub.example", "f")),
            status(line(Kind.CONTRACT, State.DONE), false, Details.Contract("https://hub.example", "f")),
            status(line(Kind.CONTRACT), false, Details.Contract("https://hub.example", null)),
            status(line(Kind.INVOICE), false, Details.Invoice("https://hub.example", null, null, null)),
            status(line(Kind.SENT), false, null),
        )
        for (said in all) {
            for (word in listOf("block", "note", "provider", "contract", "Licash")) {
                assertFalse("$said: $word", said.contains(word, ignoreCase = true))
            }
        }
    }

    @Test
    fun a_payout_to_finish_asks_for_the_app_in_time_not_blocks() {
        val under = line(Kind.PAYOUT)
        assertEquals("Open the app within 17 hours to finish it", needs(under, steps(), developer = false))
        assertEquals(
            "Open the app within 17 hours to finish it (block 1000)",
            needs(under, steps(), developer = true),
        )
        assertEquals("Keep the app open to finish it", needs(under, steps(tip = 0u), developer = false))
        assertEquals(
            "Too late to finish: your money comes back by itself",
            needs(under, steps(tip = 1_001u), developer = false),
        )
        // Nothing asked once sent, once over, or with no time to run out.
        assertNull(needs(under, steps(claim = "t"), developer = false))
        assertNull(needs(line(Kind.PAYOUT, State.DONE), steps(), developer = false))
        assertNull(needs(under, steps(claimBy = null), developer = false))
    }

    @Test
    fun the_history_names_a_line_in_a_word_or_two() {
        assertEquals("Arriving", title(line(Kind.ONCHAIN), coming = true))
        assertEquals("Contract", title(line(Kind.CONTRACT), coming = false))
        assertEquals("Sent onchain", title(line(Kind.PAYOUT), coming = false))
        assertEquals("Sent onchain", title(line(Kind.SENT_ONCHAIN), coming = false))
        assertTrue(paid(line(Kind.SENT_ONCHAIN)))
        assertEquals("From onchain", title(line(Kind.MOVED), coming = false))
        // Her part of the coin a contract took, back as notes: no line of its own any more, and not a payment from anyone.
        assertEquals("From onchain", title(line(Kind.FUNDED), coming = false))
        assertFalse(paid(line(Kind.FUNDED)))
        assertEquals("Refreshing your balance", title(line(Kind.REFRESHED), coming = false))
        // An amount paid to itself was asked for: it costs its fee, and pays out.
        assertEquals("Paid to yourself", title(line(Kind.SENT_TO_SELF), coming = false))
        assertTrue(paid(line(Kind.SENT_TO_SELF)))
        assertTrue(costOnly(line(Kind.SENT_TO_SELF)) && costOnly(line(Kind.REFRESHED)) && !costOnly(line(Kind.SENT)))
    }

    @Test
    fun a_hub_backup_is_named_paid_out_and_costs_its_fee_only() {
        assertEquals("Hub backup", title(line(Kind.HUB_BACKUP), coming = false))
        assertTrue(paid(line(Kind.HUB_BACKUP)))
        assertTrue(costOnly(line(Kind.HUB_BACKUP)))
    }

    @Test
    fun a_bearer_note_is_named_and_paid_out_waiting_or_not() {
        assertEquals("Bearer note, waiting", title(line(Kind.BEARER, State.PENDING), coming = false))
        assertEquals("Bearer note", title(line(Kind.BEARER, State.DONE), coming = false))
        assertEquals("Bearer note", title(line(Kind.BEARER, State.FAILED), coming = false))
        assertTrue(paid(line(Kind.BEARER)))
    }

    @Test
    fun a_protection_being_set_up_says_so_then_confirming_or_why_it_failed() {
        val opening = Details.Contract("https://hub.example", funding = null)
        assertEquals("Being set up", status(line(Kind.CONTRACT), false, opening))
        val signed = Details.Contract("https://hub.example", funding = "f")
        assertEquals("Confirming, about 10 min", status(line(Kind.CONTRACT), false, signed))
        assertEquals("The hub refused. Nothing was taken.", status(line(Kind.CONTRACT, State.FAILED), false, opening))
        // Its funding signed, or never to confirm: why alone.
        assertEquals("The hub refused", status(line(Kind.CONTRACT, State.FAILED), false, signed))
    }

    @Test
    fun a_contract_closed_is_money_back_not_a_payment() {
        // Its money back is said as such, on its way too, and paid in, not out.
        assertEquals("Contract closed", title(line(Kind.CLOSED), coming = false))
        assertEquals("Contract closed", title(line(Kind.CLOSED), coming = true))
        assertFalse(paid(line(Kind.CLOSED)))
        assertTrue(paid(line(Kind.CONTRACT)))
    }

    private fun lightning(provider: String, failure: String?, refundBlocks: UInt? = null) = Details.Lightning(
        hub = "https://hub.example", invoice = "lnbc", preimage = null, failure = failure, provider = provider,
        expiry = 1_200u, refundBlocks = refundBlocks,
    )

    @Test
    fun a_payment_a_swap_provider_did_not_make_waits_for_its_lock_to_expire() {
        val under = line(Kind.LIGHTNING)
        assertEquals("Under way", status(under, false, lightning("https://swaps.example", null, 200u)))
        assertEquals(
            "Not paid. Your money comes back by itself in about 33 hours.",
            status(under, false, lightning("https://swaps.example", "declined", 200u)),
        )
        assertEquals(
            "Not paid. Your money comes back by itself.",
            status(under, false, lightning("https://swaps.example", "declined")),
        )
    }

    @Test
    fun a_line_exported_as_json_is_named_for_its_kind_and_id() {
        assertEquals("licash-sent-1a2b3c4d", exportName(line(Kind.SENT).copy(id = "1a2b3c4d5e6f")))
        // An outpoint's colon left out of the file's name.
        assertEquals("licash-onchain-ab12", exportName(line(Kind.ONCHAIN).copy(id = "ab:12")))
    }

    @Test
    fun a_coin_moving_to_licash_shows_its_steps_from_the_coin_seen_to_added() {
        val marks = { state: State, move: Details.Moved -> moveSteps(state, move).map { it.mark } }
        // Its transaction not seen yet.
        assertEquals(listOf(Mark.NOW, Mark.NEXT, Mark.NEXT), marks(State.PENDING, deposit(null)))
        assertEquals("Waiting for its transaction", moveSteps(State.PENDING, deposit(null))[0].detail)
        // Seen, 1 of 2 blocks: confirming says how far.
        val confirming = moveSteps(State.PENDING, deposit(1u))
        assertEquals(listOf(Mark.DONE, Mark.NOW, Mark.NEXT), confirming.map { it.mark })
        assertEquals("1 of 2", confirming[1].detail)
        // Confirmed: adding.
        assertEquals(listOf(Mark.DONE, Mark.DONE, Mark.NOW), marks(State.PENDING, deposit(2u)))
        assertEquals("Adding to your balance", moveSteps(State.PENDING, deposit(2u))[2].title)
        // Done.
        assertEquals(listOf(Mark.DONE, Mark.DONE, Mark.DONE), marks(State.DONE, deposit(2u)))
        assertEquals("Added to your balance", moveSteps(State.DONE, deposit(2u))[2].title)
    }

    @Test
    fun a_coin_that_did_not_move_says_so_and_is_given_back_if_it_was() {
        val failed = moveSteps(State.FAILED, deposit(1u))
        assertEquals(listOf(Mark.DONE, Mark.NEXT, Mark.FAILED), failed.map { it.mark })
        assertEquals("Not added", failed[2].title)
        val refunded = moveSteps(State.FAILED, deposit(1u).copy(refund = "r0"))
        assertEquals("Given back onchain", refunded[2].title)
        // Never seen: the first step is where it stopped.
        assertEquals(listOf(Mark.FAILED, Mark.NEXT, Mark.FAILED), moveSteps(State.FAILED, deposit(null)).map { it.mark })
    }

    @Test
    fun a_dust_donation_is_a_payment_out_with_no_fee_that_says_it_was_given() {
        val given = line(Kind.DUST_DONATION, State.DONE)
        assertEquals("Dust donation", title(given, coming = false))
        assertTrue(paid(given))
        assertFalse(costOnly(given))
        assertEquals("Donated", status(given, false, Details.Notes("https://hub.example")))
        assertEquals("Under way", status(line(Kind.DUST_DONATION), false, Details.Notes("https://hub.example")))
        assertEquals("The hub refused", status(line(Kind.DUST_DONATION, State.FAILED), false, null))
    }
}
