package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class NoteListTest {
    @Test
    fun a_doubling_is_one_step_wider_whatever_the_size() {
        assertEquals(1.0, noteSteps(2_000uL) - noteSteps(1_000uL), 1e-9)
        assertEquals(1.0, noteSteps(2_097_152_000uL) - noteSteps(1_048_576_000uL), 1e-9)
        assertEquals(10.0, noteSteps(1_024_000uL) - noteSteps(1_000uL), 1e-9)
        assertEquals(0.0, noteSteps(1uL), 0.0)
        assertEquals(0.0, noteSteps(0uL), 0.0)
    }
}
