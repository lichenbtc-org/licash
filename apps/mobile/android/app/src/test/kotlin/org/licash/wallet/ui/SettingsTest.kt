package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.wallet.Ui

class SettingsTest {
    /** Bitcoin and Tor open from Network, and Back goes there; every other page is of the first. */
    @Test
    fun bitcoin_and_tor_go_back_to_network() {
        assertEquals(Page.Network, Page.Bitcoin.parent)
        assertEquals(Page.Network, Page.Tor.parent)
        for (page in Page.entries.filter { it != Page.Bitcoin && it != Page.Tor }) {
            assertNull("$page", page.parent)
        }
    }

    /** The Network row says whether Tor is on, so it is found without opening it. */
    @Test
    fun the_network_row_says_whether_tor_is_on() {
        assertEquals("Tor off", networkValue(Ui(tor = false)))
        assertEquals("Tor on", networkValue(Ui(tor = true)))
    }
}
