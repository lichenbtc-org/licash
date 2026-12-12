package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Contract
import org.licash.core.ContractInspection
import org.licash.core.ContractState
import org.licash.core.Rate
import org.licash.core.Notes
import org.licash.core.Recovery
import org.licash.core.RecoveryStage

class CoverTest {
    @Test
    fun a_corrected_recovery_shows_the_actual_sweep_not_the_original_claim() {
        val done = recovery(RecoveryStage.DONE, true, null).copy(corrected = 0uL, received = 2_500uL)
        assertEquals("2,500 sat back onchain", forcing(done, 1_000).says)
    }

    @Test
    fun note_count_counts_the_notes_across_hubs() {
        assertEquals(0uL, noteCount(emptyList()))
        assertEquals(3uL, noteCount(listOf(
            Notes("https://one.example", 64uL, false),
            Notes("https://one.example", 4uL, true),
            Notes("https://two.example", 32uL, false),
        )))
    }

    @Test
    fun a_contract_with_no_reserve_is_found_among_those_running_and_an_unknown_reserve_is_not_none() {
        val none = contract(ContractState.Protecting).copy(reserve = 0uL)
        assertTrue(anyNoReserve(listOf(none)))
        assertFalse(anyNoReserve(listOf(none.copy(state = ContractState.Closed))))
        assertFalse(anyNoReserve(listOf(none.copy(reserve = 25_000uL))))
        assertFalse(anyNoReserve(listOf(none.copy(reserve = null))))
        assertFalse(anyNoReserve(emptyList()))
    }

    private val created = 1_800_000_000L

    private fun contract(state: ContractState, mock: Boolean = true, renewBy: UInt = 1_721u) = Contract(
        id = "c0", hub = "https://hub.example", state = state, mock = mock, cap = 131_071uL, price = 23_000uL, funded = 0uL, fundedReceived = false,
        paidFrom = 33_000uL, protectsUntil = 1_861u, renewBy = renewBy, closesAt = 2_005u, funding = null, createdAt = created,
        coversMsat = 0uL, step = null, transfer = null,
    )

    private val zone = java.time.ZoneOffset.UTC
    private val us = java.util.Locale.US
    private fun cover(contract: Contract, height: Int, blockSecs: UInt = 600u) = cover(contract, height, blockSecs, created, zone, us)

    @Test
    fun a_protection_says_where_it_stands_and_how_long_it_has_in_time() {
        val on = cover(contract(ContractState.Protecting), height = 1_000)
        assertEquals("Protecting", on.stands)
        assertTrue(on.on && on.runs && on.held && !on.failed)
        // 721 blocks to renew by: 5 days of Bitcoin's blocks, and the day they end, in one line.
        assertEquals("5 days left · renew by Jan 20", on.left)
        assertEquals("7 days", on.ends)

        val opening = cover(contract(ContractState.Opening), height = 1_000)
        assertEquals("Setting up", opening.stands)
        assertTrue(opening.runs && !opening.on && !opening.held)

        val confirming = cover(contract(ContractState.Confirming), height = 1_000)
        assertEquals("Confirming", confirming.stands)
        assertTrue(confirming.runs && confirming.held && !confirming.on)
    }

    @Test
    fun the_same_blocks_leave_a_twentieth_of_the_time_on_mutinynet() {
        // 721 blocks to renew by: 5 days at 10 minutes a block, 6 hours at 30 seconds (the close, 1 005, 8).
        val on = cover(contract(ContractState.Protecting), height = 1_000, blockSecs = 30u)
        assertEquals("6 hours left · renew by Jan 15", on.left)
        assertEquals("8 hours", on.ends)
    }

    @Test
    fun a_genuine_one_is_live_never_protecting() {
        val live = cover(contract(ContractState.Protecting, mock = false), height = 1_000)
        assertEquals("Live", live.stands)
        assertTrue(live.on)
    }

    @Test
    fun one_past_protecting_has_nothing_left_but_still_ends() {
        val ending = cover(contract(ContractState.Ending), height = 1_900)
        assertEquals("Ending", ending.stands)
        assertTrue(ending.held && !ending.runs && !ending.on)
        // Its reserve comes back with the close: said as a day.
        assertEquals("Reserve back around Jan 16", ending.left)
        assertEquals("18 hours", ending.ends)

        val ended = cover(contract(ContractState.Closed), height = 2_100)
        assertEquals("Ended", ended.stands)
        assertFalse(ended.held)
        assertNull(ended.left)
        assertNull(ended.ends)

        val failed = cover(contract(ContractState.Failed("the hub refused")), height = 1_000)
        assertEquals("Failed", failed.stands)
        assertTrue(failed.failed && !failed.held && !failed.runs)
        assertNull(failed.ends)
    }

    @Test
    fun an_ending_contract_says_what_it_holds_is_unprotected_or_that_the_reserve_returns() {
        assertTrue(endedSays(185_679uL).contains("cash out"))
        assertTrue(endedSays(185_679uL).contains("not protected"))
        assertEquals("Its protection has ended. Your reserve comes back by itself.", endedSays(0uL))
        for (said in listOf(endedSays(1uL), endedSays(0uL))) {
            for (word in listOf("fold", "force", "claim")) assertFalse(word, said.contains(word))
        }
    }

    @Test
    fun no_time_is_said_while_the_height_is_unknown() {
        val on = cover(contract(ContractState.Protecting), height = 0)
        assertNull(on.left)
        assertNull(on.ends)
    }

    @Test
    fun ended_and_long_failed_ones_are_left_out_of_sight() {
        assertTrue(shown(contract(ContractState.Protecting), created + 1_000_000))
        assertTrue(shown(contract(ContractState.Ending), created + 1_000_000))
        assertFalse(shown(contract(ContractState.Closed), created))
        assertTrue(shown(contract(ContractState.Failed("no")), created + 86_399))
        assertFalse(shown(contract(ContractState.Failed("no")), created + 86_400))
    }

    @Test
    fun a_hub_is_named_by_its_host_an_onion_one_cut_short() {
        assertEquals("hub.example", name("https://hub.example"))
        assertEquals("127.0.0.1:38338", name("http://127.0.0.1:38338"))
        val onion = "abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx"
        assertEquals("abcdefgh….onion", name("http://$onion.onion"))
        assertEquals("abcdefgh….onion:8080", name("http://$onion.onion:8080"))
        assertEquals("short.onion", name("http://short.onion"))
    }

    @Test
    fun a_fee_is_said_as_short_as_it_can_be() {
        assertEquals("None", charge(Rate(0uL, 0uL)))
        // The base in msat.
        assertEquals("10 sat", charge(Rate(10_000uL, 0uL)))
        assertEquals("0.5%", charge(Rate(0uL, 5_000uL)))
        assertEquals("10 sat + 0.5%", charge(Rate(10_000uL, 5_000uL)))
        assertEquals("0.1 sat + 0.01%", charge(Rate(100uL, 100uL)))
    }

    private fun recovery(stage: RecoveryStage, irrevocable: Boolean = false, nextAt: UInt? = 1_144u) = Recovery(
        id = "c0", stage = stage, irrevocable = irrevocable, claimed = 3_000uL, notes = 7u, request = null,
        publication = null, timeout = null, sweep = null, nextAt = nextAt, error = null,
    )

    @Test
    fun a_forced_close_says_where_it_stands_and_may_be_given_up_only_while_claimed() {
        val claimed = forcing(recovery(RecoveryStage.CLAIMED), height = 1_000)
        assertEquals("Forcing closed", claimed.stands)
        assertEquals("Final in 24 hours: it can be given up until then", claimed.says)
        assertTrue(claimed.revocable && !claimed.failed)
        // Final already: claimed, not to be given up.
        assertFalse(forcing(recovery(RecoveryStage.CLAIMED, irrevocable = true), 1_000).revocable)
        val requested = forcing(recovery(RecoveryStage.REQUESTED, irrevocable = true), 1_000)
        assertEquals("The hub has 24 hours to answer", requested.says)
        assertFalse(requested.revocable)
        // The chain's height unknown: no wait said.
        assertNull(forcing(recovery(RecoveryStage.CLAIMED), height = 0).says)
        assertEquals("3,000 sat back onchain", forcing(recovery(RecoveryStage.DONE, true, null), 1_000).says)
        assertTrue(forcing(recovery(RecoveryStage.LOST, true), 1_000).failed)
        // Closed with the hub, its fold awaited: signed, so not to be given up.
        val closing = forcing(recovery(RecoveryStage.FOLDING, irrevocable = true), 1_000)
        assertEquals("Closing with the hub", closing.stands)
        assertFalse(closing.revocable || closing.failed)
        // Its reserve comes back with it only if it holds one of hers: none says her coins carry it on, not known says as with one.
        val withReserve = "Waiting for the hub. Back onchain once it confirms"
        assertEquals(withReserve, closing.says)
        assertEquals(withReserve, forcing(recovery(RecoveryStage.FOLDING, irrevocable = true).copy(reserve = 25_000uL), 1_000).says)
        val none = forcing(recovery(RecoveryStage.FOLDING, irrevocable = true).copy(reserve = 0uL), 1_000).says!!
        assertFalse(none, none.contains("and reserve"))
        assertTrue(none, none.contains("coins of yours onchain"))
    }

    @Test
    fun canceling_requires_an_unsigned_claim_and_never_a_later_stage() {
        for (stage in RecoveryStage.entries) {
            assertEquals(stage == RecoveryStage.CLAIMED, forcing(recovery(stage), 0).revocable)
            assertFalse(forcing(recovery(stage, irrevocable = true), 0).revocable)
        }
    }

    @Test
    fun a_forced_close_the_hub_answered_awaits_the_hubs_proof_by_its_deadline() {
        val answered = recovery(RecoveryStage.ANSWERED, irrevocable = true, nextAt = null)
        assertEquals("The hub answered", forcing(answered, 1_000).says)
        assertFalse(forcing(answered, 1_000).failed)
        val owed = answered.copy(deadline = 1_144u, corrected = 1_000uL)
        assertEquals("Answered", forcing(owed, 1_000).stands)
        assertEquals(
            "The hub says 1,000 sat is owed: it must prove so within 24 hours, or you are paid your claim",
            forcing(owed, 1_000).says,
        )
        val asserted = forcing(recovery(RecoveryStage.ASSERTED, true).copy(corrected = 1_000uL), 1_000)
        assertEquals("The hub says 1,000 sat is owed: paid in 24 hours", asserted.says)
        assertEquals("Challenging", forcing(recovery(RecoveryStage.CHALLENGING, true), 1_000).stands)
        assertEquals("Back onchain in 24 hours", forcing(recovery(RecoveryStage.PAID, true), 1_000).says)
    }

    @Test
    fun a_payment_link_says_its_amount_in_bitcoin() {
        assertEquals("0.00033000", btc(33_000uL))
        assertEquals("1.00000001", btc(100_000_001uL))
    }

    @Test
    fun a_vaults_lock_is_said_as_past_once_it_ended_and_its_claim_limit_only_when_less_than_its_pool() {
        assertEquals("Locked onchain", lockedLabel(ended = false))
        assertEquals("Was locked onchain", lockedLabel(ended = true))
        val signed = ContractInspection(
            "bc1p...", 310_000uL, 225_000uL, 25_000uL, 60_000uL, 225_000u, 32u, "keyset", 1u, "program",
        )
        // The claim limit is the pool: said once, as the pool.
        assertFalse(claimApart(signed))
        assertTrue(claimApart(signed.copy(claimLimit = 131_071u)))
    }

    @Test
    fun each_part_of_a_lock_has_a_bar_sized_against_the_largest() {
        assertEquals(1f, splitFraction(225_000uL, 225_000uL))
        assertEquals(0.1f, splitFraction(22_500uL, 225_000uL), 0.0001f)
        // A sliver while there is any, nothing for none.
        assertEquals(0.02f, splitFraction(1uL, 225_000uL))
        assertEquals(0f, splitFraction(0uL, 225_000uL))
        assertEquals(0f, splitFraction(0uL, 0uL))
    }

    @Test
    fun closing_says_what_it_brings_and_only_a_reserve_that_exists_comes_back() {
        assertEquals("You get about 3,000 sat onchain, in one transaction.", closeGets(3_000uL, 25_000uL))
        assertEquals("You get your reserve of 25,000 sat back onchain.", closeGets(0uL, 25_000uL))
        assertEquals("Nothing comes back: you hold nothing there and have no reserve in this contract.", closeGets(0uL, 0uL))
        assertEquals("Any reserve of yours in the contract comes back onchain.", closeGets(0uL, null))
        assertEquals(
            "Hub pays you what you hold there, up to 4,096 sat, in one transaction. " +
                "Your reserve of 25,000 sat comes back to you. It protects nothing from then on. " +
                "Otherwise it ends by itself in 3 days.",
            closeMeans("Hub", 4_096uL, 3_000uL, "3 days", 25_000uL),
        )
        assertEquals(
            "You hold nothing at Hub, so it pays you nothing. This contract holds no reserve of yours. It protects nothing from then on.",
            closeMeans("Hub", 4_096uL, 0uL, null, 0uL),
        )
        assertEquals(
            "Hub pays you what you hold there, up to 4,096 sat, in one transaction. " +
                "Any reserve of yours in the contract comes back to you. It protects nothing from then on.",
            closeMeans("Hub", 4_096uL, 3_000uL, null),
        )
        assertEquals("The hub pays you onchain itself: no swap provider is needed.", CLOSE_NO_SWAP)
    }

    @Test
    fun a_vaults_payout_terms_are_said_if_its_host_sends_them() {
        val signed = ContractInspection(
            "bc1p...", 310_000uL, 225_000uL, 25_000uL, 60_000uL, 225_000u, 32u, "keyset", 1u, "program",
        )
        val all = signed.copy(payoutUnit = 1uL, smallestOutput = 512uL)
        assertEquals(512uL, all.smallestOutput)
        // An older host's record carries no payout terms: none are said.
        assertEquals(0uL, signed.payoutUnit)
    }
}
