package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Bridge
import org.licash.core.BridgeApp
import org.licash.core.BudgetPeriod
import org.licash.core.Dust
import org.licash.core.DustPlace
import org.licash.core.ImportedNotes
import org.licash.core.LicashException
import org.licash.core.State
import org.licash.wallet.NO_BRIDGE
import org.licash.wallet.explain
import org.licash.wallet.msatOf
import org.licash.core.TopUpRules

class BridgesTest {
    private fun bridge(name: String?) =
        Bridge("https://bridge.example.org:8443", name, "https://hub.example", false, null, null, true, null, 0L)

    private fun app(pay: Boolean, receive: Boolean, budget: ULong? = null, period: BudgetPeriod? = null, revoked: Boolean = false) =
        BridgeApp("ab", "Zapper", pay, receive, null, budget, period, 20_000uL, null, revoked, 0L)

    @Test
    fun a_connection_copied_says_who_may_read_it_and_for_how_long() {
        org.junit.Assert.assertTrue(URI_COPIED.contains("other apps can read the clipboard"))
        org.junit.Assert.assertTrue(URI_COPIED.contains("a minute"))
        assertEquals(60_000L, SECRET_KEPT_MS)
    }

    @Test
    fun a_bridge_is_named_as_it_says_else_by_its_host() {
        assertEquals("Mine", bridgeName(bridge("Mine")))
        assertEquals("bridge.example.org:8443", bridgeName(bridge(null)))
        assertEquals("bridge.example.org:8443", bridgeName(bridge("  ")))
    }

    @Test
    fun rules_are_taken_only_when_they_top_up_to_more_than_they_start_below() {
        // Typed in sat, kept in msat.
        assertEquals(TopUpRules(1_000_000uL, 5_000_000uL, 10_000_000uL, null), rulesOf("1,000", " 5000", "10000", ""))
        assertEquals(TopUpRules(0uL, 5_000uL, 5_000uL, 2_000uL), rulesOf("0", "5", "5", "2"))
        assertEquals(TopUpRules(500uL, 1_500uL, 5_000uL, 100uL), rulesOf("0.5", "1.5", "5", "0.1"))
        assertNull(rulesOf("6000", "5000", "10000", ""))
        assertNull(rulesOf("0", "0", "10000", ""))
        assertNull(rulesOf("1", "5", "0", ""))
        assertNull(rulesOf("1", "5", "5", "x"))
        assertNull(rulesOf("", "5", "5", ""))
    }

    @Test
    fun rules_and_apps_are_said_in_words() {
        assertEquals("Topped up by hand", rulesWords(null))
        assertEquals(
            "Below 1,000 sat, up to 5,000 sat, 10,000 sat a day at most",
            rulesWords(TopUpRules(1_000_000uL, 5_000_000uL, 10_000_000uL, null)),
        )
        assertEquals("Pays and is paid", appWords(app(pay = true, receive = true)))
        assertEquals("Is paid", appWords(app(pay = false, receive = true)))
        assertEquals("Pays, 20 sat of 100 sat a week", appWords(app(true, false, 100_000uL, BudgetPeriod.WEEKLY)))
        assertEquals("Pays, 20 sat of 100 sat", appWords(app(true, false, 100_000uL, BudgetPeriod.NEVER)))
        assertEquals("Revoked", appWords(app(true, true, revoked = true)))
    }

    @Test
    fun a_zap_key_is_said_short_or_none() {
        assertEquals("None", zapKeyWords(null))
        assertEquals(
            "npub180cvv07…yjh6w6",
            zapKeyWords("npub180cvv07tjdrrgpa0j7j7tmnyl2yr6yr7l8j4s3evf6u64th6gkwsyjh6w6"),
        )
    }

    @Test
    fun an_app_that_pays_starts_with_ten_thousand_sat_a_week() {
        assertEquals("10000", DEFAULT_APP_BUDGET_SAT)
        assertEquals(10_000_000uL, msatOf(DEFAULT_APP_BUDGET_SAT))
        assertEquals(BudgetPeriod.WEEKLY, PERIODS[1].first)
    }

    @Test
    fun an_import_says_what_it_added_and_left_out() {
        assertEquals("3 notes worth 100 sat imported", importedWords(ImportedNotes("ab", 3u, 100_000uL, 0u, 0u)))
        assertEquals(
            "0 notes worth 0 sat imported, 3 imported before, 1 of a hub you don't use left out",
            importedWords(ImportedNotes("ab", 0u, 0uL, 3u, 1u)),
        )
        assertEquals(
            "2 notes worth 50 sat imported, and 1 stuck payments worth 30.5 sat, claimable once expired",
            importedWords(ImportedNotes("ab", 2u, 50_000uL, 0u, 0u, 1u, 30_500uL)),
        )
    }

    @Test
    fun the_account_offered_says_it_is_custodial_and_how_the_wallet_chooses() {
        org.junit.Assert.assertTrue(BRIDGES_MEANS.contains("rests on its operator's word"))
        org.junit.Assert.assertTrue(BRIDGE_CHOSEN.contains("at a hub you use"))
        org.junit.Assert.assertTrue(BRIDGE_CHOSEN.contains("else the cheapest"))
        org.junit.Assert.assertTrue(BRIDGE_CHOSEN.contains("After a restore"))
    }

    @Test
    fun a_typed_amount_is_sat_to_the_msat_or_none() {
        assertEquals(1_500_000uL, msatOf(" 1,500 "))
        assertEquals(1_500uL, msatOf("1.5"))
        assertEquals(1uL, msatOf("0.001"))
        assertEquals(500uL, msatOf(".5"))
        assertEquals(12_000uL, msatOf("12."))
        assertNull(msatOf(""))
        assertNull(msatOf("."))
        assertNull(msatOf("-3"))
        assertNull(msatOf("1.0001"))
        assertNull(msatOf("1.2.3"))
        assertNull(msatOf("99999999999999999999"))
    }

    private val hub = "https://hub.example"

    @Test
    fun a_top_up_short_at_the_bridges_hub_says_where_and_that_other_hubs_do_not_count() {
        val said = moveFailure(Move.TOP_UP, LicashException.Insufficient(5_000uL, 1_000uL), hub)
        assertTrue(said.startsWith("Not enough at hub.example: 5 sat needed with the fee, 1 sat there."))
        assertTrue(said.contains("another hub is not used"))
        val refused = LicashException.Invalid(
            "a top-up of 50 sat in notes at the bridge's hub, https://hub.example: the wallet uses it and holds that much there, its fee on top",
        )
        assertTrue(moveFailure(Move.TOP_UP, refused, hub).startsWith("You don't hold that much at hub.example"))
    }

    @Test
    fun a_withdrawal_the_account_cannot_cover_says_so_not_that_the_network_failed() {
        val refused = LicashException.Invalid("bridge https://b.example refused: insufficient balance: 21000 msat asked, fee included")
        assertEquals(
            "The account holds too little for this and the hub's fee. Try a little less.",
            moveFailure(Move.WITHDRAW, refused, hub),
        )
    }

    @Test
    fun a_move_that_did_not_reach_the_bridge_or_hub_says_to_check_the_balance() {
        val said = moveUnreachable(hub)
        assertTrue(said.contains("hub.example"))
        assertTrue(said.contains("Check the balance"))
        assertEquals(said, moveFailure(Move.TOP_UP, LicashException.Unavailable("connection refused"), hub))
        assertEquals(said, moveFailure(Move.WITHDRAW, LicashException.Invalid("error sending request: timed out"), hub))
        assertEquals(said, moveFailure(Move.WITHDRAW, LicashException.Failed("request timed out"), hub))
    }

    @Test
    fun other_failures_are_said_as_everywhere_else() {
        assertEquals(
            explain(LicashException.Invalid("a top-up of more than 0 sat")),
            moveFailure(Move.TOP_UP, LicashException.Invalid("a top-up of more than 0 sat"), hub),
        )
        assertEquals(NO_BRIDGE, moveFailure(Move.WITHDRAW, LicashException.NoBridge(), hub))
        assertEquals(
            explain(LicashException.Insufficient(5_000uL, 1_000uL)),
            moveFailure(Move.WITHDRAW, LicashException.Insufficient(5_000uL, 1_000uL), hub),
        )
    }

    @Test
    fun a_withdrawal_the_bridge_could_not_pay_is_a_failure_in_the_sheet() {
        assertEquals("Withdrawn", withdrawSaid(State.DONE).getOrNull())
        assertEquals("Withdrawing", withdrawSaid(State.PENDING).getOrNull())
        val failed = withdrawSaid(State.FAILED).exceptionOrNull()
        assertTrue(failed is LicashException.Failed)
        assertEquals(
            "The bridge could not pay it. Check its balance, then try again.",
            moveFailure(Move.WITHDRAW, failed!!, hub),
        )
    }

    @Test
    fun a_move_says_which_hub_it_is_at_and_that_a_withdrawal_needs_room_for_the_fee() {
        assertTrue(moveMeans(Move.TOP_UP, hub, 7_000uL).contains("notes at hub.example"))
        assertTrue(moveMeans(Move.TOP_UP, hub, null).contains("another hub is not used"))
        val withdraw = moveMeans(Move.WITHDRAW, hub, 7_000uL)
        assertTrue(withdraw.startsWith("The account holds 7 sat. "))
        assertTrue(withdraw.contains("a little more"))
        assertTrue(!moveMeans(Move.WITHDRAW, hub, null).startsWith("The account holds"))
    }

    @Test
    fun a_lightning_address_is_a_way_only_once_named() {
        assertEquals(false, Way.ADDRESS in ways(lightning = true, silent = true, donations = true))
        assertEquals(Way.ADDRESS, ways(lightning = false, silent = false, address = true).last())
    }

    @Test
    fun dust_is_named_by_who_holds_it_and_a_stale_donation_is_told_from_other_failures() {
        assertEquals("hub", dustRole(DustPlace.HUB))
        assertEquals("bridge operator", dustRole(DustPlace.BRIDGE))
        assertTrue(dustChanged(LicashException.Invalid("that is not the dust the hub offers")))
        assertTrue(dustChanged(LicashException.Failed("It is not the dust now")))
        assertFalse(dustChanged(LicashException.Unavailable("hub not reached")))
        val dust = Dust(DustPlace.BRIDGE, "https://bridge.example", "Bridge", 500uL)
        assertEquals("Donated 0.5 sat to Bridge. It is in Activity.", dustDonated(dust, "Bridge"))
        assertEquals(DUST_CHANGED, dustFailed(dust, LicashException.Invalid("0.5 sat is not the dust the account offers")))
        assertEquals(DUST_UNANSWERED, dustFailed(dust, LicashException.Unavailable("bridge not reached")))
        assertEquals(null, dustFailed(dust.copy(place = DustPlace.HUB), LicashException.Unavailable("hub not reached")))
    }
}
