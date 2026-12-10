package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.ContractFit

class ChooseContractTest {
    @Test
    fun durations_are_whole_days_within_the_range() {
        assertEquals(432u, blocksAt(400f, 432u, 52_560u, 144u))
        assertEquals(26_208u, blocksAt(26_250f, 432u, 52_560u, 144u))
        assertEquals(26_352u, blocksAt(26_300f, 432u, 52_560u, 144u))
        assertEquals(52_560u, blocksAt(52_560f, 432u, 52_560u, 144u))
        assertEquals(1_000u, blocksAt(1_000f, 200u, 1_000u, 144u))
        assertEquals(200u, blocksAt(-5f, 200u, 1_000u, 144u))
    }

    @Test
    fun a_day_is_as_many_blocks_as_the_network_makes() {
        assertEquals(144u, blocksPerDay(600u))
        assertEquals(2_880u, blocksPerDay(30u))
        assertEquals(1u, blocksPerDay(0u).coerceAtMost(1u))
        // Mutinynet: 35 days of 30 second blocks, snapped to whole days, not of 144 blocks.
        assertEquals(2_880u * 3u, blocksAt(8_000f, 4_080u, 100_800u, 2_880u))
        assertEquals(100_800u, blocksAt(1e9f, 4_080u, 100_800u, 2_880u))
        assertEquals(4_080u, blocksAt(1_000f, 4_080u, 100_800u, 2_880u))
    }

    // A coin of 1,000,000 sat at a hub allowing 4 times the coin, as
    // contractFit: her part 970,000 sat, a cap of it or of what she asks
    // past it, up to 4,000,000.
    private fun fake(least: ULong): ContractFit? =
        maxOf(least, 970_000uL).takeIf { it <= 4_000_000uL }?.let { ContractFit(cap = it, funded = 970_000uL) }

    @Test
    fun the_cap_offered_is_her_part_or_what_she_asks_else_the_largest_allowed() {
        val most = 4_000_000uL
        // Her part only, the hub adding nothing.
        assertEquals(970_000uL, intentFit(1_000_000uL, 0uL, Intent.PAY, most, ::fake)?.cap)
        // Twice the coin: the hub funding the rest.
        assertEquals(2_000_000uL, intentFit(1_000_000uL, 0uL, Intent.BOTH, most, ::fake)?.cap)
        // The most it pays for.
        assertEquals(most, intentFit(1_000_000uL, 0uL, Intent.RECEIVE, most, ::fake)?.cap)
        // Asked any cap: that one.
        assertEquals(2_345_678uL, fitFor(2_345_678uL, most, ::fake)?.cap)
        // Past the largest allowed: the largest.
        assertEquals(most, fitFor(9_000_000uL, most, ::fake)?.cap)
        assertEquals(most, intentFit(1_000_000uL, 2_000_000uL, Intent.RECEIVE, most, ::fake)?.cap)
        // Below her part: her part.
        assertEquals(970_000uL, fitFor(5uL, most, ::fake)?.cap)
        assertNull(fitFor(1_000_000uL, most) { null })
    }

    @Test
    fun what_she_holds_at_the_hub_counts_toward_the_cover_suggested() {
        val most = 4_000_000uL
        // A small coin, 400,000 sat held there unprotected: twice both.
        assertEquals(1_400_000uL, intentFit(300_000uL, 400_000uL, Intent.BOTH, most, ::fake)?.cap)
        assertEquals(970_000uL, intentFit(300_000uL, 400_000uL, Intent.PAY, most, ::fake)?.cap)
    }

    @Test
    fun the_cover_asked_is_any_she_slides_to_in_thousands() {
        assertEquals(970_000uL, capAt(0f, 970_000uL, 4_000_000uL))
        assertEquals(4_000_000uL, capAt(9e9f, 970_000uL, 4_000_000uL))
        assertEquals(1_235_000uL, capAt(1_234_567f, 970_000uL, 4_000_000uL))
        // Its ends as they are, though not of a thousand.
        assertEquals(970_123uL, capAt(970_200f, 970_123uL, 4_000_000uL))
        assertEquals(131_071uL, capAt(5f, 131_071uL, 131_071uL))
    }

    @Test
    fun a_cap_is_chosen_only_with_three_positions_or_more() {
        assertEquals(1, capPositions(131_071uL, 131_071uL))
        assertEquals(2, capPositions(131_071uL, 131_582uL))
        assertEquals(2, capPositions(131_000uL, 132_000uL))
        assertEquals(3, capPositions(131_000uL, 132_001uL))
        assertEquals(3, capPositions(130_999uL, 132_000uL))
        assertEquals(3_031, capPositions(970_000uL, 4_000_000uL))
        assertFalse(capChoosable(131_071uL, 131_582uL))
        assertFalse(capChoosable(131_071uL, 131_071uL))
        assertTrue(capChoosable(131_071uL, 133_000uL))
    }

    // 3,000 sat and a sat of interest per 1,000 sat of the hub's part.
    private fun price(cap: ULong, funded: ULong) = 23_000uL + (cap - funded) / 1_000uL

    private val least = 131_071uL
    private val largest = 1_048_575uL

    // Any cap of `sat` at least, as contractCapAtLeast: none past the largest.
    private fun capAtLeast(sat: ULong): ULong? = maxOf(sat, least).takeIf { it <= largest }

    @Test
    fun with_no_coin_she_cashes_out_what_she_holds_unprotected_the_hub_adding_the_rest() {
        // A contract of her part, of `least` at least, as contractFit.
        val absorbing = { coin: ULong, atLeast: ULong ->
            val part = coin - 23_000uL
            val cap = maxOf(part, atLeast, least)
            // less the interest on the hub's part
            val funded = part - (cap - part) / 1_000uL
            ContractFit(cap, funded).takeIf { cap <= largest && funded in 1uL..cap }
        }
        // 200,000 sat held unprotected, all of it moved but 7,000 for the cash-out's fees:
        // her part of it, not half again it as mostly the hub's.
        assertEquals(7_000uL, cashOutRoom(200_000uL))
        assertEquals(3_000uL, cashOutRoom(3_000uL))
        val own = cashOutOwn(least, largest, 200_000uL, ::price, absorbing)
        assertEquals(170_000uL to 193_000uL, own?.let { it.cap to it.coin })
        // Too little for the smallest: what it takes, a little of hers.
        val small = price(least, FIXED_PART) + FIXED_PART
        assertEquals(least to small, cashOutOwn(least, largest, 5_000uL, ::price, absorbing)?.let { it.cap to it.coin })
        // More than the largest takes: the largest, all hers.
        val most = cashOutOwn(least, largest, 5_000_000uL, ::price, absorbing)
        assertEquals(price(largest, largest) + largest, most?.coin)
        // Nothing missing, or none taking it: none.
        assertNull(cashOutOwn(least, largest, 0uL, ::price, absorbing))
        assertNull(cashOutOwn(least, largest, 200_000uL, ::price) { _, _ -> null })
        // A hub pricing its least cap past its largest: none, not a crash.
        assertNull(cashOutOwn(least, largest, 200_000uL, { cap, _ -> if (cap == least) 10_000_000uL else 0uL }, absorbing))
        assertNull(cashOutOwn(least, least - 1uL, 200_000uL, ::price, absorbing))
    }

    @Test
    fun with_no_coin_she_cashes_out_one_paying_for_a_cover_of_what_she_holds() {
        fun first(missing: ULong, fit: (coin: ULong, least: ULong) -> ContractFit?) =
            cashOutAt(least, largest, missing, ::price, ::capAtLeast, missing + missing / 2uL, fit)
        // 300,000 sat held unprotected: half again is 450,000, the hub funding nearly all of it.
        val any = { coin: ULong, atLeast: ULong -> ContractFit(cap = atLeast, funded = coin - price(atLeast, FIXED_PART)) }
        assertEquals(CashOutFirst(450_000uL, price(450_000uL, FIXED_PART) + FIXED_PART, FIXED_PART), first(300_000uL, any))
        // More than the largest: the largest.
        assertEquals(largest, first(5_000_000uL, any)?.cap)
        // A hub bounding the cap by 2 times the coin: the least, else none.
        val bounded = { coin: ULong, atLeast: ULong ->
            atLeast.takeIf { it <= 2uL * coin || it == least }?.let { ContractFit(it, 1uL) }
        }
        assertEquals(least, first(300_000uL, bounded)?.cap)
        assertNull(first(300_000uL) { _, _ -> null })
        // Nothing missing there, nothing to protect.
        assertNull(first(0uL, any))
    }

    @Test
    fun what_protection_asks_says_the_day_it_ends() {
        assertEquals("Renew by May 21.", duty("May 21"))
    }

    @Test
    fun what_the_vault_is_for_sizes_it() {
        val most = 1_048_575uL
        // A hub taking caps up to its largest, her part 100,000 of a 131,071 least.
        val fit = { least: ULong -> ContractFit(cap = maxOf(least, 131_071uL), funded = 100_000uL).takeIf { it.cap <= most } }
        // 100,000 put in: the smallest contract, twice it, or the most the coin pays for.
        assertEquals(131_071uL, intentFit(100_000uL, 0uL, Intent.PAY, most, fit)?.cap)
        assertEquals(200_000uL, intentFit(100_000uL, 0uL, Intent.BOTH, most, fit)?.cap)
        assertEquals(most, intentFit(100_000uL, 0uL, Intent.RECEIVE, most, fit)?.cap)
        // Past the largest: the largest.
        assertEquals(most, intentFit(500_000uL, 400_000uL, Intent.BOTH, most, fit)?.cap)
        // To pay, her part only, whatever is not protected yet.
        assertEquals(0uL, intentLeast(100_000uL, 5_000_000uL, Intent.PAY, most))
        assertEquals(200_000uL, intentLeast(100_000uL, 0uL, Intent.BOTH, most))
        assertEquals(most, intentLeast(100_000uL, 0uL, Intent.RECEIVE, most))
        assertEquals(131_071uL, intentFit(100_000uL, 5_000_000uL, Intent.PAY, most, fit)?.cap)
        assertEquals(131_071uL, intentFit(500_000uL, 400_000uL, Intent.PAY, most, fit)?.cap)
        assertNull(intentFit(100_000uL, 0uL, Intent.PAY, most) { null })
    }

    @Test
    fun to_pay_says_the_smallest_contract_when_the_hubs_least_is_more_than_her_part() {
        assertEquals("Smallest contract here: 131,071 sat", intentSays(Intent.PAY, 131_071uL, 100_000uL, 131_071uL))
        // Her part is the contract: no such line.
        assertEquals(Intent.PAY.says, intentSays(Intent.PAY, 970_000uL, 970_000uL, 131_071uL))
        assertEquals(Intent.PAY.says, intentSays(Intent.PAY, 200_000uL, 150_000uL, 131_071uL))
        assertEquals(Intent.BOTH.says, intentSays(Intent.BOTH, 131_071uL, 100_000uL, 131_071uL))
        assertEquals("Covers what you put in. Costs the least.", Intent.PAY.says)
        assertEquals("Twice what you put in, so you can receive too.", Intent.BOTH.says)
        assertEquals("As much as this coin can pay for, to receive the most.", Intent.RECEIVE.says)
    }

    @Test
    fun only_pay_both_and_receive_are_offered() {
        assertEquals(listOf("Pay", "Both", "Receive"), Intent.entries.map { it.label })
    }

    @Test
    fun no_intent_saved_means_the_smallest_and_one_saved_is_kept() {
        assertEquals(Intent.PAY, intentOf(null))
        assertEquals(Intent.PAY, intentOf("something else"))
        assertEquals(Intent.RECEIVE, intentOf("RECEIVE"))
        assertEquals(Intent.BOTH, intentOf("BOTH"))
        assertEquals(Intent.PAY, intentOf("PAY"))
        // Kept by an older app: her part only, now to pay.
        assertEquals(Intent.PAY, intentOf("FITS"))
    }
}
