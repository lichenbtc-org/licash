package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.Network

class PrefsTest {
    @Test
    fun no_chain_is_followed_before_the_network_is_chosen_but_on_any_install_with_a_wallet() {
        assertEquals(false, followsChain(walletHere = false, networkChosen = false))
        assertEquals(true, followsChain(walletHere = false, networkChosen = true))
        // Every install from before: a wallet, the network never written down.
        assertEquals(true, followsChain(walletHere = true, networkChosen = false))
        assertEquals(true, followsChain(walletHere = true, networkChosen = true))
    }

    @Test
    fun only_the_chains_of_other_networks_are_stray() {
        val dirs = listOf("chain-bitcoin", "chain-mutinynet", "tor", "wallet", "chain-signet")
        assertEquals(listOf("chain-bitcoin", "chain-signet"), strayChains(dirs, "mutinynet"))
        assertEquals(emptyList<String>(), strayChains(listOf("chain-bitcoin", "tor"), "bitcoin"))
    }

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
