package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Kind
import org.licash.core.LicashException
import org.licash.core.PayoutRange
import org.licash.core.State

class FormatTest {
    @Test
    fun a_reason_is_a_sentence_with_its_amounts_grouped() {
        assertEquals(
            "Hub takes at most 5,000,000 sat, not 12,000,000 sat",
            plain("hub takes at most 5000000 sat, not 12000000 sat"),
        )
        // Short amounts and other numbers stay as they are.
        assertEquals("Lock expires at block 1200, 500 sat", plain("lock expires at block 1200, 500 sat"))
    }

    @Test
    fun a_hub_with_no_room_for_a_vault_is_said_as_that() {
        for (refusal in listOf(
            "The hub's wallet funds 0 sat of a contract at most now",
            "hub.example: the hub's wallet funds 100,000 sat of a contract at most now",
            "The hub has 64 contracts live, its most: later",
            "Too many openings under way: later",
            "too many openings signed and not funded: later",
        )) {
            assertEquals(refusal, HUB_NO_ROOM, openFailure(refusal))
        }
        assertTrue(HUB_NO_ROOM.contains("another hub"))
        // Anything else as it was said.
        assertEquals("The price is above the most you set", openFailure("The price is above the most you set"))
    }

    @Test
    fun a_vault_closed_before_its_funded_notes_are_received_is_said_to_wait() {
        for (refusal in listOf(
            "the notes she funded it with are not received yet: closed early, they would be lost",
            "The notes she funded it with are not received yet: closed early, they would be lost",
        )) {
            assertEquals(refusal, NOTES_UNRECEIVED, closeFailure(refusal))
        }
        assertTrue(NOTES_UNRECEIVED.contains("Try closing it again"))
        // Anything else as it was said.
        assertEquals("its F is not buried in the chain yet", closeFailure("its F is not buried in the chain yet"))
    }

    @Test
    fun a_close_too_near_the_end_is_said_plainly_with_what_to_do() {
        for (refusal in listOf(
            "too near the end of this contract to close it with the hub",
            "Couldn't close it: Too near the end of this contract to close it with the hub",
        )) {
            assertEquals(refusal, CLOSE_TOO_LATE, closeFailure(refusal))
        }
        assertTrue(CLOSE_TOO_LATE.contains("Cash out"))
        for (word in listOf("fold", "force", "claim")) assertFalse(word, CLOSE_TOO_LATE.contains(word))
    }

    @Test
    fun no_bridge_to_keep_is_said_briefly() {
        assertEquals("No bridge found. Add one by its address below.", explain(LicashException.NoBridge()))
    }

    @Test
    fun a_hub_charging_more_than_agreed_is_named_and_where_to_approve_it() {
        val said = explain(org.licash.core.LicashException.FeesRaised("https://hub.example:8443"))
        assertEquals(
            "hub.example:8443 raised its fees since your contract there opened. " +
                "Approve them in Settings, under Hubs, to pay there.",
            said,
        )
    }

    @Test
    fun a_fee_says_what_it_is_of_the_amount() {
        assertEquals(null, share(0uL, 100uL))
        assertEquals(null, share(5uL, 0uL))
        // Below 0.01% a share is ppm, as every rate is.
        assertEquals("1 ppm", share(1uL, 1_000_000uL))
        assertEquals("99 ppm", share(99uL, 1_000_000uL))
        assertEquals("0.01%", share(100uL, 1_000_000uL))
        assertEquals("<1 ppm", share(1uL, 10_000_000uL))
        assertEquals("0.24%", share(24uL, 10_000uL))
        assertEquals("1%", share(1uL, 100uL))
        assertEquals("1.2%", share(12uL, 1_000uL))
        assertEquals("5%", share(1uL, 20uL))
        assertEquals("10%", share(999uL, 10_000uL))
        assertEquals("13%", share(1uL, 8uL))
        assertEquals("3,000%", share(30uL, 1uL))
        // From 10% whole numbers, and 100% only for all of it.
        assertEquals("12%", share(123uL, 1_000uL))
        assertEquals("100%", share(1_000uL, 1_000uL))
        assertEquals("99%", share(999_700uL, 1_000_000uL))
        assertEquals("99%", share(995_000uL, 1_000_000uL))
        assertEquals("99%", share(994_000uL, 1_000_000uL))
        assertEquals("120%", share(6uL, 5uL))
        assertEquals("3 ppm", percent(3uL))
        assertEquals("99 ppm", percent(99uL))
        assertEquals("0.01%", percent(100uL))
        assertEquals("0.5%", percent(5_000uL))
        assertEquals("1.2%", percent(12_345uL))
        assertEquals("0.012%", percent(123uL))
        assertEquals("100%", percent(1_000_000uL))
        assertEquals("0%", percent(0uL))
        assertEquals("12 sat · 0.24%", feeOf(12uL, 5_000uL))
        assertEquals("0 sat", feeOf(0uL, 5_000uL))
        assertEquals("12.5 sat · 0.25%", msatFeeOf(12_500uL, 5_000_000uL))
    }

    @Test
    fun compared_amounts_all_show_three_decimals_when_any_has_a_fraction() {
        assertEquals(listOf("1 sat", "2 sat"), msatGroup(listOf(1_000uL, 2_000uL)))
        assertEquals(listOf("1.500 sat", "2.000 sat", "0.001 sat"), msatGroup(listOf(1_500uL, 2_000uL, 1uL)))
        assertEquals(listOf("12,345.000 sat", "0.500 sat"), msatGroup(listOf(12_345_000uL, 500uL)))
        // A lone amount is said by msat, trimmed.
        assertEquals("1.5 sat", msat(1_500uL))
        assertEquals(emptyList<String>(), msatGroup(emptyList()))
    }

    @Test
    fun a_note_taken_adds_its_amount_less_its_fee_to_the_balance() {
        fun line(amount: ULong, fee: ULong) =
            Activity(id = "a", kind = Kind.RECEIVED, state = State.DONE, amountMsat = amount, feeMsat = fee, detail = "", at = null)
        assertEquals(20_000uL, line(22_000uL, 2_000uL).gained)
        assertEquals(22_000uL, line(22_000uL, 0uL).gained)
        assertEquals(0uL, line(1_000uL, 5_000uL).gained)
        // Said as it is, whole sats with no decimals, its fee after.
        assertEquals("22 sat", msat(22_000uL))
        assertEquals("Received 22 sat, fee 2 sat", "Received ${msat(22_000uL)}${feeAfter(2_000uL)}")
        assertEquals("", feeAfter(0uL))
    }

    @Test
    fun an_amount_in_msat_is_said_in_sat_with_its_decimals() {
        assertEquals("0 sat", msat(0uL))
        assertEquals("0.001 sat", msat(1uL))
        assertEquals("0.5 sat", msat(500uL))
        assertEquals("0.05 sat", msat(50uL))
        assertEquals("1 sat", msat(1_000uL))
        assertEquals("12,345.5 sat", msat(12_345_500uL))
        assertEquals("12,345.678", msatDigits(12_345_678uL))
        assertEquals("18,446,744,073,709,551.615 sat", msat(ULong.MAX_VALUE))
        assertEquals(5_000uL, satToMsat(5uL))
        assertEquals(ULong.MAX_VALUE, satToMsat(ULong.MAX_VALUE / 999uL))
    }

    @Test
    fun a_balance_too_small_for_a_code_is_said_in_plain_words() {
        assertEquals(
            "Your balance can't pay 5,000 sat and its fee here.",
            plain("no hub it names is one trusted holding 5000 sat and the fee"),
        )
        assertEquals(
            "Your balance can't pay 20 sat and its fee here.",
            plain("no hub it names is one trusted holding 20 sat and the fee"),
        )
        // Part of a sat, as the core writes it.
        assertEquals(
            "Your balance can't pay 0.5 sat and its fee here.",
            plain("no hub it names is one trusted holding 0.5 sat and the fee"),
        )
        // A code that once said where to pay on Bitcoin instead says no more of it.
        assertEquals(
            "Your balance can't pay 1,500 sat and its fee here.",
            plain("no hub it names is one trusted holding 1500 sat and the fee: pay tb1qexample on Bitcoin"),
        )
    }

    @Test
    fun money_at_another_hub_no_swap_brings_is_said_apart_from_too_little() {
        val reason = "no hub it names is one trusted holding 500 sat and the fee: pay tb1qexample on Bitcoin, " +
            "and no swap provider found brings 501 sat to http://hub.example now"
        assertEquals(
            "Your money is at another hub than the payee's, and no one can move it there right now. Try later.",
            plain(reason),
        )
        assertFalse(noHub(LicashException.Invalid(reason)))
    }

    @Test
    fun an_onion_service_is_told_by_its_host() {
        assertTrue(onion("http://abc.onion"))
        assertTrue(onion("http://ABC.ONION:8080/v1"))
        assertFalse(onion("https://onion.example/x.onion"))
        assertFalse(onion("https://hub.example"))
    }

    @Test
    fun no_provider_is_said_without_naming_providers() {
        assertEquals(
            "No one can send onchain right now. Try later.",
            plain("no swap provider found pays 20000 sat out on Bitcoin now"),
        )
        assertEquals(
            "No one can move 1,500 sat between your hubs right now. Try less, or later.",
            plain("no swap provider found moves 1500 sat from http://a:1 to http://b:2 now"),
        )
    }

    @Test
    fun the_core_saying_on_bitcoin_is_said_onchain() {
        assertEquals("Not an onchain address: no address it names", plain("not an address on Bitcoin: no address it names"))
        assertEquals("15,000 sat is too little to pay onchain", plain("15000 sat is too little to pay on Bitcoin"))
        assertEquals("Provider p takes no deposits onchain", plain("provider p takes no deposits on Bitcoin"))
        // Bitcoin elsewhere, as the network or the money, stays.
        assertEquals("Not connected to Bitcoin yet", plain("not connected to Bitcoin yet"))
        assertEquals("Bitcoin is not reached yet", onchain("Bitcoin is not reached yet"))
    }

    @Test
    fun an_amount_outside_what_providers_pay_out_is_said_with_the_range_and_the_nearest_allowed() {
        assertTrue(noPayout(LicashException.Invalid("no swap provider found pays 21000 sat out on Bitcoin now")))
        assertFalse(noPayout(LicashException.Invalid("not an address")))
        val range = PayoutRange(least = 38_400uL, most = 10_000_000uL)
        assertEquals("The smallest onchain payment is 38,400 sat.", payoutRangeSaid(range, 21_000uL))
        assertEquals("The largest onchain payment is 10,000,000 sat.", payoutRangeSaid(range, 20_000_000uL))
        assertEquals("Onchain payments here are 38,400 to 10,000,000 sat.", payoutRangeSaid(range, null))
        assertEquals("The smallest onchain payment is 38,400 sat", payoutLeastSaid(range))
        // Below the least: raised to it. Above the most: lowered to it.
        assertEquals(38_400uL, nearestAllowed(21_000uL, range))
        assertEquals(10_000_000uL, nearestAllowed(20_000_000uL, range))
        // Within it, all of it, or no range known: nothing to offer.
        assertNull(nearestAllowed(38_400uL, range))
        assertNull(nearestAllowed(10_000_000uL, range))
        assertNull(nearestAllowed(null, range))
        assertNull(nearestAllowed(21_000uL, null))
    }

    @Test
    fun a_typed_refusal_is_said_without_reading_the_core_text() {
        assertEquals(
            "The smallest onchain payment is 32,300 sat.",
            payoutRangeSaid(PayoutRange(32_300uL, 10_000_000uL), 5_000uL),
        )
        assertEquals(
            "Your contract at hub.example ends too soon for this. Renew it first.",
            explain(LicashException.ContractEndsSoon("https://hub.example")),
        )
        assertEquals(
            "Onchain payments here are 32,300 to 10,000,000 sat.",
            explain(LicashException.OutsideRange(32_300uL, 10_000_000uL)),
        )
    }

    @Test
    fun a_payout_failing_is_one_sentence_not_the_cores() {
        val core = LicashException.Invalid("a lock at https://hub expiring at 3662252 is owed its refund at depth 3 only after block 3662138")
        assertEquals("The payment didn't go through.", payoutFailedSaid(core))
        assertEquals("Couldn't reach the provider. Try again in a moment.", payoutFailedSaid(LicashException.Unavailable("down")))
    }

    @Test
    fun a_hub_that_fails_is_said_plainly_and_never_in_the_transports_words() {
        val timeout = "Http://qydin6.onion: over Tor: tor: tor operation timed out: Failed to obtain hidden service circuit to x"
        assertEquals("Couldn't reach the hub. Try again.", explain(LicashException.Unavailable(timeout)))
        val lookup = "hub https://notahub is unavailable: over Tor: tor: remote hostname lookup failed"
        assertEquals("No hub at that address. Check it.", explain(LicashException.Unavailable(lookup)))
        assertEquals("This hub runs a different version.", explain(LicashException.Invalid("Hub https://h.example: keyset framing")))
        assertEquals("Not enough funds", explain(LicashException.Invalid("not enough funds")))
    }
}
