package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import org.licash.core.Network

class DisputeTrialTest {
    /**
     * A force close offers to try a dispute in advanced mode on a test
     * network only: never on Bitcoin's, nor outside advanced mode.
     */
    @Test
    fun a_dispute_is_offered_in_advanced_mode_on_test_networks_only() {
        for (network in Network.values()) {
            assertEquals("$network", network != Network.BITCOIN, triesDisputes(true, network))
            assertEquals("$network", false, triesDisputes(false, network))
        }
    }
}
