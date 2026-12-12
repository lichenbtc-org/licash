package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.FeeCheck
import org.licash.core.ForceCloseFees
import org.licash.core.SendableCoin
import org.licash.wallet.CLOSE_TOO_LATE
import org.licash.wallet.NOTES_UNRECEIVED

class ForceGuideTest {
    private val coin = SendableCoin("ab".repeat(32) + ":1", 123_456uL, 800_000u, false)

    private fun fees(shortfall: ULong?) = ForceCloseFees(
        minimumRate = 2.0,
        hourRate = 12.5,
        publicationRate = 10.0,
        publication = FeeCheck.ENOUGH,
        challengeRate = 1.5,
        challenge = FeeCheck.ENOUGH,
        challengeShortfall = shortfall,
    )

    @Test
    fun a_contract_without_reserve_and_without_coins_is_told_before_the_hub_goes_silent() {
        assertEquals(NO_FEE_COINS_SAYS, forceReadiness(0uL, fees(null), emptyList()))
        assertNull(forceReadiness(0uL, fees(null), listOf(coin)))
    }

    @Test
    fun an_unread_or_unknown_reserve_proves_nothing() {
        assertNull(forceReadiness(0uL, null, null))
        assertNull(forceReadiness(null, fees(null), emptyList()))
        assertNull(forceReadiness(25_000uL, fees(null), emptyList()))
    }

    @Test
    fun a_coin_to_keep_for_a_challenge_is_said_with_its_size() {
        val said = forceReadiness(25_000uL, fees(64_000uL), listOf(coin))
        assertTrue(said, said != null && said.contains("64,000 sat"))
    }

    @Test
    fun a_close_that_failed_leads_to_a_forced_one_unless_it_only_asks_to_wait_or_is_too_late() {
        assertFalse(offersForce(null))
        assertFalse(offersForce(NOTES_UNRECEIVED))
        assertFalse(offersForce(CLOSE_TOO_LATE))
        assertFalse(offersForce("This hub runs a different version."))
        assertTrue(offersForce(org.licash.wallet.HUB_UNREACHABLE))
        assertTrue(offersForce("the hub did not answer"))
    }

    @Test
    fun a_force_close_says_what_pays_its_fees_by_the_reserve_it_knows() {
        val none = forceSays("Hub", 3_000uL, "in days", 0uL)
        val some = forceSays("Hub", 3_000uL, "in days", 25_000uL)
        val unknown = forceSays("Hub", 3_000uL, "in days", null)
        assertTrue(none[1], none[1].contains("no reserve of yours") && none[1].contains("can't be started"))
        assertTrue(some[1], some[1].contains("from your reserve in the contract"))
        assertTrue(unknown[1], unknown[1].contains("if it holds one") && unknown[1].contains("otherwise"))
        assertTrue(none[0], none[0].contains("Your 3,000 sat there") && none[0].contains("back onchain in days"))
        // Public, on deadlines, and final: said whatever the reserve.
        for (said in listOf(none, some, unknown)) {
            assertTrue(said[2], said[2].contains("anyone can see") && said[2].contains("deadlines"))
        }
        assertTrue(FORCE_FINAL.contains("cannot be canceled"))
    }
}
