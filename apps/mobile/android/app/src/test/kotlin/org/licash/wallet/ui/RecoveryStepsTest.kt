package org.licash.wallet.ui

import java.time.ZoneOffset
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.RecoveryStep
import org.licash.core.RecoveryStepKind
import org.licash.core.StepMark

/** The words of a forced close's timeline: the web UI says the same, so a change here is a change there. */
class RecoveryStepsTest {
    private fun step(
        kind: RecoveryStepKind,
        mark: StepMark = StepMark.DONE,
        height: UInt? = null,
        by: UInt? = null,
        amount: ULong? = null,
    ) = RecoveryStep(kind = kind, mark = mark, txid = null, height = height, by = by, amount = amount)

    private fun detail(s: RecoveryStep, proved: Boolean = false, height: Int = 0) =
        stepDetail(s, proved, height, 600u, 1_700_000_000L, ZoneOffset.UTC, Locale.US)

    @Test
    fun every_kind_has_its_title() {
        val titles = mapOf(
            RecoveryStepKind.CLAIMED to "Claimed",
            RecoveryStepKind.REQUEST to "Request",
            RecoveryStepKind.PUBLICATION to "Claim filed",
            RecoveryStepKind.ANSWER_WINDOW to "Hub's time to answer",
            RecoveryStepKind.ANSWER to "Hub's answer",
            RecoveryStepKind.CONTEST to "Your contest",
            RecoveryStepKind.PROOF to "Hub's proof",
            RecoveryStepKind.BAD_PROOF to "Hub's proof does not check",
            RecoveryStepKind.CHALLENGE to "Your challenge",
            RecoveryStepKind.PAYBACK to "Payback",
            RecoveryStepKind.PAYOUT to "Payout",
            RecoveryStepKind.SWEEP to "Back onchain",
            RecoveryStepKind.FOLD to "Closed with the hub",
            RecoveryStepKind.LOST to "Lost",
        )
        assertEquals(RecoveryStepKind.entries.toSet(), titles.keys)
        titles.forEach { (kind, title) -> assertEquals(title, stepTitle(kind)) }
    }

    @Test
    fun a_close_with_the_hub_is_closed_only_once_done() {
        assertEquals("Closing with the hub", stepTitle(RecoveryStepKind.FOLD, done = false))
        assertEquals("Closed with the hub", stepTitle(RecoveryStepKind.FOLD, done = true))
        // No other step changes its words while it goes on.
        RecoveryStepKind.entries.filter { it != RecoveryStepKind.FOLD }.forEach {
            assertEquals(stepTitle(it, done = true), stepTitle(it, done = false))
        }
    }

    @Test
    fun a_mark_is_the_cores_but_a_loss_is_a_failure() {
        RecoveryStepKind.entries.filter { it != RecoveryStepKind.LOST }.forEach { kind ->
            assertEquals(Mark.DONE, stepMark(step(kind, StepMark.DONE)))
            assertEquals(Mark.NOW, stepMark(step(kind, StepMark.NOW)))
            assertEquals(Mark.NEXT, stepMark(step(kind, StepMark.NEXT)))
        }
        StepMark.entries.forEach { assertEquals(Mark.FAILED, stepMark(step(RecoveryStepKind.LOST, it))) }
    }

    @Test
    fun an_amount_is_said_as_its_kind_means_it() {
        assertEquals("1,000 sat out of your balance", detail(step(RecoveryStepKind.CLAIMED, amount = 1_000uL)))
        assertEquals("Says 900 sat is owed", detail(step(RecoveryStepKind.ANSWER, amount = 900uL)))
        assertEquals("800 sat", detail(step(RecoveryStepKind.SWEEP, amount = 800uL)))
        assertEquals("700 sat", detail(step(RecoveryStepKind.FOLD, amount = 700uL)))
    }

    @Test
    fun a_proof_done_says_it_checks_only_once_the_recovery_proved() {
        val proof = step(RecoveryStepKind.PROOF)
        assertEquals("Checks", detail(proof, proved = true))
        assertNull(detail(proof, proved = false))
        // Not a proof that is still to come, nor one that does not check.
        assertNull(detail(step(RecoveryStepKind.PROOF, StepMark.NOW), proved = true))
        assertNull(detail(step(RecoveryStepKind.BAD_PROOF), proved = true))
    }

    @Test
    fun a_loss_says_where_its_bitcoin_went() {
        assertEquals("Its bitcoin went elsewhere", detail(step(RecoveryStepKind.LOST)))
        assertEquals(
            "Its bitcoin went elsewhere · In block 1,234",
            detail(step(RecoveryStepKind.LOST, height = 1_234u)),
        )
    }

    @Test
    fun a_step_done_says_its_block_and_one_not_says_the_block_it_is_by() {
        assertEquals("In block 912,345", detail(step(RecoveryStepKind.REQUEST, height = 912_345u)))
        // Done without a block known, or a block it is by once it is done: nothing.
        assertNull(detail(step(RecoveryStepKind.REQUEST)))
        assertNull(detail(step(RecoveryStepKind.REQUEST, by = 5u)))
        // Not done: the block it is by, from the tip's height if known; none, nothing.
        val waiting = step(RecoveryStepKind.ANSWER_WINDOW, StepMark.NOW, by = 912_400u)
        assertEquals("Block 912,400", detail(waiting))
        assertEquals("Block 912,400 · passed", detail(waiting, height = 912_400))
        assertEquals(
            atBlock(912_400u, 912_390, 600u, 1_700_000_000L, ZoneOffset.UTC, Locale.US),
            detail(waiting, height = 912_390),
        )
        assertNull(detail(step(RecoveryStepKind.SWEEP, StepMark.NEXT)))
        assertEquals("Block 912,500", detail(step(RecoveryStepKind.PAYOUT, StepMark.NEXT, by = 912_500u)))
    }

    @Test
    fun the_parts_of_a_detail_are_joined_by_a_middle_dot() {
        assertEquals(
            "800 sat · In block 100",
            detail(step(RecoveryStepKind.SWEEP, height = 100u, amount = 800uL)),
        )
        assertEquals(
            "Says 900 sat is owed · Block 200",
            detail(step(RecoveryStepKind.ANSWER, StepMark.NOW, by = 200u, amount = 900uL)),
        )
        assertEquals(
            "Checks · In block 300",
            detail(step(RecoveryStepKind.PROOF, height = 300u), proved = true),
        )
    }
}
