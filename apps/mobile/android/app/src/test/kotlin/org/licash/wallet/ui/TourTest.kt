package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TourTest {
    @Test
    fun the_tour_tells_the_vault_in_five_pages() {
        assertEquals(5, SLIDES.size)
        assertEquals("Bitcoin is like gold", SLIDES.first().title)
        assertEquals("Yours is backed by a contract", SLIDES[3].title)
        assertTrue(SLIDES[3].line.startsWith("Real bitcoin is locked for you alone."))
        // Its last page says the vault by what it protects: what is beyond it is plainly not.
        assertEquals("Your contract protects your balance", SLIDES.last().title)
        assertTrue(SLIDES.last().line.contains("protected up to that amount"))
        // Never insurance, which pays at an insurer's discretion: the vault pays for sure.
        assertTrue(SLIDES.none { "${it.title} ${it.line}".contains("insur", ignoreCase = true) })
        assertFalse(VAULT_MEANS.contains("insur", ignoreCase = true))
        // Not as room to be paid, nor in notes and reserves.
        assertTrue(SLIDES.none { "${it.title} ${it.line}".contains("room", ignoreCase = true) })
        assertTrue(SLIDES.none { "${it.title} ${it.line}".contains("reserve", ignoreCase = true) })
        // Never claims, tokens or a vault: a person has not met them yet.
        assertTrue(SLIDES.none { "${it.title} ${it.line}".contains(Regex("claim|token|vault", RegexOption.IGNORE_CASE)) })
    }

    @Test
    fun a_token_alone_is_a_promise_and_the_contract_is_tied_to_the_balance() {
        assertTrue(SLIDES[2].line.contains("only a promise (an IOU)"))
        assertFalse(SLIDES.any { it.line.contains("only its promise") })
        // What the contract does for the balance, said once, on the page that names it.
        assertTrue(SLIDES[3].line.contains("If the hub fails, you take your balance back onchain."))
    }

    @Test
    fun the_tour_has_no_figures_dates_or_jargon() {
        for ((at, slide) in SLIDES.withIndex()) {
            val said = "${slide.title} ${slide.line}"
            // No ratio of tokens to gold, no amounts, no expiry.
            assertFalse(said, said.any(Char::isDigit))
            // "contract" is the one word of Bitcoin the last two pages teach: the gold pages before them never say it.
            val jargon = listOf("note", "contract", "expir", "block", "sat", "Lightning", "—", "--").filter { at < 3 || it != "contract" }
            for (word in jargon) {
                assertFalse("$word in $said", said.contains(word, ignoreCase = true))
            }
        }
    }

    @Test
    fun the_full_tour_keeps_its_five_pictures_in_order() {
        assertEquals(listOf(0, 1, 2, 3, 4), SLIDES.map { it.picture })
    }

    @Test
    fun a_fresh_install_is_told_in_three_pages_on_the_tours_own_pictures() {
        assertEquals(listOf("Pay like cash", "Keep payments private", "Stay in control"), ONBOARDING_SLIDES.map { it.title })
        assertEquals(listOf(2, 5, 3), ONBOARDING_SLIDES.map { it.picture })
        assertTrue(ONBOARDING_SLIDES.all { it.picture in 0..5 })
    }

    @Test
    fun the_short_tour_leads_with_payments_and_limits_recovery_to_the_protected_balance() {
        assertTrue(ONBOARDING_SLIDES[0].line.contains("Lightning"))
        assertTrue(ONBOARDING_SLIDES.last().line.contains("cold storage"))
        assertTrue(ONBOARDING_SLIDES.last().line.contains("recover your protected balance"))
    }

    @Test
    fun the_short_tour_has_no_figures_jargon_or_hardware_wallets() {
        for (slide in ONBOARDING_SLIDES) {
            val said = "${slide.title} ${slide.line}"
            assertFalse(said, said.any(Char::isDigit))
            val avoided = Regex("insur|claim|token|vault|hardware|expir|block|\\bsat\\b", RegexOption.IGNORE_CASE)
            assertFalse(said, avoided.containsMatchIn(said))
        }
    }
}
