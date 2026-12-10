package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.LicashException

class BearerCheckTest {
    @Test
    fun a_round_looks_into_waiting_notes_at_most_once_every_five_minutes() {
        // Never yet: the first round that finds one waiting.
        assertTrue(bearerCheckDue(0L, 5_000L))
        assertFalse(bearerCheckDue(1_000L, 1_000L + BEARER_CHECK_MS - 1))
        assertTrue(bearerCheckDue(1_000L, 1_000L + BEARER_CHECK_MS))
    }

    @Test
    fun a_note_taken_by_someone_is_said_plainly() {
        assertEquals("Someone already took this bearer note.", explain(LicashException.BearerClaimed()))
    }
}
