package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.Network

class PrefsTest {
    @Test
    fun a_wallet_of_an_earlier_version_keeps_tor_as_it_had_it_by_default() {
        // Made before Tor was off by default, never chosen: on, but on regtest.
        assertEquals(true, earlierTor(done = false, walletHere = true, chosen = false, network = Network.BITCOIN))
        assertEquals(true, earlierTor(done = false, walletHere = true, chosen = false, network = Network.SIGNET))
        assertEquals(false, earlierTor(done = false, walletHere = true, chosen = false, network = Network.REGTEST))
        // Chosen already: kept as chosen.
        assertNull(earlierTor(done = false, walletHere = true, chosen = true, network = Network.BITCOIN))
        // No wallet here: one made from now on starts with Tor off.
        assertNull(earlierTor(done = false, walletHere = false, chosen = false, network = Network.BITCOIN))
        // Done once: a wallet made since, Tor never chosen, keeps it off.
        assertNull(earlierTor(done = true, walletHere = true, chosen = false, network = Network.BITCOIN))
    }
}
