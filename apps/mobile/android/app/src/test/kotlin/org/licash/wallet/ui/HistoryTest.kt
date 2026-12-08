package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Kind
import org.licash.core.State
import org.licash.wallet.Ui

class HistoryTest {
    private fun line(kind: Kind, id: String) =
        Activity(id = id, kind = kind, state = State.DONE, amountMsat = 1_000_000uL, feeMsat = 0uL, detail = "", at = null)

    @Test
    fun notes_kept_in_shape_are_lines_of_advanced_mode_only() {
        val lines = listOf(line(Kind.SENT, "a"), line(Kind.OPTIMIZED, "b"), line(Kind.ONCHAIN, "c"))
        assertEquals(listOf("a", "c"), shown(Ui(history = lines)).map { it.id })
        assertEquals(listOf("a", "b", "c"), shown(Ui(history = lines, developer = true)).map { it.id })
    }
}
