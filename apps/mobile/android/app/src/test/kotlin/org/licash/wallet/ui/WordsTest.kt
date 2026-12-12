package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.State
import org.licash.core.Activity
import org.licash.core.Balance
import org.licash.core.Contract
import org.licash.core.ContractState
import org.licash.core.Kind
import org.licash.core.OpeningStep
import org.licash.core.Transfer
import org.licash.wallet.total

class WordsTest {
    /** Notes in msat, as they count, and coins on Bitcoin in sat. */
    private fun balance(notes: ULong = 0uL, onchain: ULong = 0uL, covered: ULong = 0uL, pending: ULong = 0uL) =
        Balance(
            notesMsat = notes, notesPendingMsat = pending, onchain = onchain, moving = 0uL, kept = onchain, opening = 0uL,
            coveredMsat = covered,
        )

    @Test
    fun a_payment_with_too_little_is_sent_where_its_bitcoin_or_nothing_is() {
        // A contract offered comes first, as before: too little, or nothing held, whatever else failed.
        assertEquals(Lack.OFFER, lack(insufficient = true, noHub = false, notes = 5uL, bitcoin = 0uL, offered = true))
        assertEquals(Lack.OFFER, lack(insufficient = false, noHub = false, notes = 0uL, bitcoin = 9uL, offered = true))
        // No offer, nothing in notes, too little: bitcoin held or coming is where to look, else receive first.
        assertEquals(Lack.BITCOIN, lack(insufficient = false, noHub = true, notes = 0uL, bitcoin = 100uL, offered = false))
        assertEquals(Lack.NOTHING, lack(insufficient = false, noHub = true, notes = 0uL, bitcoin = 0uL, offered = false))
        assertEquals(Lack.NOTHING, lack(insufficient = true, noHub = false, notes = 0uL, bitcoin = 0uL, offered = false))
        // Notes held somewhere else, or a failure that is not about a balance: said as it is.
        assertEquals(Lack.OTHER, lack(insufficient = false, noHub = true, notes = 40uL, bitcoin = 100uL, offered = false))
        assertEquals(Lack.OTHER, lack(insufficient = true, noHub = false, notes = 40uL, bitcoin = 0uL, offered = false))
        assertEquals(Lack.OTHER, lack(insufficient = false, noHub = false, notes = 0uL, bitcoin = 100uL, offered = false))
        // Too little in notes, bitcoin held besides: adding it mends that, notes held or not.
        assertEquals(Lack.BITCOIN, lack(insufficient = true, noHub = false, notes = 21_000uL, bitcoin = 110_000uL, offered = false))
    }

    @Test
    fun a_coin_on_bitcoin_is_added_at_once_unless_it_is_still_on_its_way() {
        assertTrue(addable(balance(onchain = 10_000uL), opening = false))
        // Being added already, paying for protection, or not on Bitcoin yet: only waited for.
        assertFalse(addable(balance(onchain = 10_000uL).copy(moving = 5_000uL), opening = false))
        assertFalse(addable(balance(onchain = 10_000uL), opening = true))
        assertFalse(addable(balance(), opening = false))
        assertTrue(addFirst(addable = false, offered = true).contains("on its way"))
        assertFalse(addFirst(addable = true, offered = false).contains("protect it first"))
        // A contract is the way in: nothing about moving a coin without one.
        assertTrue(addFirst(addable = true, offered = true).contains("Open a contract"))
        assertFalse(addFirst(addable = true, offered = true).contains("More"))
        assertEquals(
            "You pay from your balance. Open a contract with a coin of yours to use it here.",
            addFirst(addable = true, offered = false),
        )
        assertEquals("Not enough in your balance", notEnough(1uL))
        assertEquals("Your bitcoin isn't in Licash yet", notEnough(0uL))
    }

    @Test
    fun a_payment_says_the_contact_it_went_to_or_came_from() {
        assertEquals("To Bob", counterpart(Kind.SENT, "Bob"))
        assertEquals("From Alice", counterpart(Kind.RECEIVED, "Alice"))
        assertNull(counterpart(Kind.SENT, null))
    }

    @Test
    fun home_never_says_protected_while_protection_is_being_set_up() {
        val held = balance(notes = 10_000_000uL, covered = 10_000_000uL)
        assertEquals(protection(held), homeProtection(held, opening = false))
        assertNull(homeProtection(held, opening = true))
    }

    @Test
    fun home_says_cover_only_against_the_notes_available_in_licash() {
        // 10,000 sat available, 4,000 covered; 3,000 pending, 50,000 onchain and 25,000 in reserve are not part of it.
        val held = balance(notes = 10_000_000uL, onchain = 50_000uL, covered = 4_000_000uL, pending = 3_000_000uL).copy(reserved = 25_000uL)
        val home = homeProtection(held, opening = false)!!
        assertEquals(4_000_000uL, home.protected)
        assertEquals(6_000_000uL, home.open)
        assertEquals(0uL, home.reserved)
        assertEquals(10_000_000uL, home.total)
        assertEquals("40% protected", home.label)
        // A cover reported beyond the notes available is no more than those.
        val over = homeProtection(balance(notes = 1_000_000uL, covered = 4_000_000uL, pending = 9_000_000uL), opening = false)!!
        assertEquals(1_000_000uL, over.protected)
        assertEquals(0uL, over.open)
        assertEquals("Protected", over.label)
        // Pending notes alone: nothing available, nothing to say.
        assertNull(homeProtection(balance(pending = 5_000_000uL, covered = 5_000_000uL), opening = false)?.label)
    }

    @Test
    fun home_never_counts_what_is_not_protected_under_the_least_payout_as_covered() {
        val almost = homeProtection(balance(notes = 8_000_000uL, covered = 7_489_000uL), opening = false)!!
        assertEquals(7_489_000uL, almost.protected)
        assertEquals(511_000uL, almost.open)
        assertEquals(0uL, almost.exposed)
        assertEquals("Protected", almost.label)
        val least = homeProtection(balance(notes = 8_000_000uL, covered = 7_488_000uL), opening = false)!!
        assertEquals(7_488_000uL, least.protected)
        assertEquals("94% protected", least.label)
        // Nothing covered: any amount is said not protected, never covered.
        val none = homeProtection(balance(notes = 300_000uL), opening = false)!!
        assertEquals(0uL, none.protected)
        assertEquals("Not protected", none.label)
    }

    @Test
    fun home_says_held_onchain_for_bitcoin_alone_and_nothing_for_an_empty_wallet() {
        val only = homeProtection(balance(onchain = 500_000uL), opening = false)!!
        assertEquals(HELD_ONCHAIN, only.label)
        assertEquals(0uL, only.total)
        assertNull(homeProtection(balance(), opening = false)?.label)
        // Any note in Licash: its own cover is said, not bitcoin held.
        assertEquals("Not protected", homeProtection(balance(notes = 500_000uL, onchain = 500_000uL), opening = false)?.label)
        // A contract being opened: Home says that instead.
        assertNull(homeProtection(balance(onchain = 500_000uL), opening = true))
    }

    @Test
    fun bitcoin_paid_to_the_wallet_with_nothing_done_about_it_is_said_waiting() {
        // Paid on Bitcoin, no offer for it, nothing under way: waiting, less what the wallet keeps on purpose.
        assertEquals(10_000uL, waiting(balance(onchain = 10_000uL).copy(kept = 0uL), offered = false, opening = false))
        assertEquals(6_000uL, waiting(balance(onchain = 10_000uL).copy(kept = 4_000uL), offered = false, opening = false))
        // Its own change and payouts only, an offer, a protection being set up or a move under way: nothing to say.
        assertNull(waiting(balance(onchain = 10_000uL), offered = false, opening = false))
        assertNull(waiting(balance(onchain = 10_000uL).copy(kept = 0uL), offered = true, opening = false))
        assertNull(waiting(balance(onchain = 10_000uL).copy(kept = 0uL), offered = false, opening = true))
        assertNull(waiting(balance(onchain = 10_000uL).copy(kept = 0uL, moving = 5_000uL), offered = false, opening = false))
        assertNull(waiting(balance(), offered = false, opening = false))
        // Until the wallet looked for an offer for the coin, no card says none is offered.
        assertNull(waiting(balance(onchain = 10_000uL).copy(kept = 0uL), offered = false, opening = false, looked = false))
    }

    @Test
    fun nothing_held_says_nothing_of_protection() {
        val none = protection(balance())
        assertNull(none.shield)
        assertNull(none.label)
        assertEquals(0, none.percent)
    }

    @Test
    fun what_is_on_bitcoin_or_covered_is_protected_and_the_rest_is_not() {
        val p = protection(balance(notes = 100_000_000uL, onchain = 10_000uL, covered = 4_096_000uL, pending = 9_294_000uL))
        assertEquals(14_096_000uL, p.protected)
        assertEquals(105_198_000uL, p.open)
        assertEquals(119_294_000uL, p.total)
        assertEquals(Shield.SOME, p.shield)
        assertEquals("12% protected", p.label)
    }

    @Test
    fun all_or_none_is_said_in_a_word_not_a_number() {
        val all = protection(balance(notes = 4_000_000uL, onchain = 1_000uL, covered = 4_000_000uL))
        assertEquals(Shield.ALL, all.shield)
        assertEquals("Protected", all.label)
        val none = protection(balance(notes = 4_000_000uL))
        assertEquals(Shield.NONE, none.shield)
        assertEquals("Not protected", none.label)
    }

    @Test
    fun a_share_is_never_rounded_to_all_or_none() {
        assertEquals(1, protection(balance(notes = 1_000_000_000uL, onchain = 1uL)).percent)
        assertEquals(99, protection(balance(notes = 512_000uL, onchain = 1_000_000uL)).percent)
        assertEquals(50, protection(balance(notes = 600_000uL, onchain = 600uL)).percent)
    }

    @Test
    fun bitcoin_onchain_and_nothing_in_licash_is_held_onchain_not_protected() {
        val only = protection(balance(onchain = 500_000uL))
        assertTrue(only.onchainOnly)
        assertEquals("Held onchain", only.label)
        assertEquals(HELD_ONCHAIN, only.label)
        // Any note, cover, contract being opened or reserve in Licash: today's words.
        assertEquals("Protected", protection(balance(notes = 500uL, onchain = 1uL)).label)
        assertEquals("99% protected", protection(balance(pending = 5_000_000uL, onchain = 500_000uL)).label)
        assertEquals("Protected", protection(balance(notes = 5_000_000uL, covered = 5_000_000uL, onchain = 500_000uL)).label)
        assertEquals("Protected", protection(balance(onchain = 500_000uL).copy(opening = 1_000uL)).label)
        assertEquals("Protected", protection(balance(onchain = 500_000uL).copy(reserved = 1_000uL)).label)
        // Nothing onchain: nothing to say of it, or the reserve and opening alone are protected.
        assertEquals("Protected", protection(balance().copy(opening = 1_000uL)).label)
        assertNull(protection(balance()).label)
    }

    @Test
    fun less_than_the_least_payout_on_credit_beside_what_is_protected_is_not_said_unprotected() {
        // 105,898 sat on Bitcoin and 0.313 sat in notes: protected, not 99%, as a hub's page says it.
        val held = protection(balance(notes = 313uL, onchain = 105_898uL))
        assertEquals(313uL, held.open)
        assertEquals(0uL, held.exposed)
        assertEquals(Shield.ALL, held.shield)
        assertEquals("Protected", held.label)
        assertEquals(100, held.percent)
        // A whole sat, or up to 511: the same, no claim on Bitcoin pays under 512.
        assertEquals("Protected", protection(balance(notes = 1_000uL, onchain = 1_000_000uL)).label)
        val under = protection(balance(notes = 511_000uL, onchain = 1_000_000uL))
        assertEquals(0uL, under.exposed)
        assertEquals("Protected", under.label)
        // The least payout on credit is said, however small a share: never rounded to all.
        val least = protection(balance(notes = 512_000uL, onchain = 1_000_000uL))
        assertEquals(512_000uL, least.exposed)
        assertEquals("99% protected", least.label)
        // Nothing protected: any amount is not protected, said so.
        assertEquals("Not protected", protection(balance(notes = 313uL)).label)
        assertEquals("Not protected", protection(balance(notes = 511_000uL)).label)
    }

    @Test
    fun a_reserve_in_a_contract_is_in_the_balance_and_protected_but_apart() {
        // 10,000 sat in notes, 5,000 of them on credit; 25,000 sat in reserve.
        val held = balance(notes = 10_000_000uL, covered = 5_000_000uL).copy(reserved = 25_000uL)
        assertEquals(35_000_000uL, held.total)
        val p = protection(held)
        assertEquals(30_000_000uL, p.protected)
        assertEquals(5_000_000uL, p.open)
        assertEquals(25_000_000uL, p.reserved)
        assertEquals("86% protected", p.label)
        assertEquals(1f / 6f, p.ownShare, 1e-6f)
        // Apart from what is on Bitcoin and what contracts cover where the balance is split.
        assertEquals(SafeSplit(bitcoin = 0uL, contracts = 5_000_000uL, reserved = 25_000_000uL), safeSplit(p, 0uL))
        val onchain = protection(held.copy(onchain = 2_000uL, kept = 2_000uL))
        assertEquals(SafeSplit(2_000_000uL, 5_000_000uL, 25_000_000uL), safeSplit(onchain, 2_000_000uL))
        // None held: all of what is protected its own.
        val none = protection(balance(notes = 1_000_000uL, covered = 1_000_000uL))
        assertEquals(1f, none.ownShare)
        assertEquals(0f, protection(balance(notes = 1_000_000uL)).ownShare)
    }

    @Test
    fun a_payment_short_of_funds_says_the_reserve_held_is_not_to_spend() {
        assertEquals(
            "Your balance counts 25,000 sat in reserve, which can't be spent until its contract ends.",
            heldBack(insufficient = true, reserved = 25_000uL),
        )
        assertNull(heldBack(insufficient = true, reserved = 0uL))
        assertNull(heldBack(insufficient = false, reserved = 25_000uL))
    }

    @Test
    fun covering_more_than_is_held_protects_no_more_than_is_held() {
        val p = protection(balance(notes = 1_000_000uL, covered = 4_096_000uL))
        assertEquals(1_000_000uL, p.protected)
        assertEquals(0uL, p.open)
        assertEquals(Shield.ALL, p.shield)
    }

    @Test
    fun blocks_are_told_as_time_never_as_heights() {
        assertEquals("now", span(0))
        assertEquals("now", span(-3))
        assertEquals("10 min", span(1))
        assertEquals("50 min", span(5))
        assertEquals("1 hour", span(6))
        assertEquals("2 hours", span(12))
        assertEquals("24 hours", span(144))
        assertEquals("6 days", span(861))
        assertEquals("7 days", span(1_001))
    }

    @Test
    fun blocks_are_told_in_the_time_of_their_network() {
        // Mutinynet's take 30 seconds: the same blocks, a twentieth of the time.
        assertEquals("now", span(0, 30u))
        assertEquals("30 sec", span(1, 30u))
        assertEquals("5 min", span(10, 30u))
        assertEquals("1 hour", span(144, 30u))
        assertEquals("24 hours", span(2_880, 30u))
        assertEquals("3 days", span(8_640, 30u))
        assertEquals("10 min", span(1, 600u))
        assertEquals("33 hours", span(200, 600u))
        assertEquals(
            "If the provider declines or fails the payment, your sats come back by themselves, in about 2 hours.",
            refundWait(200u, 30u),
        )
    }

    @Test
    fun a_day_is_said_as_short_as_today_lets_it() {
        val zone = java.time.ZoneId.of("UTC")
        val us = java.util.Locale.US
        // 2026-11-15 12:00 UTC.
        val now = 1_794_744_000L
        // Narrow or plain, the space before PM is the JDK's to choose.
        assertEquals("11:00 AM", day(now - 3_600, now, zone, us).replace('\u202f', ' '))
        assertEquals("Yesterday", day(now - 86_400, now, zone, us))
        assertEquals("Nov 13", day(now - 2 * 86_400, now, zone, us))
        assertEquals("Dec 31, 2025", day(1_767_182_400L, now, zone, us))
    }

    @Test
    fun a_timelock_says_its_block_when_it_comes_and_how_long_until_then() {
        val zone = java.time.ZoneId.of("UTC")
        val us = java.util.Locale.US
        // 2026-11-15 12:00 UTC.
        val now = 1_794_744_000L
        fun said(height: UInt, tip: Int, secs: UInt = 600u) = atBlock(height, tip, secs, now, zone, us).replace('\u202f', ' ')
        // 144 blocks of 10 minutes: a day from now.
        assertEquals("Block 900,144 · about Nov 16, 12:00 PM · in 24 hours", said(900_144u, 900_000))
        // Mutinynet's 30 s blocks: the same blocks, a twentieth of the time.
        assertEquals("Block 900,144 · about Nov 15, 1:12 PM · in 1 hour", said(900_144u, 900_000, 30u))
        // Into another year: said with it.
        assertEquals("Block 908,000 · about Jan 10, 2027, 1:20 AM · in 56 days", said(908_000u, 900_000))
        // Reached, or the tip not known yet.
        assertEquals("Block 900,000 · passed", said(900_000u, 900_000))
        assertEquals("Block 899,000 · passed", said(899_000u, 900_000))
        assertEquals("Block 900,144", said(900_144u, 0))
    }

    @Test
    fun a_timelock_says_its_day_to_everyone_once_it_is_still_to_come() {
        val zone = java.time.ZoneId.of("UTC")
        val us = java.util.Locale.US
        val now = 1_794_744_000L
        assertEquals("Nov 16", blockDay(900_144u, 900_000, 600u, now, zone, us))
        assertEquals("Jan 10, 2027", blockDay(908_000u, 900_000, 600u, now, zone, us))
        // Reached, or the tip not known yet: no day to say.
        assertNull(blockDay(900_000u, 900_000, 600u, now, zone, us))
        assertNull(blockDay(900_144u, 0, 600u, now, zone, us))
    }

    @Test
    fun paying_through_a_provider_says_how_long_its_sats_may_wait() {
        assertEquals(
            "If the provider declines or fails the payment, your sats come back by themselves, in about 33 hours.",
            refundWait(200u),
        )
        assertEquals("Not paid. Your money comes back by itself in about 2 hours.", notPaid(12u))
    }

    @Test
    fun a_setup_preparing_says_what_it_does_with_no_counter() {
        assertEquals("45 s", ticking(45uL))
        assertEquals("2 min 05 s", ticking(125uL))
        assertEquals("Preparing the contract", setupSays(OpeningStep.Preparing(125uL)))
        assertEquals("Preparing the contract", preparingSays(OpeningStep.Preparing(12uL)))
        assertFalse(setupSays(OpeningStep.Preparing(12uL)).contains("min"))
    }

    @Test
    fun a_setup_preparing_says_how_many_parts_are_done_where_they_are_counted() {
        assertEquals("Preparing the contract: 3 of 78 parts", preparingSays(OpeningStep.Preparing(12uL, 3u, 78u)))
        assertEquals("Preparing the contract: 0 of 78 parts", preparingSays(OpeningStep.Preparing(1uL, 0u, 78u)))
        assertEquals("Preparing the contract: finishing", preparingSays(OpeningStep.Preparing(90uL, 78u, 78u)))
    }

    @Test
    fun a_setup_says_the_time_left_the_core_estimated_never_zero() {
        assertEquals("About 15 min left", timeLeft(900uL))
        assertEquals("About 1 min left", timeLeft(60uL))
        assertEquals("About 2 min left", timeLeft(90uL))
        assertEquals("Less than a minute left", timeLeft(59uL))
        assertEquals("Less than a minute left", timeLeft(0uL))
        assertEquals("About 89 min left", timeLeft(89uL * 60uL))
        assertEquals("About 2 hours left", timeLeft(90uL * 60uL))
        assertEquals("About 3 hours left", timeLeft(3uL * 3600uL))
    }

    @Test
    fun a_setup_bar_is_the_cores_progress() {
        val c = Contract(
            id = "c0", hub = "https://hub.example", state = ContractState.Opening, mock = false, cap = 131_071uL, price = 1_000uL,
            funded = 0uL, fundedReceived = false, paidFrom = 50_000uL, protectsUntil = 2_000u, closesAt = 2_100u,
            funding = null, createdAt = 0L, coversMsat = 0uL, step = null, transfer = null,
        )
        assertEquals(0f, openingBar(c), 0f)
        assertEquals(0.25f, openingBar(c.copy(progress = 250u)), 1e-6f)
        assertEquals(1f, openingBar(c.copy(progress = 5_000u)), 0f)
    }

    @Test
    fun a_funding_waiting_past_a_block_says_any_minute_not_a_figure() {
        val c = Contract(
            id = "c0", hub = "https://hub.example", state = ContractState.Confirming, mock = false, cap = 131_071uL, price = 1_000uL,
            funded = 0uL, fundedReceived = false, paidFrom = 50_000uL, protectsUntil = 2_000u, closesAt = 2_100u,
            funding = null, createdAt = 0L, coversMsat = 0uL, step = null, transfer = null, secondsLeft = 1uL,
        )
        assertEquals("Less than a minute left", timeLeft(c))
        assertEquals("Waiting for Bitcoin, any minute", timeLeft(c.copy(overdue = true)))
    }

    @Test
    fun a_setup_says_how_much_it_sent_and_how_fast_for_advanced_mode() {
        assertEquals("0.0 MB of about 100 MB", transferred(Transfer(0uL, 0uL, 100_100_000uL, true)))
        assertEquals("12 MB of about 100 MB · 1.5 MB/s", transferred(Transfer(12_000_000uL, 8uL, 100_100_000uL, true)))
        assertEquals("1.0 MB of about 100 MB · 0.1 MB/s", transferred(Transfer(1_000_000uL, 10uL, 100_100_000uL, true)))
        assertEquals("0.1 MB of about 250 MB · 2 kB/s", transferred(Transfer(100_000uL, 48uL, 250_000_000uL, true)))
        // The core's guess, ten instances: no knowledge, so no size.
        val guess = Transfer(5_000_000uL, 10uL, 251_000_000uL, false)
        assertFalse(sized(guess))
        assertEquals("5.0 MB sent · 0.5 MB/s", transferred(guess))
        // While the wallet prepares the contract itself, its slow start says nothing of the network.
        assertEquals("0.1 MB of about 250 MB", transferred(Transfer(100_000uL, 48uL, 250_000_000uL, true), busy = true))
        assertEquals("120 MB of about 100 MB · 12 MB/s", transferred(Transfer(120_000_000uL, 10uL, 100_100_000uL, true)))
    }

    @Test
    fun a_setup_names_each_step_and_numbers_them_in_order() {
        assertEquals("Asking the hub", setupSays(OpeningStep.Terms))
        assertEquals("Sending to the hub", setupSays(OpeningStep.Uploading))
        assertEquals("Waiting for Bitcoin", setupSays(OpeningStep.Confirming(0u)))
        assertEquals("Confirming", setupSays(OpeningStep.Confirming(1u)))
        assertEquals(1, stepNumber(OpeningStep.Terms))
        assertEquals(SETUP_STEPS.toInt(), stepNumber(OpeningStep.Confirming(0u)))
    }

    @Test
    fun bitcoin_being_opened_is_told_apart_from_what_is_onchain() {
        // 110,000 onchain and 40,000 on its way into a contract, 160,000 protected.
        val share = Protection(protected = 160_000_000uL, open = 0uL)
        assertEquals(
            SafeSplit(bitcoin = 110_000_000uL, contracts = 10_000_000uL, reserved = 0uL, opening = 40_000_000uL),
            safeSplit(share, 110_000_000uL, 40_000_000uL),
        )
        // Never more than is protected.
        assertEquals(SafeSplit(5uL, 0uL, 0uL, 1uL), safeSplit(Protection(6uL, 0uL), 5uL, 9uL))
        val b = balance(onchain = 110_000uL).copy(moving = 30_000uL, opening = 10_000uL)
        assertEquals("Opening" to 40_000uL, onTheWay(b, opening = true))
        assertEquals("Being added" to 40_000uL, onTheWay(b, opening = false))
        assertNull(onTheWay(balance(onchain = 110_000uL), opening = true))
        assertTrue(settingUpContract(true, emptyList()))
        assertFalse(settingUpContract(false, emptyList()))
    }

    @Test
    fun the_onchain_rows_explain_its_total_and_leave_out_what_holds_nothing() {
        val held = balance(onchain = 139_379uL).copy(openingCoins = 100_000uL, fees = 5_000uL, moving = 3_000uL, opening = 2_000uL)
        assertEquals(
            listOf(
                Triple("In your wallet", 139_379uL, "kept"),
                Triple("Of it, going into your contract", 100_000uL, "into-contract"),
                Triple("Of it, kept for fees", 5_000uL, "fees"),
                Triple("Being added", 3_000uL, "moving"),
                Triple("Change coming back", 2_000uL, "change"),
                Triple("Arriving", 7uL, "coming"),
            ),
            onchainRows(held, 7uL),
        )
        assertEquals(listOf(Triple("In your wallet", 17_400uL, "kept")), onchainRows(balance(onchain = 17_400uL), 0uL))
        assertTrue(onchainRows(balance(), 0uL).isEmpty())
    }

    @Test
    fun what_is_safe_is_told_apart_as_on_bitcoin_and_protected_by_contracts() {
        // 110,000 on Bitcoin, 9,800 in notes no contract covers: nothing by contracts.
        val share = Protection(protected = 110_000uL, open = 9_800uL)
        assertEquals(SafeSplit(bitcoin = 110_000uL, contracts = 0uL), safeSplit(share, 110_000uL))
        // A contract covering notes besides.
        assertEquals(SafeSplit(110_000uL, 50_000uL), safeSplit(Protection(160_000uL, 0uL), 110_000uL))
        // Never more on Bitcoin than what is protected.
        assertEquals(SafeSplit(5uL, 0uL), safeSplit(Protection(5uL, 1uL), 9uL))
    }

    @Test
    fun a_dust_donation_says_whom_it_went_to_from_its_line() {
        fun donation(detail: String, kind: Kind = Kind.DUST_DONATION) =
            Activity("a", kind, State.DONE, 500uL, 0uL, detail, null)
        assertEquals("To hub.example", donatedTo(donation("https://hub.example")))
        assertNull(donatedTo(donation("")))
        assertNull(donatedTo(donation("https://hub.example", Kind.SENT)))
    }
}
