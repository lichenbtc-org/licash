package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.CoinSendQuote
import org.licash.core.CoinSent
import org.licash.core.LicashException
import org.licash.core.SendableCoin
import org.licash.wallet.noNotesHeld

class CoinSendTest {
    private val coin = SendableCoin("ab".repeat(32) + ":1", 123_456uL, 800_000u, false)
    private val quote = CoinSendQuote(
        to = "bcrt1qrp33g0q5c5txsp9arysrx4k6zdkfs4nce4xj0gdcccefvpysxf3qzf4jry",
        pays = 120_000uL,
        fee = 3_456uL,
        feeRate = 12.5,
    )

    @Test
    fun a_coin_is_its_amount_and_says_nothing_more_once_in_a_block() {
        assertEquals(CoinRow("123,456 sat", null), coinRow(coin))
        assertEquals("Arriving", coinRow(coin.copy(height = 0u)).sub)
    }

    @Test
    fun the_coin_held_back_for_a_forced_closes_fees_is_warned_about_before_it_is_sent() {
        assertNull(coinWarning(coin))
        assertEquals(
            "This coin pays the fees if a contract has to be closed without the hub. " +
                "Without it, a forced close may have to wait for another coin.",
            coinWarning(coin.copy(feeCoin = true)),
        )
        // Still a coin like any other.
        assertEquals(CoinRow("123,456 sat", null), coinRow(coin.copy(feeCoin = true)))
    }

    @Test
    fun the_quote_says_what_they_get_the_fee_with_its_share_of_the_coin_and_where_to() {
        assertEquals(
            listOf(
                QuoteRow("They get", "120,000 sat", "coin-pays"),
                QuoteRow("Fee", "3,456 sat · 2.8%", "coin-fee"),
                QuoteRow("To", "bcrt1qrp33…3qzf4jry", "coin-to"),
            ),
            coinQuoteRows(quote),
        )
    }

    @Test
    fun a_sent_coin_is_sent_and_one_not_taken_yet_is_under_way_not_failed() {
        assertEquals(CoinOutcome(true, "Sent", "120,000 sat"), coinSentOutcome(CoinSent("t", true), quote))
        assertEquals(
            CoinOutcome(false, "Sending", "Bitcoin did not take it yet. The app tries again on its own."),
            coinSentOutcome(CoinSent("t", false), quote),
        )
    }

    @Test
    fun no_provider_paying_out_points_to_the_coins_only_when_there_are_some() {
        val none = LicashException.Invalid("no swap provider found pays 5000 sat out on Bitcoin now")
        assertTrue(coinsInstead(none, 1))
        assertFalse(coinsInstead(none, 0))
        // Any other failure is said as it is.
        assertFalse(coinsInstead(LicashException.Invalid("That is not a Bitcoin address."), 3))
        assertFalse(coinsInstead(LicashException.Unavailable("no swap provider found pays 5000 sat out on Bitcoin now"), 3))
    }

    @Test
    fun no_hub_holding_notes_points_to_the_coins_too_but_too_little_in_the_balance_does_not() {
        val nothing = LicashException.Invalid("no hub trusted holds notes")
        assertTrue(noNotesHeld(nothing))
        assertTrue(coinsInstead(nothing, 2))
        assertFalse(coinsInstead(nothing, 0))
        assertFalse(noNotesHeld(LicashException.Invalid("no hub trusted holds notes, really")))
        // Too little in the balance: its page offers the coins beside adding, not instead.
        assertFalse(coinsInstead(LicashException.Insufficient(5_000uL, 1_000uL), 3))
        assertEquals("Send a coin onchain instead", SEE_COINS)
    }

    @Test
    fun the_words_are_the_views() {
        assertEquals("Send this coin onchain", COIN_SEND_TITLE)
        assertEquals("Can't send onchain from Licash right now", COINS_INSTEAD_TITLE)
        assertEquals("Your bitcoin onchain can be sent from Money, one coin at a time.", COINS_INSTEAD_SAYS)
        assertEquals("See coins", COINS_INSTEAD_ACTION)
    }
}
