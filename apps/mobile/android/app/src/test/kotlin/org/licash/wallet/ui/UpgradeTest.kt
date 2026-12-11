package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.UpgradeCount
import org.licash.core.UpgradeHub
import org.licash.core.UpgradeSummary

class UpgradeTest {
    private fun summary(
        notes: List<UpgradeHub> = emptyList(),
        contracts: UpgradeCount = UpgradeCount(0uL, 0uL),
        payouts: ULong = 0uL,
        deposits: ULong = 0uL,
        owedLocks: ULong = 0uL,
        unconfirmedSpends: ULong = 0uL,
        cold: UpgradeCount? = null,
        pending: Boolean = false,
    ) = UpgradeSummary(
        "bitcoin",
        notes,
        contracts,
        payouts,
        deposits,
        owedLocks,
        unconfirmedSpends,
        UpgradeCount(2uL, 12_345uL),
        cold,
        pending,
    )

    @Test
    fun a_wallet_of_coins_alone_gives_nothing_up() {
        val s = summary()
        assertEquals(listOf("Coins on Bitcoin (2)" to "12,345 sat"), upgradeKept(s))
        assertTrue(upgradeGivenUp(s).isEmpty())
    }

    @Test
    fun kept_lists_cold_storage_and_unconfirmed_spends_sent_again() {
        val kept = upgradeKept(summary(cold = UpgradeCount(1uL, 500uL), unconfirmedSpends = 3uL))
        assertEquals(
            listOf(
                "Coins on Bitcoin (2)" to "12,345 sat",
                "Cold storage coins (1)" to "500 sat",
                "Transactions not yet confirmed, sent again" to "3",
            ),
            kept,
        )
    }

    @Test
    fun given_up_lists_notes_by_hub_and_what_is_under_way() {
        val given = upgradeGivenUp(
            summary(
                notes = listOf(UpgradeHub("https://hub.example:8443", 4uL, 1_500_000uL)),
                contracts = UpgradeCount(1uL, 20_000uL),
                payouts = 1uL,
                deposits = 2uL,
                owedLocks = 3uL,
                pending = true,
            ),
        )
        assertEquals(
            listOf(
                "Notes at hub.example:8443 (4)" to "1,500 sat",
                "Contracts not ended (1)" to "20,000 sat",
                "Payouts under way" to "1",
                "Deposits under way" to "2",
                "Payments owed" to "3",
            ),
            given,
        )
    }

    @Test
    fun a_count_stays_out_of_the_amount_and_an_onion_hub_is_named_short() {
        val s = summary(
            notes = listOf(UpgradeHub("http://qydin6isfw7h6h53pawobstqyag3y2yt4dr4e3mmsliarjku4pnrtid.onion", 27uL, 27_201_711_550uL)),
            contracts = UpgradeCount(8uL, 10_224_746uL),
        )
        assertEquals(
            listOf(
                "Notes at qydin6is….onion (27)" to "27,201,711.55 sat",
                "Contracts not ended (8)" to "10,224,746 sat",
            ),
            upgradeGivenUp(s),
        )
    }

    @Test
    fun the_unconfirmed_spends_are_kept_never_given_up() {
        val s = summary(unconfirmedSpends = 2uL)
        assertTrue(upgradeKept(s).any { it.first.startsWith("Transactions not yet confirmed") })
        assertTrue(upgradeGivenUp(s).isEmpty())
    }

    @Test
    fun the_offer_never_tells_to_clear_the_app_storage() {
        for (text in listOf(UPGRADE_TITLE, UPGRADE_INTRO, UPGRADE_COPY, UPGRADE_SURE, UPGRADE_SURE_TEXT)) {
            assertFalse(text.contains("storage"))
        }
        assertEquals("Keep the coins, give up the notes", UPGRADE_KEEP)
    }
}
