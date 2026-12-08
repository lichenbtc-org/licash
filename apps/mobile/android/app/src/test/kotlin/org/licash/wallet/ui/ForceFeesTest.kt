package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.FeeCheck
import org.licash.core.ForceCloseFees

class ForceFeesTest {
    private fun fees(
        publication: FeeCheck,
        challenge: FeeCheck,
        shortfall: ULong? = null,
        read: Boolean = true,
    ) = ForceCloseFees(
        minimumRate = if (read) 2.0 else null,
        hourRate = if (read) 12.5 else null,
        publicationRate = 10.0,
        publication = publication,
        challengeRate = 1.5,
        challenge = challenge,
        challengeShortfall = shortfall,
    )

    /** Fees enough for both, and a coin for a challenge: nothing to warn of. */
    @Test
    fun nothing_is_said_of_fees_enough() {
        assertEquals(emptyList<String>(), forceFeeWarnings(fees(FeeCheck.ENOUGH, FeeCheck.ENOUGH)))
    }

    /** Each fee short of the rates now is said, with the rates, and so is a missing coin. */
    @Test
    fun fees_short_of_the_rates_now_are_said_with_them() {
        val said = forceFeeWarnings(fees(FeeCheck.TIGHT, FeeCheck.INSUFFICIENT, shortfall = 64_000uL))
        assertEquals(3, said.size)
        assertTrue(said[0], said[0].contains("up to 10 sat/vB") && said[0].contains("12.5 sat/vB"))
        assertTrue(said[1], said[1].contains("1.5 sat/vB") && said[1].contains("(2 sat/vB)"))
        assertTrue(said[2], said[2].contains("64,000 sat"))
        // No notes elsewhere to cash out for it: no promise that they are.
        assertTrue(said[2], !said[2].contains("cashed out"))
        val paid = forceFeeWarnings(fees(FeeCheck.ENOUGH, FeeCheck.ENOUGH, shortfall = 64_000uL), elsewhere = 64_000uL)
        assertTrue(paid.single(), paid.single().contains("notes of yours at other hubs are cashed out"))
    }

    /** A contract with no reserve says her own onchain coins pay the claim, and never a reserve. */
    @Test
    fun a_contract_with_no_reserve_says_her_coins_pay_the_claim() {
        for (check in listOf(FeeCheck.INSUFFICIENT, FeeCheck.TIGHT, FeeCheck.UNCHECKED)) {
            val said = forceFeeWarnings(fees(check, FeeCheck.ENOUGH), reserve = 0uL).single()
            assertTrue(said, said.contains("paid from your onchain coins") && !said.contains("reserve"))
        }
        assertEquals(emptyList<String>(), forceFeeWarnings(fees(FeeCheck.ENOUGH, FeeCheck.ENOUGH), reserve = 0uL))
        // With a reserve, or one not known, it is the reserve that pays.
        assertTrue(forceFeeWarnings(fees(FeeCheck.TIGHT, FeeCheck.ENOUGH), reserve = 25_000uL).single().contains("your reserve pays the claim"))
        assertTrue(forceFeeWarnings(fees(FeeCheck.TIGHT, FeeCheck.ENOUGH), reserve = null).single().contains("your reserve pays the claim"))
    }

    /** Rates not read, or no fees at all: said not checked, never as enough. */
    @Test
    fun fees_not_checked_are_said_so() {
        val said = forceFeeWarnings(fees(FeeCheck.UNCHECKED, FeeCheck.UNCHECKED, read = false))
        assertEquals(listOf("Network fees could not be checked now: your reserve pays the claim up to 10 sat/vB."), said)
        assertTrue(forceFeeWarnings(null).single().contains("could not be checked"))
    }
}
