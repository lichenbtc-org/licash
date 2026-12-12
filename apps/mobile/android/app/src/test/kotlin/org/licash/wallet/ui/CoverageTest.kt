package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Contract
import org.licash.core.ContractRange
import org.licash.core.ContractState
import org.licash.core.ContractTerms
import org.licash.core.Holding
import org.licash.core.Hub
import org.licash.core.Notes
import org.licash.core.Rate
import org.licash.wallet.digits

class CoverageTest {
    private val one = "https://one.example"
    private val two = "https://two.example"

    private fun contract(hub: String, cap: ULong, covers: ULong, state: ContractState = ContractState.Protecting) =
        Contract(
            id = "c$cap", hub = hub, state = state, mock = false, cap = cap, price = 1_000uL, funded = 0uL, fundedReceived = false, paidFrom = 50_000uL,
            protectsUntil = 2_000u, closesAt = 2_100u, funding = null, createdAt = 0L, coversMsat = covers, step = null,
            transfer = null,
        )

    private fun hub(terms: ContractTerms?) = Hub(
        url = one, feeBaseMsat = 0uL, feeOutputMsat = 0uL, silent = false, mailbox = false,
        lockFee = Rate(0uL, 0uL), refundFee = Rate(0uL, 0uL),
        contracts = terms,
    )

    @Test
    fun a_hub_counts_only_its_own_contracts_protecting_and_its_own_notes() {
        val contracts = listOf(
            contract("$one/", 4_096uL, 3_000_000uL),
            contract(one, 8_192uL, 0uL, ContractState.Confirming),
            contract(two, 4_096uL, 4_096_000uL),
        )
        val notes = listOf(Notes(one, 1_024_000uL, false), Notes(one, 512_000uL, true), Notes(two, 64_000uL, false))
        val cover = hubCover(one, Holding(one, 4_000_000uL, 1_000_000uL), contracts, notes)
        assertEquals(HubCover(held = 5_000uL, covered = 3_000uL, caps = 4_096uL, notes = 2uL), cover)
        assertEquals(2_000uL, cover.missing)
        assertEquals(1_096uL, cover.room)
        assertEquals("3,000 of 5,000 sat protected, 2,000 sat not", cover.says)
        assertEquals("2 notes", cover.noteWords)
    }

    @Test
    fun contracts_cover_only_the_notes_available_never_the_pending() {
        // 1,000 sat available, 4,000 pending; the contract reports 5,000 covered: no more than what is available.
        val cover = hubCover(one, Holding(one, 1_000_000uL, 4_000_000uL), listOf(contract(one, 8_192uL, 5_000_000uL)), emptyList())
        assertEquals(HubCover(held = 5_000uL, covered = 1_000uL, caps = 8_192uL, notes = 0uL), cover)
        assertEquals(4_000uL, cover.missing)
        assertEquals("1,000 of 5,000 sat protected, 4,000 sat not", cover.says)
        // Nothing available: nothing covered, all of it on the hub's word.
        val pending = hubCover(one, Holding(one, 0uL, 2_000_000uL), listOf(contract(one, 8_192uL, 2_000_000uL)), emptyList())
        assertEquals(0uL, pending.covered)
        assertEquals(2_000uL, pending.exposed)
    }

    @Test
    fun it_says_what_is_missing_or_the_room_left() {
        assertNull(HubCover(0uL, 0uL, 0uL, 0uL).says)
        assertEquals("Not protected", HubCover(900uL, 0uL, 0uL, 2uL).says)
        assertEquals("900 sat not protected", HubCover(900uL, 0uL, 4_096uL, 2uL).says)
        assertEquals("All protected, room for 3,196 sat more", HubCover(900uL, 900uL, 4_096uL, 2uL).says)
        assertEquals("All protected, no room for more", HubCover(4_096uL, 4_096uL, 4_096uL, 2uL).says)
        assertEquals("1 note", HubCover(900uL, 0uL, 0uL, 1uL).noteWords)
        // Never more covered than held, whatever the contracts report.
        assertEquals(100uL, hubCover(one, Holding(one, 100_000uL, 0uL), listOf(contract(one, 4_096uL, 500_000uL)), emptyList()).covered)
    }

    @Test
    fun a_part_of_a_sat_held_is_never_said_missing() {
        // 1,000.5 sat held, 1,000.5 covered: a claim pays whole sat, so all of it is protected.
        val cover = hubCover(one, Holding(one, 1_000_500uL, 0uL), listOf(contract(one, 4_096uL, 1_000_500uL)), emptyList())
        assertEquals(HubCover(held = 1_000uL, covered = 1_000uL, caps = 4_096uL, notes = 0uL), cover)
        assertEquals(0uL, cover.missing)
        // Under a sat held: nothing to protect.
        assertNull(hubCover(one, Holding(one, 999uL, 0uL), emptyList(), emptyList()).says)
    }

    @Test
    fun less_than_the_least_payout_missing_beside_a_live_contract_is_not_said_missing() {
        // 7,331.15 sat held, 7,331 covered: protected, one figure on the hub's page.
        val almost = HubCover(held = 7_331uL + 511uL, covered = 7_331uL, caps = 4_000_000uL, notes = 23uL)
        assertEquals(511uL, almost.missing)
        assertEquals(0uL, almost.exposed)
        assertTrue(almost.protectedAll)
        assertEquals("All protected, room for ${digits(4_000_000uL - 7_331uL)} sat more", almost.says)
        assertEquals("Protect", protectLabel(almost.copy(covered = 0uL), null))
        assertEquals("New contract", protectLabel(almost, null))
        // The least payout itself is said, as before.
        val least = almost.copy(held = 7_331uL + 512uL)
        assertEquals(512uL, least.exposed)
        assertFalse(least.protectedAll)
        assertEquals("7,331 of 7,843 sat protected, 512 sat not", least.says)
        // Nothing protected, or no contract: any amount is said.
        assertEquals("100 sat not protected", HubCover(100uL, 0uL, 4_096uL, 1uL).says)
        assertEquals("Not protected", HubCover(100uL, 0uL, 0uL, 1uL).says)
        assertEquals(100uL, HubCover(100uL, 0uL, 4_096uL, 1uL).exposed)
        // Never suggested for what is not said.
        assertFalse(suggestProtecting(almost, hub(ContractTerms(100uL, 23_000uL, 1_005u, false, null)), null))
    }

    @Test
    fun the_hub_page_says_one_figure_when_all_counts_as_protected() {
        val all = HubCover(held = 7_842uL, covered = 7_331uL, caps = 4_000_000uL, notes = 3uL)
        assertEquals("7,331.15 sat", protectedNow(all, 7_331_000uL, 7_331_150uL))
        val some = all.copy(held = 9_000uL)
        assertEquals("7,331 of 9,000 sat", protectedNow(some, 7_331_000uL, 9_000_000uL))
        // Compared, so to the same decimals.
        assertEquals("7,331.000 of 7,331.150 sat", protectedNow(some, 7_331_000uL, 7_331_150uL))
    }

    @Test
    fun live_contracts_room_counts_once_per_hub_from_what_is_held() {
        val contracts = listOf(contract(one, 4_096uL, 3_000_000uL), contract(two, 1_000uL, 0uL, ContractState.Confirming))
        val held = listOf(Holding(one, 3_000_000uL, 0uL), Holding(two, 500_000uL, 0uL))
        assertEquals(1_096uL, liveRoom(contracts, held))
        assertEquals(0uL, liveRoom(emptyList(), held))
    }

    @Test
    fun protecting_is_suggested_from_the_smallest_contract_until_dismissed() {
        val fixed = hub(ContractTerms(4_096uL, 23_000uL, 1_005u, false, null))
        val ranged = hub(ContractTerms(4_096uL, 23_000uL, 1_005u, false, ContractRange(10_000uL, 1_000_000uL, 432u, 52_560u, 2u, 20_000uL, 1_000uL, 5_000u, 0u, 52_560u)))
        val cover = { missing: ULong -> HubCover(missing + 1_000uL, 1_000uL, 4_096uL, 3uL) }
        assertEquals(4_096uL, smallestContract(fixed))
        assertEquals(10_000uL, smallestContract(ranged))
        assertNull(smallestContract(hub(null)))
        assertFalse(suggestProtecting(cover(4_095uL), fixed, null))
        assertTrue(suggestProtecting(cover(4_096uL), fixed, null))
        assertFalse(suggestProtecting(cover(9_999uL), ranged, null))
        assertTrue(suggestProtecting(cover(10_000uL), ranged, null))
        // No contracts there: nothing to suggest.
        assertFalse(suggestProtecting(cover(1_000_000uL), hub(null), null))
        // Dismissed at 5,000: not again until more is not protected.
        assertFalse(suggestProtecting(cover(5_000uL), fixed, 5_000uL))
        assertFalse(suggestProtecting(cover(4_500uL), fixed, 5_000uL))
        assertTrue(suggestProtecting(cover(5_001uL), fixed, 5_000uL))
    }

    @Test
    fun a_contract_opening_adds_its_cover_and_her_part() {
        // Nothing held: her part joins, all of it covered, the rest room.
        val none = HubCover(0uL, 0uL, 0uL, 0uL)
        assertEquals(HubCover(2_094_006uL, 2_094_006uL, 4_194_303uL, 0uL), coverAfter(none, 4_194_303uL, 2_094_006uL))
        assertEquals("All protected, room for 2,100,297 sat more", coverAfter(none, 4_194_303uL, 2_094_006uL).says)
        // More held than it covers: the rest still not.
        val held = HubCover(10_000_000uL, 1_000_000uL, 1_048_575uL, 9uL)
        assertEquals(HubCover(10_500_000uL, 3_097_151uL, 3_145_726uL, 9uL), coverAfter(held, 2_097_151uL, 500_000uL))
    }
}
