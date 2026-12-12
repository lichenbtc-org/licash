package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.ContractRange
import org.licash.core.ContractTerms
import org.licash.core.Fees
import org.licash.core.FeesRaised
import org.licash.core.FoundHub
import org.licash.core.Hub
import org.licash.core.HubRails
import org.licash.core.HubRoom
import org.licash.core.HubWay
import org.licash.core.HubWays
import org.licash.core.HubsFound
import org.licash.core.Rate
import org.licash.core.State

class HubsTest {
    @Test
    fun a_refresh_shows_only_its_fee_and_never_a_zero_amount_payment() {
        assertEquals("Fee 1 sat", refreshCost(1_000uL, State.DONE))
        assertEquals("Fee 1 sat", refreshCost(1_000uL, State.PENDING))
        assertEquals("Fee 0.3 sat", refreshCost(300uL, State.DONE))
        assertEquals("Free", refreshCost(0uL, State.DONE))
        assertEquals("Not charged", refreshCost(1uL, State.FAILED))
    }

    @Test
    fun protection_interest_is_said_short_and_on_hers_only_if_charged() {
        val range = ContractRange(131_071uL, 16_777_215uL, 432u, 52_560u, 2u, 20_000uL, 3_000uL, 10_000u, 0u, 52_560u)
        assertEquals("1% a year", interestOf(range))
        assertEquals("1% a year, 0.5% on yours", interestOf(range.copy(ppmYearFunded = 5_000u)))
    }

    @Test
    fun every_rate_says_ppm_where_a_percent_cannot_be_read() {
        assertEquals("1 ppm", charge(Rate(0uL, 1uL)))
        assertEquals("99 ppm", charge(Rate(0uL, 99uL)))
        // 0.01% and up reads fine.
        assertEquals("0.01%", charge(Rate(0uL, 100uL)))
        assertEquals("0.5%", charge(Rate(0uL, 5_000uL)))
        assertEquals("None", charge(Rate(0uL, 0uL)))
        assertEquals("1 sat + 1 ppm", charge(Rate(1_000uL, 1uL)))
        val hub = Hub(
            url = "https://hub.example", feeBaseMsat = 0uL, feeOutputMsat = 100uL, silent = false,
            mailbox = false, lockFee = Rate(0uL, 0uL), refundFee = Rate(0uL, 0uL), contracts = null,
        )
        assertEquals("0.1 sat a note", paying(hub))
        assertEquals("1 sat + 0.1 sat a note", paying(hub.copy(feeBaseMsat = 1_000uL)))
        assertEquals("None", paying(hub.copy(feeOutputMsat = 0uL)))
        val range = ContractRange(131_071uL, 16_777_215uL, 432u, 52_560u, 2u, 20_000uL, 3_000uL, 50u, 0u, 52_560u)
        assertEquals("50 ppm a year", interestOf(range))
    }

    @Test
    fun a_hub_saying_it_has_no_room_for_a_vault_is_not_started_at() {
        // Room, or nothing said of it, as hubs before any did: none to tell.
        assertNull(noRoom(opens = true, room = HubRoom.OPEN))
        assertEquals("No room for new contracts right now.", noRoom(opens = true, room = HubRoom.FULL))
        assertEquals("It can't fund new contracts right now.", noRoom(opens = true, room = HubRoom.UNFUNDED))
        assertEquals("It opens no contracts.", noRoom(opens = false, room = null))
        val (a, b, c) = listOf("a", "b", "c").map { Known("https://$it.example", it) }
        // The first not known to have none, unasked ones too; none if all are known to.
        assertEquals(a, pick(listOf(a, b, c), emptyMap()))
        assertEquals(b, pick(listOf(a, b, c), mapOf(a.url to "full")))
        assertEquals(c, pick(listOf(a, b, c), mapOf(a.url to "full", b.url to "full")))
        assertNull(pick(listOf(a), mapOf(a.url to "full")))
        assertNull(pick(emptyList(), emptyMap()))
    }

    private fun found(silent: UInt, onion: UInt) = HubsFound(hubs = emptyList(), silent = silent, silentOnion = onion)

    private fun hub(
        base: ULong = 0uL,
        contracts: Boolean = false,
        note: ULong = 0uL,
    ) = Hub(
        url = "https://hub.example", feeBaseMsat = base, feeOutputMsat = note, silent = false,
        mailbox = true,
        lockFee = Rate(0uL, 0uL), refundFee = Rate(0uL, 0uL),
        contracts = if (contracts) ContractTerms(4_096uL, 23_000uL, 1_005u, true, null) else null,
    )

    @Test
    fun a_hub_is_told_by_its_fee_and_what_else_it_does() {
        assertEquals("No fee", about(hub()))
        assertEquals("Fee 1 sat", about(hub(base = 1_000uL)))
        assertEquals("No fee · Contracts", about(hub(contracts = true)))
    }

    @Test
    fun a_fee_on_the_notes_a_payment_makes_is_said_beside_its_rate() {
        assertEquals("None", paying(hub()))
        assertEquals("1 sat", paying(hub(base = 1_000uL)))
        assertEquals("1 sat + 0.1 sat a note", paying(hub(base = 1_000uL, note = 100uL)))
        assertEquals("2 sat a note", paying(hub(note = 2_000uL)))
        assertEquals("1.25 sat a note", paying(hub(note = 1_250uL)))
        assertEquals("Fee 0.1 sat a note", about(hub(note = 100uL)))
    }

    @Test
    fun a_hub_charging_more_than_agreed_is_told_by_the_fees_it_changed() {
        val agreed = Fees(spend = Rate(1_000uL, 0uL), lock = Rate(1_000uL, 0uL), refund = Rate(0uL, 0uL), outputMsat = 100uL)
        fun raised(charged: Fees) = raises(FeesRaised("https://hub.example", charged, agreed))
        assertEquals(
            listOf(Raise("Paying", "2 sat + 0.1 sat a note", "1 sat + 0.1 sat a note")),
            raised(agreed.copy(spend = Rate(2_000uL, 0uL))),
        )
        // The fee on each note made is a payment's too.
        assertEquals(
            listOf(Raise("Paying", "1 sat + 1 sat a note", "1 sat + 0.1 sat a note")),
            raised(agreed.copy(outputMsat = 1_000uL)),
        )
        assertEquals(
            listOf(Raise("Holding a payment", "2 sat", "1 sat"), Raise("Refunding one", "0.5%", "None")),
            raised(agreed.copy(lock = Rate(2_000uL, 0uL), refund = Rate(0uL, 5_000uL))),
        )
        assertEquals(emptyList<Raise>(), raised(agreed))
    }

    @Test
    fun the_most_a_payment_costs_counts_the_two_notes_it_makes() {
        // In msat: 1 sat, and two notes at a tenth of a sat each.
        assertEquals(1_000uL, payingUpTo(hub(base = 1_000uL)))
        assertEquals(1_200uL, payingUpTo(hub(base = 1_000uL, note = 100uL)))
        assertEquals(200uL, payingUpTo(hub(note = 100uL)))
        assertEquals(0uL, payingUpTo(hub()))
    }

    @Test
    fun hubs_that_all_answered_leave_nothing_to_say() {
        assertNull(unanswered(found(0u, 0u), tor = false))
    }

    @Test
    fun those_that_did_not_answer_are_counted_and_tor_offered_when_it_would_reach_them() {
        assertEquals("1 more did not answer", unanswered(found(1u, 0u), tor = false))
        assertEquals("3 more did not answer", unanswered(found(3u, 0u), tor = false))
        assertEquals("3 more did not answer: try with Tor on", unanswered(found(3u, 2u), tor = false))
        assertEquals("3 more did not answer", unanswered(found(3u, 2u), tor = true))
    }

    private fun way(providers: UInt, most: ULong? = null, fee: ULong? = null) = HubWay(providers, most, fee)

    private fun ways(into: HubWay, out: HubWay, outBy: HubRails = HubRails(HubWay(0u, null, null), HubWay(0u, null, null), HubWay(0u, null, null))) =
        HubWays(200_000_000uL, into, out, HubRails(into, HubWay(0u, null, null), HubWay(0u, null, null)), outBy)

    @Test
    fun a_found_hub_says_in_words_how_much_can_leave_it() {
        val none = way(0u)
        assertNull(outWords(null))
        assertEquals("Out up to 200,000 sat", outWords(ways(none, way(2u, 200_000_000uL, 1_000uL))))
        assertEquals("No way out now", outWords(ways(way(1u, 5_000_000uL), none)))
        // Providers that take none of it say no more than none.
        assertEquals("No way out now", outWords(ways(none, way(1u, null, null))))
        val found = FoundHub(name = null, hub = hub(), ways = ways(none, way(1u, 1_500uL)))
        // A hub opening no contracts says so first, as before.
        assertEquals("It opens no contracts. · Out up to 1.5 sat", foundAbout(found))
        assertEquals("It opens no contracts.", foundAbout(found.copy(ways = null)))
    }

    @Test
    fun moving_money_is_one_row_each_way_and_the_rails_in_advanced_mode() {
        val none = way(0u)
        val out = way(3u, 200_000_000uL, 240_000uL)
        val rows = wayRows(ways(none, out, HubRails(none, out, way(1u, 1_000_000uL))), developer = false)
        assertEquals(
            listOf(
                WayRow("In", "None now", null, "ways-in"),
                WayRow("Out", "Up to 200,000 sat", "Fee 240 sat · 0.12% · 3 providers", "ways-out"),
            ),
            rows,
        )
        val all = wayRows(ways(none, out, HubRails(none, out, way(1u, 1_000_000uL))), developer = true)
        assertEquals(
            listOf("ways-in", "ways-out") + listOf("licash", "onchain", "lightning").map { "ways-in-$it" } +
                listOf("licash", "onchain", "lightning").map { "ways-out-$it" },
            all.map { it.tag },
        )
        assertEquals(WayRow("Out · over Lightning", "Up to 1,000 sat", "1 provider", "ways-out-lightning"), all.last())
        assertEquals("Out · onchain", all[6].title)
    }

    @Test
    fun an_announced_name_is_shown_on_one_line_short_and_unturned() {
        assertEquals("a test hub", shownName("  a\n test\thub "))
        assertEquals("evil hub", shownName("evil\u202E hub"))
        assertEquals(40, shownName("x".repeat(100))!!.length)
        assertNull(shownName(" \u200B "))
    }

    @Test
    fun a_hub_is_said_to_issue_cash_and_swap_providers_to_move_it_to_bitcoin() {
        assertTrue(HUB_MEANS.contains("A hub issues your digital cash and holds your balance."))
        assertTrue(HUB_MEANS.contains("Swap providers move it to and from bitcoin"))
        assertTrue(HUB_MEANS.contains("take back onchain without the hub"))
        assertFalse(HUB_MEANS.contains("payment provider", ignoreCase = true))
    }
}
