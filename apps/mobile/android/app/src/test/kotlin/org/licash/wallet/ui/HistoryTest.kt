package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Kind
import org.licash.core.State
import org.licash.wallet.Ui
import org.licash.wallet.msatGroup

class HistoryTest {
    private fun line(kind: Kind, id: String) =
        Activity(id = id, kind = kind, state = State.DONE, amountMsat = 1_000_000uL, feeMsat = 0uL, detail = "", at = null)

    @Test
    fun notes_kept_in_shape_are_lines_of_advanced_mode_only() {
        val lines = listOf(line(Kind.SENT, "a"), line(Kind.REFRESHED, "b"), line(Kind.ONCHAIN, "c"))
        assertEquals(listOf("a", "c"), shown(Ui(history = lines)).map { it.id })
        assertEquals(listOf("a", "b", "c"), shown(Ui(history = lines, developer = true)).map { it.id })
        // An amount paid to itself was asked for: shown in basic mode too.
        val self = listOf(line(Kind.SENT_TO_SELF, "s"), line(Kind.REFRESHED, "b"))
        assertEquals(listOf("s"), shown(Ui(history = self)).map { it.id })
    }

    @Test
    fun a_hub_backup_is_a_line_in_every_mode() {
        val lines = listOf(line(Kind.SENT, "a"), line(Kind.HUB_BACKUP, "h"), line(Kind.REFRESHED, "b"))
        assertEquals(listOf("a", "h"), shown(Ui(history = lines)).map { it.id })
        assertEquals(listOf("a", "h", "b"), shown(Ui(history = lines, developer = true)).map { it.id })
    }

    @Test
    fun pending_lists_everything_pending_a_bearer_note_waiting_among_it() {
        fun with(kind: Kind, id: String, state: State) = line(kind, id).copy(state = state)
        val all = listOf(
            with(Kind.SENT, "a", State.DONE),
            with(Kind.BEARER, "b", State.PENDING),
            with(Kind.LIGHTNING, "c", State.PENDING),
            with(Kind.BEARER, "d", State.DONE),
        )
        assertEquals(listOf("a", "b", "c", "d"), lines(Ui(history = all), pending = false).map { it.id })
        assertEquals(listOf("b", "c"), lines(Ui(history = all), pending = true).map { it.id })
    }

    @Test
    fun a_failed_move_line_says_whether_its_coin_came_back() {
        fun failed(kind: Kind, detail: String) = line(kind, "m").copy(state = State.FAILED, detail = detail)
        assertEquals("Came back", failedLineState(failed(Kind.MOVED, "refunded in ab")))
        assertEquals("Coming back", failedLineState(failed(Kind.MOVED, "refund ab on its way")))
        assertEquals("Coming back", failedLineState(failed(Kind.MOVED, "refund due: never told paid")))
        assertEquals("Failed", failedLineState(failed(Kind.MOVED, "never told paid")))
        assertEquals("Failed", failedLineState(failed(Kind.SENT, "refunded in ab")))
    }

    @Test
    fun a_bearer_note_line_says_waiting_taken_or_taken_back() {
        assertEquals("Waiting", bearerLineState(State.PENDING, "id"))
        assertEquals("Taken", bearerLineState(State.DONE, "id"))
        assertEquals("Taken back", bearerLineState(State.DONE, "taken back"))
        assertEquals("Failed", bearerLineState(State.FAILED, "why"))
    }

    @Test
    fun amounts_listed_together_say_their_decimals_alike() {
        fun of(kind: Kind, msat: ULong) = line(kind, "x").copy(amountMsat = msat)
        assertEquals(
            listOf("1.500 sat", "2.000 sat", "0.001 sat"),
            amountsSaid(listOf(of(Kind.SENT, 1_500uL), of(Kind.RECEIVED, 2_000uL), of(Kind.RECEIVED, 1uL))),
        )
        assertEquals(
            msatGroup(listOf(0uL, 2_500uL)),
            amountsSaid(listOf(of(Kind.SENT_TO_SELF, 500uL), of(Kind.SENT, 2_500uL))),
        )
        assertEquals(msatGroup(listOf(1_000uL, 2_000uL)), amountsSaid(listOf(of(Kind.SENT, 1_000uL), of(Kind.RECEIVED, 2_000uL))))
    }
}
