package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Kind
import org.licash.core.Holding
import org.licash.core.LnurlPay
import org.licash.core.PayQuote
import org.licash.core.PayoutQuote
import org.licash.core.State

class SendTest {
    private fun line(id: String, kind: Kind, state: State = State.PENDING) =
        Activity(id = id, kind = kind, state = state, amountMsat = 100_000uL, feeMsat = 0uL, detail = "", at = null)

    @Test
    fun a_payout_is_confirmed_with_the_whole_address() {
        val address = "bcrt1qrp33g0q5c5txsp9arysrx4k6zdkfs4nce4xj0gdcccefvpysxf3qzf4jry"
        assertEquals(address, payoutTo(address, own = false))
        assertEquals("This wallet", payoutTo(address, own = true))
    }

    @Test
    fun a_payment_under_way_is_followed_as_the_history_has_it_else_the_swap_it_waits_for() {
        val paying = line("ln", Kind.LIGHTNING)
        val now = paying.copy(state = State.DONE)
        assertEquals(now, underWay(paying, listOf(line("s", Kind.SWAP), now)))
        // Not in the history yet: as it was answered.
        assertEquals(paying, underWay(paying, emptyList()))
        // A code paid once a swap brings notes: the newest swap pending.
        val swap = line("s2", Kind.SWAP)
        assertEquals(swap, underWay(null, listOf(line("x", Kind.SENT), swap, line("s1", Kind.SWAP))))
        assertNull(underWay(null, listOf(line("s0", Kind.SWAP, State.DONE))))
    }

    @Test
    fun send_all_is_offered_for_a_code_asking_no_amount_at_a_hub_of_the_wallets_only() {
        assertTrue(offersAll(null, visit = false))
        assertFalse(offersAll(500_000uL, visit = false))
        assertFalse(offersAll(null, visit = true))
    }

    private fun payQuote(hub: String = "https://a.example", swapFrom: String? = null) = PayQuote(
        hub = hub, amountMsat = 90_000uL, feeMsat = 1_000uL, swapFrom = swapFrom,
        swappedMsat = 0uL, swapFeeMsat = 0uL, trusted = true,
    )

    private fun held(hub: String, available: ULong) = Holding(hub, available, 0uL)

    @Test
    fun a_code_with_a_reference_sends_no_typed_note() {
        assertNull(noteSent("order-7", ""))
        assertNull(noteSent("order-7", "  two coffees "))
        assertNull(noteSent("order-7", "order-7"))
    }

    @Test
    fun a_code_without_a_reference_sends_the_typed_note_as_before() {
        assertEquals("two coffees", noteSent(null, "  two \n coffees "))
        assertNull(noteSent(null, " \t"))
    }

    @Test
    fun a_quote_carries_the_codes_reference_and_memo_to_show() {
        val plain = payQuote()
        assertNull(plain.reference)
        assertNull(plain.memo)
        val named = plain.copy(reference = "order-7", memo = "Two coffees")
        assertEquals("order-7", named.reference)
        assertEquals("Two coffees", named.memo)
        assertNull(noteSent(named.reference, "any note"))
    }

    @Test
    fun send_all_says_what_stays_at_its_hub_from_what_was_read_there() {
        val all = allScope(payQuote(), listOf(held("https://b.example", 7_000uL), held("https://a.example/", 100_000uL)), others = true)
        assertEquals(9_000uL, all.left)
        assertTrue(all.others)
        // Nothing left once all of it goes.
        assertEquals(0uL, allScope(payQuote(), listOf(held("https://a.example", 91_000uL)), others = false).left)
        assertEquals(0uL, allScope(payQuote(), listOf(held("https://a.example", 50_000uL)), others = false).left)
    }

    @Test
    fun send_all_claims_no_remainder_it_does_not_know() {
        assertNull(allScope(payQuote(), null, others = false).left)
        assertNull(allScope(payQuote(), listOf(held("https://other.example", 5_000uL)), others = false).left)
        assertNull(allScope(payQuote(swapFrom = "https://b.example"), listOf(held("https://a.example", 5_000uL)), others = false).left)
    }

    @Test
    fun a_payment_on_bitcoin_arrives_a_block_after_those_awaited() {
        assertEquals("about 10 min", arrives(0u))
        assertEquals("about 20 min", arrives(1u))
        assertEquals("about 70 min", arrives(6u))
    }

    @Test
    fun a_code_is_shown_short_whatever_its_scheme_case_or_amount() {
        val body = "tlicash1qqqqsqpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqsabcdefgh"
        val short = "tlicash1…sqpqyq…cdefgh"
        assertEquals(short, shortCode("licash:$body"))
        assertEquals(short, shortCode(" licash:$body?amount=5000 "))
        assertEquals(short, shortCode("LICASH:${body.uppercase()}"))
        assertEquals(short, shortCode(body))
    }

    @Test
    fun codes_differing_only_in_the_wallets_address_are_shown_differently() {
        // The prefix, version, network byte and key prefix are the same in all wallets of a network.
        val same = "qqqq"
        val mine = "tlicash1${same}k3x9mwq7rrest0123456789acdefghjkl${"qpzry9"}"
        val theirs = "tlicash1${same}f8d2hv5ctrest0123456789acdefghjkl${"qpzry9"}"
        assertNotEquals(shortCode(mine), shortCode(theirs))
        assertEquals("tlicash1…k3x9mw…qpzry9", shortCode(mine))
        assertEquals("tlicash1…f8d2hv…qpzry9", shortCode(theirs))
        // On mainnet, too.
        assertEquals("licash1…k3x9mw…qpzry9", shortCode(mine.removePrefix("t")))
    }

    @Test
    fun the_first_step_has_a_mode_for_an_address_or_invoice_and_one_for_bearer_notes() {
        assertEquals(listOf("Address or invoice", "Bearer note"), listOf(ADDRESS_OR_INVOICE, BEARER_NOTE))
    }

    @Test
    fun a_short_text_or_a_bitcoin_address_keeps_its_two_ends() {
        assertEquals("bc1qxy2kgd…fjhx0wlh", shortCode("bitcoin:bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh?amount=1"))
        assertEquals("licash1qq", shortCode("licash1qq"))
    }

    @Test
    fun the_same_blocks_take_a_twentieth_of_the_time_on_mutinynet() {
        assertEquals("about 1 min", arrives(0u, 30u))
        assertEquals("about 1 min", arrives(1u, 30u))
        assertEquals("about 4 min", arrives(6u, 30u))
    }

    @Test
    fun a_lightning_address_takes_what_its_service_says() {
        val pay = LnurlPay(
            payee = "alice@pay.example", minMsat = 10_000uL, maxMsat = 1_000_000_000uL, description = null,
            callback = "https://pay.example/cb", metadata = "[]",
        )
        assertEquals("From 10 sat to 1,000,000 sat", takesWords(pay))
        // In msat, as the service says them.
        assertTrue(takes(pay, 10_000))
        assertTrue(takes(pay, 1_000_000_000))
        assertFalse(takes(pay, 9_999))
        assertFalse(takes(pay, 1_000_000_001))
        val tiny = pay.copy(minMsat = 1uL)
        assertEquals("From 0.001 sat to 1,000,000 sat", takesWords(tiny))
        assertTrue(takes(tiny, 1))
        assertFalse(takes(pay, 0))
        assertFalse(takes(pay, null))
    }

    private fun payout(amount: ULong, least: ULong) = PayoutQuote(
        address = "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", amount = amount, feeMsat = 0uL, providerFeeMsat = 0uL,
        claimFee = 0uL, lockFeeMsat = 0uL, leastAmount = least, hub = "hub", provider = "provider",
        providerName = null, depth = 0u,
    )

    @Test
    fun a_payout_says_the_least_the_address_gets_only_when_fees_may_eat_into_it() {
        assertEquals("At least 7,600 sat arrives", spikeLeast(payout(8_000uL, 7_600uL)))
        assertNull(spikeLeast(payout(8_000uL, 8_000uL)))
    }
}
