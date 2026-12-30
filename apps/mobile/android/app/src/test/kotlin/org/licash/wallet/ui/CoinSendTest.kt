package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.CoinSendQuote
import org.licash.core.CoinSent
import org.licash.core.ContractQuote
import org.licash.core.ContractTerms
import org.licash.core.DepositCoin
import org.licash.core.Hub
import org.licash.core.HubRoom
import org.licash.core.NoOffer
import org.licash.core.Rate
import org.licash.core.LicashException
import org.licash.core.SendableCoin
import org.licash.wallet.MOVE_UNPROTECTED
import org.licash.wallet.explain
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
    fun where_a_contract_has_no_reserve_the_fee_coin_warning_says_no_forced_close_starts_without_coins() {
        val fee = coin.copy(feeCoin = true)
        assertEquals(COIN_FEE_COIN_NO_RESERVE_SAYS, coinWarning(fee, noReserve = true))
        assertEquals(COIN_FEE_COIN_SAYS, coinWarning(fee, noReserve = false))
        assertTrue(COIN_FEE_COIN_NO_RESERVE_SAYS.contains("can't force it closed at all"))
        assertNull(coinWarning(coin, noReserve = true))
    }

    @Test
    fun the_quote_says_what_they_get_the_fee_with_its_share_of_the_coin_and_where_to() {
        assertEquals(
            listOf(
                QuoteRow("They get", "120,000 sat", "coin-pays"),
                QuoteRow("Fee", "3,456 sat · 2.8%", "coin-fee"),
                QuoteRow("To", quote.to, "coin-to"),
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
    fun a_coin_answers_only_a_payout_that_could_not_be_made_not_one_under_way_or_any_other_failure() {
        assertTrue(coinFallback(LicashException.Insufficient(5_000uL, 1_000uL)))
        assertTrue(coinFallback(LicashException.OutsideRange(10_000uL, 100_000uL)))
        assertTrue(coinFallback(LicashException.Invalid("no swap provider found pays 5000 sat out on Bitcoin now")))
        assertTrue(coinFallback(LicashException.Invalid("no hub trusted holds notes")))
        assertTrue(coinFallback(LicashException.Invalid("Can't send from the 0.9 sat at this hub after fees.")))
        assertTrue(coinFallback(LicashException.Invalid("no hub it names is one trusted holding 5000 sat and the fee")))
        assertFalse(coinFallback(LicashException.Pending("a payment is under way")))
        assertFalse(coinFallback(LicashException.Invalid("That is not a Bitcoin address.")))
        assertFalse(coinFallback(LicashException.Unavailable("hub unreachable")))
    }

    @Test
    fun a_coin_is_set_against_what_was_asked_never_passed_for_it() {
        assertEquals(CoinGap("None", null), coinGap(50_000uL, 50_000uL))
        assertEquals(
            CoinGap("1,000 sat more", "This sends 1,000 sat more than the 49,000 sat you asked."),
            coinGap(50_000uL, 49_000uL),
        )
        assertEquals(
            CoinGap("5,000 sat less", "This sends 5,000 sat less than the 55,000 sat you asked."),
            coinGap(50_000uL, 55_000uL),
        )
        // Everything asked: one coin is never that, said so.
        assertEquals(
            CoinGap("Only this coin", "You asked to send everything. This sends only this coin, 50,000 sat."),
            coinGap(50_000uL, null),
        )
    }

    @Test
    fun a_coin_to_choose_says_what_the_address_gets_its_fee_and_the_difference() {
        val pick = CoinPick(coin, quote)
        assertEquals(
            CoinRow("120,000 sat", "From a 123,456 sat coin, fee 3,456 sat. Difference: 20,000 sat more"),
            coinPickRow(pick, 100_000uL),
        )
        assertEquals(
            CoinRow("120,000 sat", "From a 123,456 sat coin, fee 3,456 sat. Difference: None"),
            coinPickRow(pick, 120_000uL),
        )
        assertEquals("Only this coin", coinGap(quote.pays, null).value)
    }

    @Test
    fun the_target_keeps_the_address_and_the_amount_asked_as_they_were() {
        val target = CoinTarget(quote.to, 100_000uL)
        assertEquals(quote.to, target.address)
        assertEquals(100_000uL, target.asked)
        assertNull(CoinTarget(quote.to, null).asked)
        assertEquals("Everything", COIN_ASKED_ALL)
        assertTrue(COIN_INSTEAD_SAYS.contains("more or less than you asked"))
        assertTrue(COINS_INSTEAD_SAYS.contains("no hub or provider"))
        assertEquals("See coins", COINS_INSTEAD_ACTION)
    }

    @Test
    fun the_words_are_the_views() {
        assertEquals("Send this coin onchain", COIN_SEND_TITLE)
        assertEquals("Can't send onchain from Licash now", COINS_INSTEAD_TITLE)
    }

    private val quote2 = ContractQuote(
        hub = "https://hub.example",
        price = 23_000uL,
        cap = 131_071uL,
        blocks = 1_000u,
        protectsFor = 820u,
        mock = false,
        coin = 10_000_000uL,
        download = 100_100_000uL,
        range = null,
        afterAssert = 180u,
        coins = emptyList(),
        suggestedCap = 15_000_000uL,
        suggestedBlocks = 26_280u,
        dust = 330uL,
        exitBlocks = 864u,
    )

    @Test
    fun a_contract_opens_with_a_coin_only_where_the_hub_has_room_and_one_takes_it_whole() {
        val takes = { _: ContractQuote -> listOf(DepositCoin(coin.coin, coin.value)) }
        val none = { _: ContractQuote -> emptyList<DepositCoin>() }
        val opens = hub(contracts = true)
        assertTrue(canOpenWith(opens, HubRoom.OPEN, quote2, coin, takes))
        // Offered, but not for this coin; or no quote read yet.
        assertFalse(canOpenWith(opens, HubRoom.OPEN, quote2, coin, none))
        assertFalse(canOpenWith(opens, HubRoom.OPEN, quote2, coin.copy(coin = "cd:0")) { listOf(DepositCoin(coin.coin, coin.value)) })
        assertFalse(canOpenWith(opens, HubRoom.OPEN, null, coin, takes))
        // A hub that opens none, or says it is full or cannot fund one.
        assertFalse(canOpenWith(hub(contracts = false), null, quote2, coin, takes))
        assertFalse(canOpenWith(opens, HubRoom.FULL, quote2, coin, takes))
        assertFalse(canOpenWith(opens, HubRoom.UNFUNDED, quote2, coin, takes))
    }

    @Test
    fun moving_a_coin_defaults_to_the_largest_the_first_of_equals() {
        val a = coin.copy(coin = "aa:0", value = 5_000uL)
        val b = coin.copy(coin = "bb:0", value = 9_000uL)
        val c = coin.copy(coin = "cc:0", value = 9_000uL)
        assertEquals(b, largestCoin(listOf(a, b, c)))
        assertEquals(a, largestCoin(listOf(a)))
        assertNull(largestCoin(emptyList()))
        assertEquals("Move 9,000 sat", moveCoinLabel(b))
        assertEquals("Use this coin", moveCoinLabel(b, several = true))
    }

    private fun hub(url: String = "https://hub.example", contracts: Boolean = false) = Hub(
        url = url, feeBaseMsat = 0uL, feeOutputMsat = 0uL,
        silent = false, mailbox = false, lockFee = Rate(0uL, 0uL), refundFee = Rate(0uL, 0uL),
        contracts = if (contracts) ContractTerms(4_096uL, 23_000uL, 1_005u, false, null) else null,
    )

    @Test
    fun a_coin_moves_to_hubs_that_open_contracts() {
        val a = hub("https://a.example", contracts = true)
        val b = hub("https://b.example", contracts = true)
        val none = hub("https://c.example")
        assertEquals(listOf(a, b), moveHubs(listOf(a, none, b)))
        // None says so: all, a swap provider may take it for one that does not.
        assertEquals(listOf(none), moveHubs(listOf(none)))
    }

    @Test
    fun the_hub_to_start_at_is_one_with_room_else_the_first() {
        val a = hub("https://a.example", contracts = true)
        val b = hub("https://b.example", contracts = true)
        val c = hub("https://c.example")
        // A contract with room for the coin: its hub, whichever comes first.
        assertEquals(c, defaultMoveHub(listOf(a, b, c), mapOf(c.url to 5_000uL), 5_000uL))
        assertEquals(a, defaultMoveHub(listOf(a, b, c), mapOf(a.url to 9_000uL, c.url to 9_000uL), 5_000uL))
        // None: the first.
        assertEquals(a, defaultMoveHub(listOf(a, b, c), mapOf(a.url to 4_999uL), 5_000uL))
        assertEquals(a, defaultMoveHub(listOf(a), emptyMap(), 5_000uL))
        assertNull(defaultMoveHub(emptyList(), emptyMap(), 5_000uL))
    }

    @Test
    fun a_move_its_contracts_would_not_protect_is_refused_in_a_sentence() {
        assertEquals(MOVE_UNPROTECTED, explain(LicashException.Unprotected("https://hub.example")))
    }

    @Test
    fun adding_is_recommended_when_the_contracts_have_room_else_a_contract_when_one_opens() {
        assertEquals(MoveAdvice(MoveWay.ADD, "Your contract covers it"), moveAdvice(roomy = true, canOpen = true, live = true, costly = false))
        assertEquals(MoveAdvice(MoveWay.ADD, "Your contract covers it"), moveAdvice(roomy = true, canOpen = false, live = true, costly = false))
        assertEquals(MoveAdvice(MoveWay.OPEN, "Your contracts would not cover it"), moveAdvice(roomy = false, canOpen = true, live = true, costly = false))
        assertEquals(MoveAdvice(MoveWay.OPEN, "No contract covers it yet"), moveAdvice(roomy = false, canOpen = true, live = false, costly = false))
        // No contract to open: adding is all there is, nothing to recommend.
        assertEquals(MoveAdvice(MoveWay.ADD, null), moveAdvice(roomy = false, canOpen = false, live = true, costly = false))
    }

    @Test
    fun a_costly_contract_is_never_recommended_and_says_why_as_home_does() {
        val why = notOffered(NoOffer.Costly)
        assertEquals(MoveAdvice(MoveWay.ADD, why), moveAdvice(roomy = false, canOpen = true, live = true, costly = true))
        assertEquals(MoveAdvice(MoveWay.ADD, why), moveAdvice(roomy = false, canOpen = true, live = false, costly = true))
        assertEquals(MoveAdvice(MoveWay.ADD, "Your contract covers it"), moveAdvice(roomy = true, canOpen = true, live = true, costly = true))
        assertEquals(MoveAdvice(MoveWay.ADD, null), moveAdvice(roomy = false, canOpen = false, live = true, costly = true))
    }

    @Test
    fun a_coin_is_offered_only_the_ways_that_can_be_done() {
        assertEquals(MoveOffer.BOTH, moveOffer(addable = true, canOpen = true, settled = true))
        assertEquals(MoveOffer.ADD, moveOffer(addable = true, canOpen = false, settled = false))
        // Nothing takes it there: the contract alone, with no choice to make.
        assertEquals(MoveOffer.OPEN, moveOffer(addable = false, canOpen = true, settled = true))
        // Neither, said once the contract's quote is read, not before.
        assertEquals(MoveOffer.NONE, moveOffer(addable = false, canOpen = false, settled = true))
        assertEquals(MoveOffer.READING, moveOffer(addable = false, canOpen = false, settled = false))
    }

    @Test
    fun the_move_words_are_the_views() {
        assertEquals("Move to Licash", MOVE_COIN_TITLE)
        assertEquals("Coin", MOVE_COIN_CHOOSE)
        assertEquals("Move it to Licash to use it there.", MOVE_COIN_SAYS)
        assertEquals("This coin is too small to bring in here.", MOVE_COIN_TOO_SMALL)
        assertEquals("This hub takes no coins now.", MOVE_HUB_TAKES_NONE)
    }
}
