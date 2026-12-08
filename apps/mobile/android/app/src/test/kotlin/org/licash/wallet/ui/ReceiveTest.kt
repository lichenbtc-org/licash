package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Contract
import org.licash.core.ContractState
import org.licash.core.DonationAddress
import org.licash.core.Kind
import org.licash.core.LightningInvoice
import org.licash.core.State

class ReceiveTest {
    @Test
    fun the_ways_to_be_paid_are_those_the_hubs_make_possible() {
        assertEquals(listOf(Way.CODE, Way.BITCOIN), ways(lightning = false, silent = false))
        assertEquals(listOf(Way.LIGHTNING, Way.CODE, Way.BITCOIN), ways(lightning = true, silent = false))
        assertEquals(listOf(Way.CODE, Way.BITCOIN, Way.SILENT), ways(lightning = false, silent = true))
        assertEquals(
            listOf("Lightning invoice", "Licash address", "Onchain address", "Silent payment address"),
            ways(lightning = true, silent = true).map { it.label },
        )
    }

    @Test
    fun an_amount_is_asked_for_with_an_invoice_any_wallet_pays_where_a_hub_takes_lightning() {
        assertEquals(Way.LIGHTNING, picked(amount = 500, lightning = true))
        // Any amount, or no hub taking Lightning: the wallet's code.
        assertEquals(Way.CODE, picked(amount = null, lightning = true))
        assertEquals(Way.CODE, picked(amount = 500, lightning = false))
    }

    @Test
    fun an_invoice_asks_the_amount_entered_and_says_what_the_wallet_gets() {
        // No fee: nothing to say.
        assertNull(invoiceWords(4_000_000u, 4_000_000u, 4_000_000u))
        // The provider's fee in it, to the msat.
        assertEquals("You get 3,997 sat, the provider's fee taken", invoiceWords(4_000_000u, 4_000_000u, 3_997_000u))
        assertEquals("You get 3,979.9 sat, the provider's fee taken", invoiceWords(4_000_000u, 4_000_000u, 3_979_900u))
        // Short, where no amount and its fee come to it exactly.
        assertEquals(
            "The payer pays 100,001 sat\nYou get 100,000 sat, the provider's fee taken",
            invoiceWords(100_002_000u, 100_001_000u, 100_000_000u),
        )
    }

    @Test
    fun lightning_waits_on_the_providers_asked_where_no_hub_takes_it() {
        assertEquals(
            listOf(Way.LIGHTNING to "Looking for a provider…"),
            closedWays(
                lightning = false,
                silent = true,
                donations = true,
                lookingForDonations = false,
                lookingForLightning = true,
            ),
        )
        // Found: open, through it.
        assertEquals(emptyList<Pair<Way, String>>(), closedWays(true, true, true, false, lookingForLightning = true))
    }

    @Test
    fun lightning_is_open_while_providers_are_still_asked_and_closed_once_none_is_found() {
        // A tap on it while still asking goes on to the amount at once.
        assertTrue(lightningOpen(null))
        assertTrue(lightningOpen(true))
        assertFalse(lightningOpen(false))
        assertEquals(Way.LIGHTNING, ways(lightning = lightningOpen(null), silent = false).first())
        assertEquals(Way.LIGHTNING, picked(amount = 500, lightning = lightningOpen(null)))
    }

    @Test
    fun a_memo_is_its_words_one_space_apart_and_none_if_blank() {
        assertNull(memoOf(""))
        assertNull(memoOf("  \n\t "))
        assertEquals("Lunch on Friday", memoOf("  Lunch \n on\tFriday "))
        assertEquals(MAX_MEMO, memoOf("x".repeat(MAX_MEMO + 5))?.length)
    }

    @Test
    fun a_way_not_open_says_why() {
        assertEquals(
            listOf(
                Way.LIGHTNING to "No provider takes Lightning now",
                Way.SILENT to "Your hubs don't index silent payments",
                Way.DONATIONS to "Looking for a provider…",
            ),
            closedWays(lightning = false, silent = false, donations = false, lookingForDonations = true),
        )
        assertEquals(
            listOf(Way.DONATIONS to "No provider takes donations now"),
            closedWays(lightning = true, silent = true, donations = false, lookingForDonations = false),
        )
        assertEquals(emptyList<Pair<Way, String>>(), closedWays(true, true, donations = true, lookingForDonations = false))
    }

    @Test
    fun a_donation_address_is_another_way_once_a_provider_takes_donations() {
        assertEquals(
            listOf(Way.CODE, Way.BITCOIN, Way.DONATIONS),
            ways(lightning = false, silent = false, donations = true),
        )
        assertEquals(Way.DONATIONS, ways(lightning = true, silent = true, donations = true).last())
        // Never picked for an amount: asked for.
        assertEquals(Way.LIGHTNING, picked(amount = 500, lightning = true))
    }

    @Test
    fun a_donation_address_says_who_pays_it_on_and_for_what() {
        val address = DonationAddress(
            lnurl = "LNURL1DP68GURN8GHJ7",
            provider = "https://swaps.example/",
            name = null,
            feeBaseMsat = 2_000u,
            feePpm = 5_000u,
            minMsat = 100_000u,
            maxMsat = 1_000_000_000u,
            stocked = true,
            reachable = true,
        )
        assertEquals("Paid to you in notes by swaps.example, less its fee of 2 sat + 0.5%.", donationWords(address))
        assertEquals(
            "Paid to you in notes by Swaps, with no fee. " +
                "It can't take donations right now: payers are refused until it can.",
            donationWords(address.copy(name = "Swaps", feeBaseMsat = 0u, feePpm = 0u, stocked = false)),
        )
        // Unheard: shown as kept, the phone perhaps offline.
        assertEquals(
            "Paid to you in notes by swaps.example, less its fee of 2 sat + 0.5%. " +
                "It isn't answering right now: payers may be refused until it does.",
            donationWords(address.copy(stocked = false, reachable = false)),
        )
        // A fee in parts of a sat, in its decimals.
        assertEquals(
            "Paid to you in notes by swaps.example, less its fee of 0.5 sat + 0.5%.",
            donationWords(address.copy(feeBaseMsat = 500u)),
        )
    }

    @Test
    fun a_donation_address_shows_its_lightning_address_only_registered_for_it() {
        val address = DonationAddress(
            lnurl = "LNURL1DP68GURN8GHJ7",
            provider = "https://swaps.example/",
            name = null,
            feeBaseMsat = 2_000u,
            feePpm = 5_000u,
            minMsat = 100_000u,
            maxMsat = 1_000_000_000u,
            stocked = true,
            reachable = true,
        )
        // Never registered: none, the LNURL alone.
        assertEquals(null, donationName(address, null))
        // Kept from before, shown at once.
        val kept = address.copy(address = "0123456789abcdef@swaps.example")
        assertEquals("0123456789abcdef@swaps.example", donationName(kept, null))
        // Registered when shown: that one, for this LNURL only.
        assertEquals("0123456789abcdef@swaps.example", donationName(address, address.lnurl to "0123456789abcdef@swaps.example"))
        assertEquals(null, donationName(address, "LNURL1OTHER" to "fedcba9876543210@swaps.example"))
    }

    @Test
    fun a_lightning_address_is_offered_for_its_fee_only_where_none_is_registered() {
        val address = DonationAddress(
            lnurl = "LNURL1DP68GURN8GHJ7",
            provider = "https://swaps.example/",
            name = null,
            feeBaseMsat = 2_000u,
            feePpm = 5_000u,
            minMsat = 100_000u,
            maxMsat = 1_000_000_000u,
            stocked = true,
            reachable = true,
            nameFeeMsat = 1_000_000u,
        )
        assertEquals("Get a Lightning Address (1,000 sat)", buyNameLabel(address, null))
        // Free, unreachable, kept or registered when shown: none offered.
        assertEquals(null, buyNameLabel(address.copy(nameFeeMsat = 0u), null))
        assertEquals(null, buyNameLabel(address.copy(reachable = false), null))
        assertEquals(null, buyNameLabel(address.copy(address = "0123456789abcdef@swaps.example"), null))
        assertEquals(null, buyNameLabel(address, address.lnurl to "0123456789abcdef@swaps.example"))
    }

    @Test
    fun receive_has_a_tab_for_licash_lightning_and_bitcoin_and_the_rest_under_other() {
        assertEquals(listOf("Licash", "Lightning", "Onchain"), TABS.map { it.second })
        assertEquals(listOf(Way.CODE, Way.LIGHTNING, Way.BITCOIN), TABS.map { it.first })
        assertEquals(listOf("Licash", "Lightning", "Onchain", "Other"), TAB_NAMES)
    }

    @Test
    fun the_other_tab_lists_the_ways_with_no_tab_of_their_own() {
        val all = ways(lightning = true, silent = true, donations = true, address = true)
        assertEquals(listOf(Way.SILENT, Way.DONATIONS, Way.ADDRESS), otherWays(all))
        assertEquals(emptyList<Way>(), otherWays(ways(lightning = true, silent = false)))
        // The ways closed are listed the same: none of the tabs among them.
        val closed = closedWays(lightning = false, silent = false, donations = false, lookingForDonations = false)
        assertEquals(listOf(Way.SILENT, Way.DONATIONS), otherWays(closed.map { it.first }))
    }

    @Test
    fun the_other_tab_stands_out_while_listed_or_while_one_of_its_ways_is_shown() {
        assertEquals(0, tabIndex(Way.CODE, listing = false))
        assertEquals(1, tabIndex(Way.LIGHTNING, listing = false))
        assertEquals(2, tabIndex(Way.BITCOIN, listing = false))
        assertEquals(3, tabIndex(Way.SILENT, listing = false))
        assertEquals(3, tabIndex(Way.DONATIONS, listing = false))
        assertEquals(3, tabIndex(Way.CODE, listing = true))
    }

    @Test
    fun receive_opens_on_the_way_asked_for_if_open_else_the_one_picked() {
        val open = ways(lightning = false, silent = false)
        // From a hub page asking for an address on Bitcoin.
        assertEquals(Way.BITCOIN, shownWay(Way.BITCOIN, open, amount = null, lightning = false))
        assertEquals(Way.BITCOIN, shownWay(Way.BITCOIN, open, amount = 500, lightning = true))
        // Nothing asked for: picked for the amount.
        assertEquals(Way.CODE, shownWay(null, open, amount = null, lightning = false))
        assertEquals(Way.LIGHTNING, shownWay(null, ways(true, false), amount = 500, lightning = true))
        // Asked for and not open: the one picked.
        assertEquals(Way.CODE, shownWay(Way.SILENT, open, amount = null, lightning = false))
    }

    @Test
    fun the_bitcoin_tab_shows_the_bare_address() {
        assertEquals("BITCOIN:BCRT1QABC", bareQr("bcrt1qabc", null))
        assertEquals("BITCOIN:BCRT1QABC?amount=0.00050000", bareQr("bcrt1qabc", 50_000L))
    }

    @Test
    fun an_amount_asked_on_bitcoin_is_rounded_up_to_a_whole_sat() {
        assertEquals(0L, satAsked(0L))
        assertEquals(1L, satAsked(1L))
        assertEquals(1L, satAsked(1_000L))
        assertEquals(2L, satAsked(1_001L))
        assertEquals(50_000L, satAsked(50_000_000L))
    }

    private fun contract(state: ContractState) = Contract(
        id = "c", hub = "https://hub.example", state = state, mock = false, cap = 131_071uL, price = 1_000uL,
        funded = 0uL, fundedReceived = false, paidFrom = 50_000uL, protectsUntil = 2_000u, closesAt = 2_100u,
        funding = null, createdAt = 1L, coversMsat = 0uL, step = null, transfer = null,
    )

    @Test
    fun what_a_hub_is_paid_with_no_vault_is_said_unprotected_each_time() {
        assertTrue(RECEIVED_UNPROTECTED.contains("not protected"))
        // Paid into a hub: its notes, on its word alone.
        for (way in listOf(Way.CODE, Way.LIGHTNING, Way.DONATIONS)) {
            assertTrue("$way", unprotectedWay(way, emptyList()))
            assertTrue("$way", unprotectedWay(way, listOf(contract(ContractState.Closed))))
            // A vault protecting, or being set up to: not said.
            for (state in listOf(ContractState.Opening, ContractState.Confirming, ContractState.Protecting)) {
                assertFalse("$way $state", unprotectedWay(way, listOf(contract(state))))
            }
        }
        // On Bitcoin it is hers; a bridge account says whose word it is held on.
        for (way in listOf(Way.BITCOIN, Way.SILENT, Way.ADDRESS)) assertFalse("$way", unprotectedWay(way, emptyList()))
    }

    @Test
    fun an_invoice_paid_opens_its_line_of_the_history_as_soon_as_it_is_said() {
        val paid = LightningInvoice(
            hash = "ab", hub = "https://hub.example", amountMsat = 5_000uL, request = null, asksMsat = null,
            state = State.DONE, reason = null,
        )
        // Not in the history yet: as the invoice says.
        val said = invoiceLine(emptyList(), paid)
        assertEquals(Activity("ab", Kind.INVOICE, State.DONE, 5_000uL, 0uL, "https://hub.example", null), said)
        // In it: as it has it, not a line of another kind with the same id.
        val line = said.copy(feeMsat = 7uL, at = 1_700_000_000L)
        val other = said.copy(kind = Kind.LIGHTNING)
        assertEquals(line, invoiceLine(listOf(other, line), paid))
    }
}
