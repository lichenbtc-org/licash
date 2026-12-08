package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.ContractFit
import org.licash.core.DepositCoin

/** The contract open sheet sized the same way whatever pays it: a coin held, or one bought with her balance. */
class ContractSizeTest {
    private val least = 131_071uL
    private val largest = 1_048_575uL

    // 23,000 sat and a sat of interest per 1,000 sat of the hub's part, the
    // reserve in it; a coin pays it and the rest is her part, as contractFit.
    private open class Fake(val least: ULong, val largest: ULong) : Terms {
        override fun price(cap: ULong, funded: ULong) = 23_000uL + (cap - funded) / 1_000uL

        override fun fit(coin: ULong, least: ULong): ContractFit? {
            if (coin <= 23_000uL) return null
            val part = coin - 23_000uL
            val cap = maxOf(part, least, this.least)
            val funded = part - (cap - part) / 1_000uL
            return ContractFit(cap, funded).takeIf { cap <= largest && funded in 1uL..cap }
        }

        override fun capAtLeast(sat: ULong) = maxOf(sat, least).takeIf { it <= largest }
        override fun maxCap(coin: ULong): ULong? = largest
    }

    private val terms = Fake(least, largest)
    private val coin = DepositCoin("ab:0", 300_000uL)

    private fun size(
        coin: DepositCoin?,
        missing: ULong,
        intent: Intent,
        asked: ULong? = null,
        less: Boolean = false,
        buys: Boolean = true,
        terms: Terms = this.terms,
    ) = sized(terms, least, largest, coin, missing, buys, intent, asked, less)

    @Test
    fun a_coin_held_is_sized_by_what_it_is_for_or_what_she_asks() {
        val pay = size(coin, 0uL, Intent.PAY)!!
        assertFalse(pay.bought)
        assertEquals(300_000uL, pay.value)
        // Her part only, then twice the coin and the most it pays for.
        assertEquals(277_000uL, pay.cap)
        assertEquals(277_000uL, pay.funded)
        assertEquals(600_000uL, size(coin, 0uL, Intent.BOTH)?.cap)
        assertEquals(largest, size(coin, 0uL, Intent.RECEIVE)?.cap)
        // Slid from her part's own to the largest.
        assertEquals(277_000uL to largest, pay.low to pay.high)
        assertEquals(600_000uL, size(coin, 0uL, Intent.PAY, asked = 600_000uL)?.cap)
        // Using less of her balance is for none held: a coin held pays the same.
        assertEquals(pay, size(coin, 0uL, Intent.PAY, less = true))
    }

    @Test
    fun with_no_coin_her_balance_buys_one_sized_the_same_three_ways() {
        // 200,000 sat held unprotected: all moved but 7,000 for the cash-out's fees.
        val pay = size(null, 200_000uL, Intent.PAY)!!
        assertTrue(pay.bought)
        assertEquals(CashOutFirst(170_000uL, 193_000uL, 170_000uL), CashOutFirst(pay.cap, pay.value, pay.funded))
        // The same coin, a larger cover: twice what is held and the most the coin pays for, the hub funding the rest.
        val both = size(null, 200_000uL, Intent.BOTH)!!
        assertEquals(193_000uL to 400_000uL, both.value to both.cap)
        assertEquals(193_000uL to largest, size(null, 200_000uL, Intent.RECEIVE)?.let { it.value to it.cap })
        assertEquals(170_000uL to largest, pay.low to pay.high)
        assertEquals(400_000uL, size(null, 200_000uL, Intent.PAY, asked = 400_000uL)?.cap)
    }

    @Test
    fun using_less_of_her_balance_at_both_is_what_mostly_the_hubs_was() {
        val less = size(null, 200_000uL, Intent.BOTH, less = true)!!
        // Twice what is held, as Both asks.
        val mostlyHubs = cashOutAt(least, largest, 200_000uL, terms::price, terms::capAtLeast, 400_000uL, terms::fit)!!
        assertEquals(CashOutFirst(less.cap, less.value, less.funded), mostlyHubs)
        assertEquals(400_000uL, less.cap)
        // Less of hers moved, costing more.
        val own = size(null, 200_000uL, Intent.BOTH)!!
        assertTrue(less.value < own.value)
        assertTrue(terms.price(less.cap, less.funded) > terms.price(own.cap, own.funded))
        // To pay, the same cover as of her own, of a coin of its price and a small part.
        assertEquals(170_000uL to 24_169uL, size(null, 200_000uL, Intent.PAY, less = true)?.let { it.cap to it.value })
        // As much as she asks, too.
        assertEquals(400_000uL, size(null, 200_000uL, Intent.PAY, asked = 400_000uL, less = true)?.cap)
        assertEquals(least to largest, less.low to less.high)
    }

    @Test
    fun with_no_coin_her_own_one_fitting_none_mostly_the_hubs_pays() {
        // A hub whose contracts take no coin past 100,000 sat.
        val small = object : Fake(least, largest) {
            override fun fit(coin: ULong, least: ULong) = if (coin > 100_000uL) null else super.fit(coin, least)
        }
        val s = size(null, 200_000uL, Intent.PAY, terms = small)!!
        assertEquals(least to 24_130uL, s.cap to s.value)
    }

    @Test
    fun nothing_pays_without_a_coin_unless_her_balance_buys_one() {
        assertNull(size(null, 200_000uL, Intent.PAY, buys = false))
        // Nothing protected or unprotected at the hub to move out.
        assertNull(size(null, 0uL, Intent.BOTH))
        // No contract takes the coin held.
        assertNull(size(DepositCoin("ab:0", 10_000uL), 0uL, Intent.PAY))
    }

    @Test
    fun what_the_hub_holds_after_counts_a_coin_bought_out_of_it() {
        val now = HubCover(held = 200_000uL, covered = 0uL, caps = 0uL, notes = 3uL)
        val bought = size(null, 200_000uL, Intent.PAY)!!
        // 193,000 moved out, 170,000 of it back, all of it covered.
        assertEquals(HubCover(177_000uL, 170_000uL, 170_000uL, 3uL), bought.after(now))
        // A coin held joins what is there.
        val held = size(coin, 200_000uL, Intent.PAY)!!
        assertEquals(coverAfter(now, held.cap, held.funded), held.after(now))
    }

    @Test
    fun a_renewal_covers_what_is_protected_again_in_place_of_it_not_on_top() {
        val now = HubCover(held = 200_000uL, covered = 200_000uL, caps = 200_000uL, notes = 3uL)
        val again = sized(terms, least, largest, null, 0uL, true, Intent.PAY, null, false, renewing = 200_000uL)!!
        val then = again.after(now)
        assertEquals(again.cap, then.caps)
        assertEquals(minOf(then.held, again.cap), then.covered)
        assertEquals(again.cap - then.covered, then.room)
        // Not a renewal: a coin bought for what is missing joins what is covered.
        val more = HubCover(held = 300_000uL, covered = 100_000uL, caps = 100_000uL, notes = 3uL)
        assertEquals(100_000uL + size(null, 200_000uL, Intent.PAY)!!.cap, size(null, 200_000uL, Intent.PAY)!!.after(more).caps)
    }

    @Test
    fun with_nothing_unprotected_what_is_protected_is_opened_again_from_her_balance() {
        // 200,000 sat all protected: no dead end, a contract of the same size, bought like one of what is missing.
        val again = sized(terms, least, largest, null, 0uL, true, Intent.PAY, null, false, renewing = 200_000uL)!!
        assertTrue(again.bought)
        assertEquals(size(null, 200_000uL, Intent.PAY), again)
        assertEquals(size(null, 200_000uL, Intent.BOTH)?.cap, sized(terms, least, largest, null, 0uL, true, Intent.BOTH, null, false, 200_000uL)?.cap)
        // A coin held pays it as it would, whatever is protected.
        assertEquals(size(coin, 0uL, Intent.PAY), sized(terms, least, largest, coin, 0uL, true, Intent.PAY, null, false, 200_000uL))
        // Truly nothing: none.
        assertNull(sized(terms, least, largest, null, 0uL, true, Intent.PAY, null, false, 0uL))
    }
}
