package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ContractFlowTest {
    private fun ContractFlow.said() = to.map { it.label to it.amount }

    @Test
    fun an_offer_sends_a_coin_to_its_parts_and_the_hub_adds_room_to_receive() {
        // The Mutinynet terms: 10,030 of fee and interest, a reserve of 25,000, a coin of 100,000, the hub adding 35,000.
        val flow = offerFlow(100_000uL, 10_030uL, 25_000uL, 64_970uL, 35_000uL)
        assertEquals(
            listOf(
                "To spend now" to 64_970uL, "Back when it ends" to 25_000uL, "Hub fee" to 10_030uL, "Room to receive" to 35_000uL,
            ),
            flow.said(),
        )
        assertEquals(listOf("You send" to 100_000uL, "The hub adds" to 35_000uL), flow.from.map { it.label to it.amount })
        // What she sends is all taken by her parts; what the hub adds only feeds her room.
        assertEquals(100_000uL, flow.links.filter { it.from == FlowEnd.YOU }.sumOf { it.amount })
        assertEquals(listOf(FlowLink(FlowEnd.HUB, FlowEnd.ROOM, 35_000uL)), flow.links.filter { it.from == FlowEnd.HUB })
        assertNull(flow.note)
    }

    @Test
    fun parts_of_nothing_are_left_out_and_what_is_left_over_pays_the_network() {
        val flow = offerFlow(50_000uL, 10_000uL, 25_000uL, 14_700uL, 0uL)
        assertEquals(listOf("To spend now", "Back when it ends", "Hub fee", "Network fee"), flow.to.map { it.label })
        assertEquals(300uL, flow.to.last().amount)
        assertEquals(listOf("You send"), flow.from.map { it.label })
        assertEquals(50_000uL, flow.links.sumOf { it.amount })
        assertTrue(offerFlow(50_000uL, 10_000uL, 25_000uL, 15_000uL, 0uL).to.none { it.label == "Network fee" })
    }

    @Test
    fun fixed_terms_spend_the_coin_whole_the_price_is_her_reserve_and_the_hubs_fee_the_rest_hers() {
        val flow = quoteFlow(30_000uL, 12_000uL, 100_000uL, 5_000uL)
        assertEquals(
            listOf("To spend now" to 18_000uL, "Back when it ends" to 5_000uL, "Hub fee" to 7_000uL, "Room to receive" to 82_000uL),
            flow.said(),
        )
        assertEquals(listOf("You send" to 30_000uL, "The hub adds" to 82_000uL), flow.from.map { it.label to it.amount })
        // With no reserve known, all of the price is the fee; a reserve is never more than the price.
        assertEquals(listOf("To spend now" to 18_000uL, "Hub fee" to 12_000uL), quoteFlow(30_000uL, 12_000uL, 0uL, 0uL).said())
        assertEquals(listOf("Back when it ends" to 12_000uL), quoteFlow(12_000uL, 12_000uL, 0uL, 20_000uL).said())
    }

    @Test
    fun a_first_deposit_draws_her_side_only_and_says_interest_comes_off_what_she_spends() {
        val split = DepositSplit(fee = 10_000uL, reserve = 25_000uL, spend = 15_000uL, interest = false)
        val flow = depositFlow(50_000uL, split)
        assertEquals(listOf("You send"), flow.from.map { it.label })
        assertEquals(listOf("To spend now" to 15_000uL, "Back when it ends" to 25_000uL, "Hub fee" to 10_000uL), flow.said())
        // The hub's reserve is not known before it opens: none of it, nor room to receive, is drawn.
        assertTrue(flow.to.none { it.end == FlowEnd.ROOM || it.end == FlowEnd.HUB })
        assertNull(flow.note)
        assertEquals(SPLIT_INTEREST, depositFlow(50_000uL, split.copy(interest = true)).note)
    }

    @Test
    fun bars_share_one_scale_but_none_is_too_thin_to_see() {
        val placed = layout(offerFlow(100_000uL, 10_030uL, 25_000uL, 64_970uL, 35_000uL))
        val bars = (placed.left + placed.right).associate { it.node.end to it.bar }
        // What goes in is as tall as what comes out: 100,000 of hers, and the same in its parts.
        assertEquals(bars.getValue(FlowEnd.YOU), 120f * 100_000f / 135_000f, 0.01f)
        assertEquals(bars.getValue(FlowEnd.SPEND) * 100_000f / 64_970f, bars.getValue(FlowEnd.YOU), 0.01f)
        // A coin's leftover of 300 sat is drawn as thin as a bar may be.
        val tiny = layout(offerFlow(50_000uL, 10_000uL, 25_000uL, 14_700uL, 0uL))
        assertEquals(4f, tiny.right.last().bar, 0.001f)
        assertTrue(tiny.right.all { it.height >= 44f && it.barTop >= it.top })
    }

    @Test
    fun the_shorter_column_is_centered_and_curves_leave_and_arrive_on_their_bars() {
        val placed = layout(depositFlow(50_000uL, DepositSplit(10_000uL, 25_000uL, 15_000uL, false)))
        val you = placed.left.single()
        val lowest = placed.right.last()
        assertEquals(placed.height, lowest.top + lowest.height, 0.001f)
        assertEquals((placed.height - you.height) / 2, you.top, 0.001f)
        assertEquals(3, placed.ribbons.size)
        for ((ribbon, to) in placed.ribbons.zip(placed.right)) {
            assertEquals(to.barTop + to.bar / 2, ribbon.toY, 0.001f)
            assertTrue(ribbon.fromY in you.barTop..(you.barTop + you.bar))
        }
        // Leaving one after the other, none over another.
        assertTrue(placed.ribbons.zipWithNext().all { (a, b) -> b.fromY - a.fromY >= (a.width + b.width) / 2 - 0.001f })
    }
}
