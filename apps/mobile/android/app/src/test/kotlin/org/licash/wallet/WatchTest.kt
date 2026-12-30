package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Contract
import org.licash.core.ContractExit
import org.licash.core.ContractState
import org.licash.core.ExitStep
import org.licash.core.Details
import org.licash.core.Hub
import org.licash.core.Kind
import org.licash.core.LockStep
import org.licash.core.Onchain
import org.licash.core.PayoutSteps
import org.licash.core.Rate
import org.licash.core.Recovery
import org.licash.core.RecoveryStage
import org.licash.core.Scan
import org.licash.core.State
import org.licash.wallet.ui.blockClock

class WatchTest {
    private val now = 1_800_000_000L

    /** A line of `amount` msat. */
    private fun line(kind: Kind, state: State, id: String = "a", amount: ULong = 1_000_000uL, at: Long? = null) =
        Activity(id = id, kind = kind, state = state, amountMsat = amount, feeMsat = 0uL, detail = "the hub refused", at = at)

    private fun steps(coin: String? = "c0", claim: String? = null, claimBy: UInt? = 1_000u, tip: UInt = 900u) =
        PayoutSteps(
            lock = LockStep.LOCKED, lockExpiry = 1_100u, timeout = 1_010u, claimBy = claimBy, coin = coin,
            coinHeight = null, claim = claim, claimHeight = null, depth = 1u, tip = tip,
        )

    private fun payout(steps: PayoutSteps) = Details.Payout(
        hub = "https://hub.example", provider = "https://swaps.example", address = "bc1q", coin = steps.coin,
        claim = steps.claim, failure = null, progress = steps, providerFeeMsat = 0u, claimFee = 0u, lockFeeMsat = 0u,
        quotedAmount = 0uL, quotedClaimFee = 0uL, settlementKnown = false,
    )

    private fun deposit(paid: Boolean) = Details.Moved(
        hub = "https://hub.example", hash = "h", provider = null, pays = null, address = "bc1q",
        payment = if (paid) Onchain(txid = "t", fee = null, height = null, confirmations = 0u) else null,
        depth = null, fundBy = null, timeout = null, refund = null, cameBack = null, refundBlocks = null, waiting = false,
    )

    @Test
    fun catching_up_far_behind_keeps_at_work_out_of_sight_at_once_a_short_one_after_a_while() {
        val synced = ChainStatus(height = 1_000, synced = true, peerHeight = 1_000)
        val hub = Hub(
            url = "https://hub.example", feeBaseMsat = 0uL, feeOutputMsat = 0uL,
            silent = false, mailbox = false, lockFee = Rate(0uL, 0uL), refundFee = Rate(0uL, 0uL),
            contracts = null,
        )
        fun scan(next: UInt) = Scan(from = 0u, next = next, height = 1_000u, tweaks = true, found = 0u, foundValue = 0uL)
        // Caught up: never.
        val caught = Ui(chain = synced, hubs = listOf(hub), scan = scan(1_001u))
        assertFalse(catchUpOutOfSight(caught, CATCH_UP_AFTER_MS))
        // A few blocks behind: only once behind a while.
        val few = caught.copy(scan = scan(990u))
        assertFalse(catchUpOutOfSight(few, 0))
        assertTrue(catchUpOutOfSight(few, CATCH_UP_AFTER_MS))
        // A first start: headers imported, or many to download or look in, at once.
        assertTrue(catchUpOutOfSight(Ui(chain = ChainStatus(importing = 3)), 0))
        assertTrue(catchUpOutOfSight(Ui(chain = ChainStatus(height = 10, peerHeight = 1_000)), 0))
        assertTrue(catchUpOutOfSight(caught.copy(scan = scan(10u)), 0))
        // No hub: the chain is looked in all the same.
        val hubless = Ui(chain = synced, scan = scan(10u).copy(tweaks = false))
        assertTrue(catchUpOutOfSight(hubless, 0))
        assertFalse(catchUpOutOfSight(hubless.copy(scan = scan(1_001u).copy(tweaks = false)), CATCH_UP_AFTER_MS))
        // Unsynced, its peers' height unknown yet: after a while.
        assertFalse(catchUpOutOfSight(Ui(chain = ChainStatus(height = 10)), 0))
    }

    @Test
    fun nothing_under_way_is_not_watched() {
        val ui = Ui(history = listOf(line(Kind.SENT, State.DONE), line(Kind.RECEIVED, State.DONE, "b")))
        assertEquals(Watch.NONE, watchOf(ui, now))
    }

    @Test
    fun a_payment_under_way_is_watched_now() {
        for (kind in listOf(Kind.PAYOUT, Kind.SWAP, Kind.INVOICE, Kind.LIGHTNING, Kind.SENT, Kind.ONCHAIN)) {
            assertEquals(kind.name, Watch.NOW, watchOf(Ui(history = listOf(line(kind, State.PENDING))), now))
        }
    }

    @Test
    fun a_contract_paid_for_with_notes_is_watched_now_until_set_up() {
        // Its payout done, the coin found: nothing in the history under way, the contract not yet opened.
        val done = listOf(line(Kind.PAYOUT, State.DONE))
        val paid = org.licash.core.PaidContract("t", "https://hub.example", 25_000uL)
        assertEquals(Watch.NOW, watchOf(Ui(history = done, paid = listOf(paid)), now))
        assertEquals(Watch.NONE, watchOf(Ui(history = done), now))
    }

    @Test
    fun a_deposit_never_sent_is_looked_at_later_but_once_sent_or_unknown_now() {
        val moved = line(Kind.MOVED, State.PENDING)
        assertEquals(Watch.LATER, watchOf(Ui(history = listOf(moved), under = mapOf(moved.key to deposit(false))), now))
        assertEquals(Watch.NOW, watchOf(Ui(history = listOf(moved), under = mapOf(moved.key to deposit(true))), now))
        // Where it stands unread (past the first lines under way): perhaps sent.
        assertEquals(Watch.NOW, watchOf(Ui(history = listOf(moved)), now))
    }

    @Test
    fun a_refresh_under_way_is_looked_at_later_never_kept_at_work() {
        val refreshing = line(Kind.REFRESHED, State.PENDING, amount = 0uL)
        assertEquals(Watch.LATER, watchOf(Ui(history = listOf(refreshing)), now))
        // A real payment beside it still keeps the app at work.
        val paying = line(Kind.SENT, State.PENDING, "b")
        assertEquals(Watch.NOW, watchOf(Ui(history = listOf(refreshing, paying)), now))
    }

    @Test
    fun a_hub_backup_under_way_is_looked_at_later_never_kept_at_work_and_says_nothing() {
        val backing = line(Kind.HUB_BACKUP, State.PENDING, amount = 0uL)
        assertEquals(Watch.LATER, watchOf(Ui(history = listOf(backing)), now))
        val paying = line(Kind.SENT, State.PENDING, "b")
        assertEquals(Watch.NOW, watchOf(Ui(history = listOf(backing, paying)), now))
        for (state in listOf(State.DONE, State.FAILED)) {
            assertNull(news(backing.copy(state = state)))
            assertNull(settled(backing.copy(state = state)))
        }
    }

    @Test
    fun a_bearer_note_waiting_keeps_nothing_at_work() {
        val waiting = line(Kind.BEARER, State.PENDING)
        assertEquals(Watch.NONE, watchOf(Ui(history = listOf(waiting)), now))
    }

    @Test
    fun a_payment_on_its_way_to_its_payee_is_looked_at_later() {
        assertEquals(Watch.LATER, watchOf(Ui(onTheirWay = 1u), now))
        assertEquals(Watch.NONE, watchOf(Ui(onTheirWay = 0u), now))
    }

    @Test
    fun a_contract_being_opened_is_watched_now() {
        assertEquals(Watch.NOW, watchOf(Ui(opening = "https://hub.example"), now))
    }

    @Test
    fun a_line_under_way_for_over_a_week_is_stuck_not_watched() {
        val stuck = line(Kind.PAYOUT, State.PENDING, at = now - STALE_SECS)
        assertEquals(Watch.NONE, watchOf(Ui(history = listOf(stuck)), now))
        val recent = line(Kind.PAYOUT, State.PENDING, at = now - STALE_SECS + 60)
        assertEquals(Watch.NOW, watchOf(Ui(history = listOf(recent)), now))
    }

    @Test
    fun a_contract_forced_closed_is_looked_at_later_until_over() {
        fun forced(stage: RecoveryStage) = Recovery(
            id = "c0", stage = stage, irrevocable = true, claimed = 3_000uL, notes = 7u, request = null,
            publication = null, timeout = null, sweep = null, nextAt = null, error = null,
        )
        for (stage in listOf(RecoveryStage.CLAIMED, RecoveryStage.FOLDING, RecoveryStage.REQUESTED, RecoveryStage.SWEEPING)) {
            assertEquals(stage.name, Watch.LATER, watchOf(Ui(recoveries = listOf(forced(stage))), now))
        }
        for (stage in listOf(RecoveryStage.DONE, RecoveryStage.LOST)) {
            assertEquals(stage.name, Watch.NONE, watchOf(Ui(recoveries = listOf(forced(stage))), now))
        }
    }

    @Test
    fun a_contract_protecting_is_looked_at_later_for_its_exit() {
        fun contract(state: ContractState) = Contract(
            id = "c0", hub = "https://hub.example", state = state, mock = false, cap = 4_096uL, coversMsat = 3_000_000uL,
            price = 1_000uL, funded = 0uL, fundedReceived = false, paidFrom = 0uL, protectsUntil = 5_000u, closesAt = 5_500u, funding = null,
            createdAt = 0L, step = null, transfer = null,
        )
        assertEquals(Watch.LATER, watchOf(Ui(contracts = listOf(contract(ContractState.Protecting))), now))
        for (state in listOf(ContractState.Ending, ContractState.Closed)) {
            assertEquals(Watch.NONE, watchOf(Ui(contracts = listOf(contract(state))), now))
        }
    }

    @Test
    fun a_contract_is_carried_on_until_open_and_her_funded_notes_received() {
        fun contract(state: ContractState, funded: ULong = 0uL, received: Boolean = false) = Contract(
            id = "c0", hub = "https://hub.example", state = state, mock = false, cap = 131_071uL, coversMsat = 0uL,
            price = 23_024uL, funded = funded, fundedReceived = received, paidFrom = 23_300uL, protectsUntil = 5_000u,
            closesAt = 5_500u, funding = null, createdAt = 0L, step = null, transfer = null,
        )
        assertTrue(carriedOn(contract(ContractState.Opening, 276uL)))
        assertTrue(carriedOn(contract(ContractState.Confirming, 276uL)))
        // Her notes are issued once its funding is buried, by then protecting.
        assertTrue(carriedOn(contract(ContractState.Protecting, 276uL)))
        assertFalse(carriedOn(contract(ContractState.Protecting, 276uL, received = true)))
        assertFalse(carriedOn(contract(ContractState.Protecting)))
        for (state in listOf(ContractState.Ending, ContractState.Closed)) {
            assertFalse("$state", carriedOn(contract(state, 276uL)))
        }
    }

    @Test
    fun an_exit_tells_what_it_did_and_what_she_must_do_never_where() {
        fun exit(step: ExitStep, error: String? = null, id: String = "c0") = ContractExit(
            id = id, hub = "https://hub.example", step = step, cashAt = 900u, forceAt = 1_188u,
            uncovered = 3_000uL, error = error,
        )
        val quiet = listOf(ExitStep.WAITING, ExitStep.COVERED, ExitStep.PAYING).map { exit(it) }
        assertTrue(exitNotices(quiet, emptyList()).isEmpty())
        // Retried each round until done: told once it is.
        assertTrue(exitNotices(listOf(exit(ExitStep.CASHING_OUT, "no provider")), emptyList()).isEmpty())
        val told = exitNotices(
            listOf(
                exit(ExitStep.NEEDS_CONSENT, id = "a"),
                exit(ExitStep.CASHING_OUT, id = "b"),
                exit(ExitStep.FORCE_CLOSING, "no fee coin", id = "c"),
            ),
            emptyList(),
        )
        assertEquals(listOf("exit a NEEDS_CONSENT", "exit b CASHING_OUT", "exit c FORCE_CLOSING failed"), told.map { it.key })
        assertEquals(listOf(true, false, true), told.map { it.urgent })
        assertTrue(told[0].text, told[0].text.contains("3,000 sat") && told[0].text.contains("Allow exits"))
        assertTrue(told.none { it.text.contains("hub.example") })
        // Locks owed to her only its forced close recovers: told apart.
        val owed = exitNotices(listOf(exit(ExitStep.NEEDS_CONSENT).copy(owed = 1_000uL)), emptyList())
        assertTrue(owed[0].text, owed[0].text.contains("1,000 sat") && owed[0].text.contains("forcing it closed"))
    }

    @Test
    fun a_notice_that_could_not_be_shown_is_told_once_it_can_be() {
        val notices = listOf(ExitNotice("exit a", true, "a"), ExitNotice("exit b", false, "b"))
        // Notifications refused: none told, though tried.
        assertEquals(setOf("old"), telling(notices, setOf("old")) { false })
        // Only one channel off: the other's told, this one tried again.
        val some = telling(notices, setOf("old")) { !it.urgent }
        assertEquals(setOf("old", "exit b"), some)
        val posted = mutableListOf<String>()
        val all = telling(notices, some) { posted += it.key; true }
        assertEquals(listOf("exit a"), posted)
        assertEquals(setOf("old", "exit a", "exit b"), all)
        assertEquals(all, telling(notices, all) { error("told twice") })
    }

    @Test
    fun a_forced_close_held_back_by_its_fee_asks_her_to_allow_more() {
        fun forced(capped: Boolean, stage: RecoveryStage = RecoveryStage.REQUESTING) = Recovery(
            id = "c0", stage = stage, irrevocable = true, claimed = 3_000uL, notes = 7u, request = null,
            publication = null, timeout = null, sweep = null, nextAt = null, error = null, feeCapped = capped,
        )
        assertTrue(exitNotices(emptyList(), listOf(forced(false))).isEmpty())
        assertTrue(exitNotices(emptyList(), listOf(forced(true, RecoveryStage.LOST))).isEmpty())
        val told = exitNotices(emptyList(), listOf(forced(true)))
        assertEquals(listOf("fee c0"), told.map { it.key })
        assertTrue(told[0].urgent && told[0].text.contains("allow it"))
    }

    @Test
    fun a_forced_close_held_back_by_its_fee_says_now_and_by_when_in_each_case() {
        fun forced(publishBy: UInt?, reserve: ULong? = 25_000uL) = Recovery(
            id = "c0", stage = RecoveryStage.REQUESTING, irrevocable = true, claimed = 3_000uL, notes = 7u, request = null,
            publication = null, timeout = null, sweep = null, nextAt = null, error = null, feeCapped = true,
            reserve = reserve, publishBy = publishBy,
        )
        fun told(publishBy: UInt?, height: Int, reserve: ULong? = 25_000uL, blockSecs: UInt = 600u) =
            exitNotices(emptyList(), listOf(forced(publishBy, reserve)), height, blockSecs, now)[0]
        for (reserve in listOf(25_000uL, null, 0uL)) {
            val lead = if (reserve == 0uL) {
                "A forced close needs a higher fee than the one set for it to get its claim onchain, paid from your coins. "
            } else {
                "A forced close needs a higher fee than its reserve pays to get its claim onchain. "
            }
            assertEquals(
                lead + "Open Licash and allow it now: it has until about ${blockClock(6, 600u, now)}.",
                told(1_006u, 1_000, reserve).text,
            )
            val unknown = lead + "Open Licash and allow it now: how long it has left is not known."
            assertEquals(unknown, told(null, 1_000, reserve).text)
            assertEquals(unknown, told(1_006u, 0, reserve).text)
            val passed = lead + "Open Licash and allow it now: its time has run out, " +
                "and the close fails if the hub takes back what it claimed first."
            assertEquals(passed, told(1_006u, 1_006, reserve).text)
            assertEquals(passed, told(1_006u, 1_007, reserve).text)
        }
        assertEquals("fee c0", told(1_006u, 1_000).key)
        assertEquals("fee c0", told(null, 0).key)
        assertTrue(told(1_006u, 1_000, blockSecs = 30u).text.contains(blockClock(6, 30u, now)))
        listOf(1_006u, null, 990u).forEach {
            val text = told(it, 1_000, blockSecs = 30u).text
            assertFalse(text, text.contains("hour") || text.contains(" min") || text.contains(" sec"))
        }
    }

    @Test
    fun a_forced_close_held_back_by_its_fee_says_what_pays_it_by_its_contracts_reserve() {
        fun forced(reserve: ULong?) = Recovery(
            id = "c0", stage = RecoveryStage.REQUESTING, irrevocable = true, claimed = 3_000uL, notes = 7u, request = null,
            publication = null, timeout = null, sweep = null, nextAt = null, error = null, feeCapped = true, reserve = reserve,
        )
        for (reserve in listOf(null, 25_000uL)) {
            assertTrue(exitNotices(emptyList(), listOf(forced(reserve)))[0].text.contains("than its reserve pays"))
        }
        val none = exitNotices(emptyList(), listOf(forced(0uL)))[0].text
        assertFalse(none, none.contains("reserve"))
        assertTrue(none, none.contains("paid from your coins") && none.contains("allow it"))
    }

    @Test
    fun a_contract_closed_with_its_hub_says_its_reserve_comes_back_only_if_it_holds_one() {
        fun exit(reserve: ULong?) = ContractExit(
            id = "c0", hub = "https://hub.example", step = ExitStep.FOLDING, cashAt = 900u, forceAt = 1_188u,
            uncovered = 3_000uL, error = null, reserve = reserve,
        )
        for (reserve in listOf(null, 25_000uL)) {
            assertTrue(exitNotices(listOf(exit(reserve)), emptyList())[0].text.contains("and its reserve are on their way back"))
        }
        assertEquals(
            "Contract paid out and closed: what was left is on its way back onchain",
            exitNotices(listOf(exit(0uL)), emptyList())[0].text,
        )
    }

    @Test
    fun a_disputed_forced_close_asks_her_to_stay_online() {
        fun forced(stage: RecoveryStage) = Recovery(
            id = "c0", stage = stage, irrevocable = true, claimed = 3_000uL, notes = 7u, request = null,
            publication = null, timeout = null, sweep = null, nextAt = null, error = null, deadline = 2_000u,
        )
        val told = exitNotices(emptyList(), listOf(forced(RecoveryStage.ASSERTED)))
        assertEquals(listOf("dispute c0"), told.map { it.key })
        assertTrue(told[0].urgent && told[0].text.contains("online"))
        assertTrue(exitNotices(emptyList(), listOf(forced(RecoveryStage.REQUESTED))).isEmpty())
    }

    @Test
    fun a_hub_answer_keeps_the_app_at_work_until_paid() {
        fun forced(stage: RecoveryStage) = Recovery(
            id = "c0", stage = stage, irrevocable = true, claimed = 3_000uL, notes = 7u, request = null,
            publication = null, timeout = null, sweep = null, nextAt = null, error = null, deadline = 2_000u,
        )
        for (stage in listOf(
            RecoveryStage.ANSWERED,
            RecoveryStage.ASSERTED,
            RecoveryStage.CHALLENGING,
            RecoveryStage.CHALLENGED,
        )) {
            assertEquals(stage.name, Watch.NOW, watchOf(Ui(recoveries = listOf(forced(stage))), now))
        }
        for (stage in listOf(RecoveryStage.PAID)) {
            assertEquals(stage.name, Watch.LATER, watchOf(Ui(recoveries = listOf(forced(stage))), now))
        }
    }

    @Test
    fun a_lightning_invoice_asked_is_looked_for_later_for_a_day() {
        assertEquals(Watch.LATER, watchOf(Ui(asked = now - ASKED_SECS + 60), now))
        assertEquals(Watch.NONE, watchOf(Ui(asked = now - ASKED_SECS), now))
    }

    @Test
    fun an_invoice_that_may_still_be_paid_keeps_the_app_at_work_until_a_minute_past_its_expiry() {
        val asked = Ui(asked = now - 60, payableUntil = now + 540)
        assertEquals(Watch.NOW, watchOf(asked, now))
        assertTrue(waitingForLightning(asked, now))
        assertEquals(Watch.NOW, watchOf(asked, now + 540 + PAYABLE_GRACE_SECS))
        // Past it, looked for now and then, as any invoice asked.
        assertFalse(payable(asked, now + 540 + PAYABLE_GRACE_SECS + 1))
        assertEquals(Watch.LATER, watchOf(asked, now + 540 + PAYABLE_GRACE_SECS + 1))
    }

    @Test
    fun an_invoice_keeps_the_app_at_work_a_day_at_most_and_never_unknown_when_asked() {
        val day = Ui(asked = now - 3_600, payableUntil = now + ASKED_SECS - 3_600)
        assertTrue(payable(day, now))
        assertEquals(Watch.NOW, watchOf(day, now))
        val long = Ui(asked = now - PAYABLE_MOST_SECS, payableUntil = now + 3_600)
        assertFalse(payable(long, now))
        // Asked a day ago: no longer looked for either.
        assertEquals(Watch.NONE, watchOf(long, now))
        assertFalse(payable(Ui(payableUntil = now + 600), now))
        assertEquals(Watch.NONE, watchOf(Ui(payableUntil = now + 600), now))
        assertFalse(payable(Ui(asked = now), now))
    }

    @Test
    fun only_an_invoice_alone_keeping_the_app_at_work_is_waiting_for_lightning() {
        val asked = Ui(asked = now - 60, payableUntil = now + 540)
        val paying = asked.copy(history = listOf(line(Kind.LIGHTNING, State.PENDING)))
        assertEquals(Watch.NOW, watchOf(paying, now))
        assertFalse(waitingForLightning(paying, now))
        assertFalse(waitingForLightning(Ui(asked = now - 60), now))
    }

    @Test
    fun an_invoice_paid_at_once_is_told_if_not_seen_before_in_this_run() {
        val paid = line(Kind.INVOICE, State.DONE, "i")
        val old = line(Kind.PAYOUT, State.DONE, "o")
        // Seen nothing yet since the app started: nothing new to tell.
        assertTrue(look(listOf(paid, old), emptySet(), null).finished.isEmpty())
        val look = look(listOf(paid, old), emptySet(), setOf(old.key))
        assertEquals(listOf(paid), look.finished)
        assertTrue(look(listOf(paid, old), emptySet(), setOf(old.key, paid.key)).finished.isEmpty())
        // Never looked before (an upgraded app): nothing.
        assertTrue(look(listOf(paid, old), null, setOf(old.key)).finished.isEmpty())
    }

    @Test
    fun never_looked_before_nothing_is_told_finished() {
        val history = listOf(line(Kind.PAYOUT, State.DONE, "old"), line(Kind.SWAP, State.PENDING, "now"))
        val look = look(history, null)
        assertTrue(look.finished.isEmpty())
        assertEquals(setOf("${Kind.SWAP} now"), look.under)
    }

    @Test
    fun a_line_under_way_when_last_looked_is_told_once_finished() {
        val before = look(listOf(line(Kind.PAYOUT, State.PENDING, "p"), line(Kind.SWAP, State.PENDING, "s")), null)
        val after = listOf(line(Kind.PAYOUT, State.DONE, "p"), line(Kind.SWAP, State.PENDING, "s"))
        val look = look(after, before.under)
        assertEquals(listOf("p"), look.finished.map { it.id })
        assertEquals(setOf("${Kind.SWAP} s"), look.under)
        // Not again.
        assertTrue(look(after, look.under).finished.isEmpty())
    }

    @Test
    fun lines_of_other_kinds_sharing_an_id_are_apart() {
        val before = setOf("${Kind.SWAP} x")
        val look = look(listOf(line(Kind.PAYOUT, State.DONE, "x"), line(Kind.SWAP, State.PENDING, "x")), before)
        assertTrue(look.finished.isEmpty())
    }

    @Test
    fun finished_lines_are_told_in_words_failures_with_why() {
        assertEquals("Sent 21,852 sat onchain", news(line(Kind.PAYOUT, State.DONE, amount = 21_852_000uL)))
        assertEquals(
            "Moving 1,000 sat between hubs failed: open Licash for why",
            news(line(Kind.SWAP, State.FAILED)),
        )
        assertNull(news(line(Kind.PAYOUT, State.PENDING)))
        // A coin sent whole is told as a payout is.
        assertEquals("Sent 21,852 sat onchain", news(line(Kind.SENT_ONCHAIN, State.DONE, amount = 21_852_000uL)))
        assertNull(news(line(Kind.SENT_ONCHAIN, State.PENDING)))
        // A coin moving in shows as its deposit, told of instead.
        assertNull(news(line(Kind.ONCHAIN, State.DONE)))
    }

    @Test
    fun a_line_finished_in_sight_is_felt_done_or_failed() {
        assertEquals(
            Event("Paid 1,000 sat over Lightning", settled = true),
            settled(line(Kind.LIGHTNING, State.DONE)),
        )
        // Under a sat, in its decimals.
        assertEquals(
            Event("Paid 0.5 sat over Lightning", settled = true),
            settled(line(Kind.LIGHTNING, State.DONE, amount = 500uL)),
        )
        assertEquals(
            Event("Moving 1,000 sat between hubs failed: see History for why", settled = false),
            settled(line(Kind.SWAP, State.FAILED)),
        )
        // Money in, said as money in is.
        assertEquals(1_000_000uL, settled(line(Kind.INVOICE, State.DONE))?.received)
        assertEquals(1_000_000uL, settled(line(Kind.MOVED, State.DONE))?.received)
        assertNull(settled(line(Kind.SENT, State.DONE))?.received)
        assertNull(settled(line(Kind.PAYOUT, State.PENDING)))
        assertNull(settled(line(Kind.ONCHAIN, State.DONE)))
        // Done, or money in, from the top with a check; failed, or anything else, in a line.
        assertTrue(cheered(settled(line(Kind.LIGHTNING, State.DONE))!!))
        assertTrue(cheered(Event("Received 1,000 sat", received = 1_000_000uL)))
        assertFalse(cheered(settled(line(Kind.SWAP, State.FAILED))!!))
        assertFalse(cheered(Event("Contract not opened. No room at this hub.")))
    }

    @Test
    fun a_contract_is_told_of_once_when_it_is_ready_in_sight_by_the_app_out_of_sight_by_a_notification() {
        // In sight the app says it itself (its arrival), so no cheer of this line too.
        assertNull(settled(line(Kind.CONTRACT, State.DONE)))
        assertEquals("Contract ready", news(line(Kind.CONTRACT, State.DONE)))
        // One that failed is still said in sight.
        assertFalse(cheered(settled(line(Kind.CONTRACT, State.FAILED))!!))
        // Still confirming: nothing to tell.
        assertNull(settled(line(Kind.CONTRACT, State.PENDING)))
        assertNull(news(line(Kind.CONTRACT, State.PENDING)))
    }

    @Test
    fun payout_deadlines_are_read_beyond_the_ordinary_progress_limit() {
        val ordinary = (1..25).map { line(Kind.SWAP, State.PENDING, "s$it") }
        val p = line(Kind.PAYOUT, State.PENDING, "p")
        val done = line(Kind.PAYOUT, State.DONE, "done")
        val read = detailsToRead(ordinary + p + done)
        assertEquals(ordinary.take(20) + p, read)
        val under = read.filter { it.kind == Kind.PAYOUT }.associate { it.key to payout(steps(tip = 999u)) }
        assertEquals(mapOf(p.key to 1_000u), nearing(Ui(history = ordinary + p + done, under = under)))
    }

    @Test
    fun a_payout_is_warned_of_only_with_the_providers_coin_unclaimed_near_its_deadline() {
        val p = line(Kind.PAYOUT, State.PENDING, "p")
        fun near(steps: PayoutSteps, height: Int = 0) =
            nearing(Ui(history = listOf(p), under = mapOf(p.key to payout(steps)), chain = ChainStatus(height = height)))
        assertEquals(mapOf(p.key to 1_000u), near(steps(tip = 1_000u - WARN_BLOCKS)))
        assertEquals(emptyMap<String, UInt>(), near(steps(tip = 1_000u - WARN_BLOCKS - 1u)))
        // The light client further than the wallet last looked.
        assertEquals(mapOf(p.key to 1_000u), near(steps(tip = 900u), height = 995))
        assertEquals(emptyMap<String, UInt>(), near(steps(coin = null, tip = 999u)))
        assertEquals(emptyMap<String, UInt>(), near(steps(claim = "c1", tip = 999u)))
        assertEquals(emptyMap<String, UInt>(), near(steps(claimBy = null, tip = 999u)))
    }
}
