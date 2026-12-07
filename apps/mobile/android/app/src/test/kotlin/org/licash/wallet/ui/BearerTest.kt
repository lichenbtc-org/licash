package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.BearerItem
import org.licash.core.BearerStatus
import org.licash.core.ScanRead

class BearerTest {
    private fun item(state: BearerStatus, reason: String? = null, createdAt: Long = 1_000L) = BearerItem(
        id = "ab", made = true, hub = "https://hub.example", amountMsat = 5_000_000uL, state = state, text = null,
        createdAt = createdAt, checkedAt = null, settledAt = null, reason = reason,
    )

    @Test
    fun a_note_says_where_it_stands_in_words() {
        assertEquals("Making", bearerState(item(BearerStatus.MAKING)))
        assertEquals("Waiting", bearerState(item(BearerStatus.WAITING)))
        assertEquals("Taking", bearerState(item(BearerStatus.TAKING)))
        assertEquals("Taken back", bearerState(item(BearerStatus.TAKEN_BACK)))
        assertEquals("Received", bearerState(item(BearerStatus.RECEIVED)))
        assertEquals("Claimed by someone", bearerState(item(BearerStatus.CLAIMED)))
    }

    @Test
    fun a_failed_note_says_why_if_it_is_known() {
        assertEquals("Failed", bearerState(item(BearerStatus.FAILED)))
        assertEquals("Failed", bearerState(item(BearerStatus.FAILED, reason = " ")))
        assertEquals("Failed: The hub refused", bearerState(item(BearerStatus.FAILED, reason = "the hub refused")))
    }

    @Test
    fun age_is_a_span_not_a_date() {
        assertEquals("just now", bearerAge(1_030L, 1_000L))
        assertEquals("just now", bearerAge(900L, 1_000L))
        assertEquals("5 min ago", bearerAge(1_300L, 1_000L))
        assertEquals("about 1 hour ago", bearerAge(1_000L + 3_600L, 1_000L))
        assertEquals("about 5 hours ago", bearerAge(1_000L + 5 * 3_600L, 1_000L))
        assertEquals("1 day ago", bearerAge(1_000L + 86_400L, 1_000L))
        assertEquals("3 days ago", bearerAge(1_000L + 3 * 86_400L, 1_000L))
        assertEquals("about 6 months ago", bearerAge(1_000L + 180 * 86_400L, 1_000L))
        // They never expire: a note may be years old.
        assertEquals("about 4 years ago", bearerAge(1_000L + 4 * 365 * 86_400L, 1_000L))
    }

    @Test
    fun a_row_says_its_state_and_age() {
        assertEquals("Waiting · 5 min ago", bearerRow(item(BearerStatus.WAITING), 1_300L))
    }

    @Test
    fun a_note_taken_already_is_said_not_offered() {
        assertEquals("You already took this bearer note.", bearerTaken(BearerStatus.RECEIVED))
        assertEquals("You already took this bearer note.", bearerTaken(BearerStatus.TAKEN_BACK))
        assertEquals("Someone already took this bearer note.", bearerTaken(BearerStatus.CLAIMED))
        assertNull(bearerTaken(BearerStatus.WAITING))
        assertNull(bearerTaken(null))
    }

    @Test
    fun taking_gives_the_amount_less_the_fee_if_known() {
        assertEquals(9_000uL, bearerGet(10_000uL, 1_000uL))
        assertEquals(10_000uL, bearerGet(10_000uL, null))
        assertEquals(0uL, bearerGet(1_000uL, 5_000uL))
    }

    @Test
    fun an_animated_code_loops_round_its_frames() {
        assertEquals(1, nextFrame(0, 3))
        assertEquals(2, nextFrame(1, 3))
        assertEquals(0, nextFrame(2, 3))
        // A static code has one frame: nothing to loop.
        assertEquals(0, nextFrame(0, 1))
        assertEquals(0, nextFrame(0, 0))
    }

    @Test
    fun a_frame_shows_as_long_as_the_core_says_but_never_too_briefly() {
        assertEquals(200L, frameDelay(200u))
        assertEquals(50L, frameDelay(0u))
        assertEquals(50L, frameDelay(10u))
    }

    @Test
    fun what_the_camera_reads_of_a_frame_maps_to_what_is_shown() {
        assertEquals(Reading.Plain, reading(ScanRead.NotAFrame))
        assertEquals(Reading.Progress(42), reading(ScanRead.Progress(42u)))
        assertEquals(Reading.Progress(99), reading(ScanRead.Progress(200u)))
        assertEquals(Reading.Whole("note"), reading(ScanRead.Complete("note")))
        assertEquals(Reading.Bad("Not a bearer note"), reading(ScanRead.Invalid("not a bearer note")))
        assertEquals("Reading animated code, 42%", readingWords(42))
    }
}
