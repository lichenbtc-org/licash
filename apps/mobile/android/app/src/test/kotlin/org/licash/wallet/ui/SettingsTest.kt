package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.TorStatus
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

    /** The switch shows what it is turned to at once, and what stands once it is done. */
    @Test
    fun the_tor_switch_shows_what_it_is_turned_to_while_it_is_applied() {
        assertEquals(false, torShown(Ui(tor = false)))
        assertEquals(true, torShown(Ui(tor = false, torWanted = true)))
        assertEquals(false, torShown(Ui(tor = true, torWanted = false)))
        assertEquals(true, torShown(Ui(tor = true)))
        assertEquals("Tor on", networkValue(Ui(tor = false, torWanted = true)))
    }

    /** Turned on, Tor's row says Starting until the wallet has opened again and Tor tells how it stands. */
    @Test
    fun tor_says_starting_while_it_is_turned_on() {
        val connecting = TorStatus(percent = 40u.toUByte(), ready = false, summary = "", blocked = null)
        assertEquals("Starting", torValue(Ui(tor = false, torWanted = true)))
        assertEquals("Starting", torValue(Ui(tor = true, torWanted = true, torStatus = connecting)))
        assertEquals("Starting", torValue(Ui(tor = true)))
        assertEquals("40%", torValue(Ui(tor = true, torStatus = connecting)))
        assertEquals("Connected", torValue(Ui(tor = true, torStatus = connecting.copy(ready = true))))
        assertEquals("Stuck", torValue(Ui(tor = true, torStatus = connecting.copy(blocked = "no network"))))
    }
}
