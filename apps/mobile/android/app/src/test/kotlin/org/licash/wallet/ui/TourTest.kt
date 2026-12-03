package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TourTest {
    @Test
    fun the_tour_tells_the_vault_in_five_pages() {
        assertEquals(5, SLIDES.size)
        assertEquals("Bitcoin is gold in a vault", SLIDES.first().title)
        // Its last page says the vault by what it protects: what is beyond it is plainly not.
        assertEquals("Your vault protects your tokens", SLIDES.last().title)
        assertTrue(SLIDES.last().line.contains("protected up to that amount"))
        // Never insurance, which pays at an insurer's discretion: the vault pays for sure.
        assertTrue(SLIDES.none { "${it.title} ${it.line}".contains("insur", ignoreCase = true) })
        assertFalse(VAULT_MEANS.contains("insur", ignoreCase = true))
        // Not as room to be paid, nor in notes and reserves.
        assertTrue(SLIDES.none { "${it.title} ${it.line}".contains("room", ignoreCase = true) })
        assertTrue(SLIDES.none { "${it.title} ${it.line}".contains("reserve", ignoreCase = true) })
        // Tokens, never claims.
        assertTrue(SLIDES.none { "${it.title} ${it.line}".contains("claim", ignoreCase = true) })
    }

    @Test
    fun the_tour_has_no_figures_dates_or_jargon() {
        for (slide in SLIDES) {
            val said = "${slide.title} ${slide.line}"
            // No ratio of tokens to gold, no amounts, no expiry.
            assertFalse(said, said.any(Char::isDigit))
            for (word in listOf("note", "contract", "expir", "block", "sat", "Lightning", "—", "--")) {
                assertFalse("$word in $said", said.contains(word, ignoreCase = true))
            }
        }
    }
}
