package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.ContractSafety

class SafetyTest {
    @Test fun aPhoneOwnsItsMarginAndDaysAreOnlyAnEstimate() {
        // Counted in blocks, 144 a day on every network: Mutinynet's too.
        assertEquals(2_016u, exitMarginBlocks(14))
        assertEquals(1_008u, exitMarginBlocks(7))
    }

    @Test fun theSignedChallengeWindowIsShownAsEstimatedHours() {
        assertEquals(24u, checkInHours(144u, 600u))
        assertEquals(1u, checkInHours(6u, 600u))
        // The same blocks on Mutinynet, 30 seconds each: 72 minutes.
        assertEquals(1u, checkInHours(144u, 30u))
        assertEquals(24u, checkInHours(2_880u, 30u))
    }

    @Test fun aRecoveryPastAWeekIsTintedAndPastTwoWarnedOfYetAllOpen() {
        // Bitcoin's own windows: six days, quiet.
        assertEquals(0f, exitTint(864u, 600u))
        assertNull(exitWarning(864u, 600u))
        // A week exactly: still quiet; half way to two, half tinted.
        assertEquals(0f, exitTint(1_008u, 600u))
        assertEquals(0.5f, exitTint(1_512u, 600u))
        assertNull(exitWarning(1_512u, 600u))
        // Two weeks: fully tinted, not yet warned of; a block more, warned.
        assertEquals(1f, exitTint(2_016u, 600u))
        assertNull(exitWarning(2_016u, 600u))
        assertNotNull(exitWarning(2_017u, 600u))
        // The longest wallets take: tinted and warned of, never refused here.
        assertEquals(1f, exitTint(5_190u, 600u))
        assertNotNull(exitWarning(5_190u, 600u))
        // Counted in time: Mutinynet's blocks are 30 seconds each.
        assertEquals(0f, exitTint(17_280u, 30u))
        assertNull(exitWarning(40_320u, 30u))
        assertNotNull(exitWarning(40_321u, 30u))
    }

    @Test fun theLatestDayToActIsSaidInWordsAndItsBlockOnlyInAdvancedMode() {
        val s = ContractSafety(7_966u, 10_000u, 12u, 2_016u, 6u, 144u)
        val day = { block: UInt -> if (block > 7_966u) null else "Dec 3" }
        assertEquals("Dec 3", safetyStatus(s, 7_900, dayOf = day))
        assertEquals("Dec 3 · block 7966", safetyStatus(s, 7_900, advanced = true, dayOf = day))
        // Equality still fits: the day is today when no time is left to say.
        assertEquals("Today", safetyStatus(s, 7_966) { null })
        assertEquals("Act now", safetyStatus(s, 7_967, dayOf = day))
        assertEquals("Act now", safetyStatus(s, 7_967, advanced = true, dayOf = day))
        assertEquals("Not known yet", safetyStatus(s, 0, dayOf = day))
        assertEquals("Contract too short for your margin", safetyStatus(s.copy(requestBy = null), 100, dayOf = day))
    }
}
