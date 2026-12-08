package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Test

class ScreenTest {
    @Test
    fun back_from_a_page_opened_directly_goes_where_it_came_from_not_by_the_balance() {
        val hub = "https://hub.example"
        // From Balance, a hub's page goes back to Balance, then Home.
        val inBalance = Screen.Money(at = hub)
        assertEquals(Screen.Money(at = null), parent(inBalance))
        assertEquals(Screen.Home, parent(parent(inBalance)))
        // From Home or setting up (See your contract), it goes back to Home at once.
        assertEquals(Screen.Home, parent(Screen.Money(at = hub, direct = true)))
        assertEquals(Screen.Home, parent(Screen.Money(at = ON_BITCOIN_AT, direct = true)))
        // Direct from Settings goes back to Settings.
        assertEquals(Screen.Settings, parent(Screen.Money(from = Screen.Settings, at = hub, direct = true)))
    }

    private companion object {
        const val ON_BITCOIN_AT = org.licash.wallet.ui.ON_BITCOIN
    }
}
