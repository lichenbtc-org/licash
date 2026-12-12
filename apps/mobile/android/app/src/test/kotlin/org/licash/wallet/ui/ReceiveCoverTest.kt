package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Contract
import org.licash.core.ContractState
import org.licash.core.Holding
import org.licash.core.Kind
import org.licash.core.Notes
import org.licash.core.State

class ReceiveCoverTest {
    private val one = "https://one.example"
    private val two = "https://two.example"
    private val none = Arriving(0, 0uL)

    private fun contract(
        hub: String,
        cap: ULong = 100_000uL,
        covers: ULong = 0uL,
        state: ContractState = ContractState.Protecting,
        mock: Boolean = false,
    ) = Contract(
        id = "c$hub$cap$state", hub = hub, state = state, mock = mock, cap = cap, price = 1_000uL, funded = 0uL,
        fundedReceived = false, paidFrom = 50_000uL, protectsUntil = 2_000u, closesAt = 2_100u, funding = null,
        createdAt = 0L, coversMsat = covers, step = null, transfer = null,
    )

    private fun notes(hub: String, count: Int) = List(count) { Notes(hub, 1_000_000uL, false) }

    private fun cover(
        way: Way = Way.CODE,
        hub: String? = one,
        amount: Long? = null,
        look: Look = Look.FRESH,
        holding: Holding? = Holding(one, 20_000_000uL, 0uL),
        notes: List<Notes> = notes(one, 3),
        contracts: List<Contract> = listOf(contract(one, covers = 20_000_000uL)),
        opening: String? = null,
        arriving: Arriving = none,
    ) = receiveCover(way, hub, amount, look, holding, notes, contracts, opening, arriving)

    private fun words(c: ReceiveCover?) = c!!.lines.joinToString("\n")

    @Test
    fun every_way_says_who_can_pay_it_and_none_claims_anonymity() {
        for (way in Way.values()) {
            val words = senderWords(way)
            assertFalse("$way", words.contains("anonymous", ignoreCase = true))
            assertFalse("$way", way.says.contains("private", ignoreCase = true))
        }
        assertTrue(senderWords(Way.CODE).startsWith("Licash wallets only"))
        assertTrue(senderWords(Way.CODE).contains("Lightning or Onchain tab"))
        assertTrue(senderWords(Way.LIGHTNING).startsWith("Any Lightning wallet"))
        assertTrue(senderWords(Way.BITCOIN).contains("onchain"))
        assertFalse(SEPARATE_WORDS.contains("anonymous", ignoreCase = true))
        assertFalse(SEPARATE_WORDS.contains("no one can tell"))
    }

    @Test
    fun only_notes_at_a_hub_have_a_cover_said_not_onchain_nor_a_bridge_account() {
        for (way in listOf(Way.BITCOIN, Way.SILENT, Way.ADDRESS)) {
            assertNull("$way", cover(way = way))
            assertNull("$way", cover(way = way, hub = null))
        }
        for (way in listOf(Way.CODE, Way.LIGHTNING, Way.DONATIONS)) assertTrue("$way", cover(way = way)!!.promises)
    }

    @Test
    fun the_receiving_hub_is_known_from_one_hub_or_the_invoice() {
        assertEquals(one, receivingHub(Way.CODE, listOf(one), null))
        assertNull(receivingHub(Way.CODE, listOf(one, two), null))
        assertNull(receivingHub(Way.CODE, emptyList(), null))
        assertNull(receivingHub(Way.DONATIONS, listOf(one, two), two))
        assertEquals(two, receivingHub(Way.LIGHTNING, listOf(one, two), "$two/"))
        assertNull(receivingHub(Way.LIGHTNING, listOf(one, two), null))
        // An invoice of a hub no longer trusted names nothing.
        assertNull(receivingHub(Way.LIGHTNING, listOf(one), "https://gone.example"))
        assertNull(receivingHub(Way.LIGHTNING, listOf(one, two), "https://gone.example"))
        assertNull(receivingHub(Way.BITCOIN, listOf(one), null))
    }

    @Test
    fun an_unknown_hub_promises_nothing() {
        val said = cover(hub = null)!!
        assertFalse(said.promises)
        assertEquals(listOf(UNKNOWN_HUB_WORDS), said.lines)
        assertTrue(UNKNOWN_HUB_WORDS.contains("no cover is promised"))
    }

    @Test
    fun cover_is_promised_only_from_data_read_and_fresh() {
        for ((look, word) in listOf(Look.CHECKING to "Checking", Look.FAILED to "Couldn't check", Look.STALE to "may be old")) {
            val said = cover(look = look)!!
            assertFalse("$look", said.promises)
            assertTrue("$look", words(said).contains(word))
            assertTrue("$look", words(said).contains("Assume"))
            assertFalse("$look", words(said).contains("covers up to"))
        }
        assertEquals(Look.STALE, lookAt(Look.FRESH, null))
        assertEquals(Look.STALE, lookAt(Look.FRESH, false))
        assertEquals(Look.FRESH, lookAt(Look.FRESH, true))
        assertEquals(Look.CHECKING, lookAt(Look.CHECKING, true))
        assertEquals(Look.FAILED, lookAt(Look.FAILED, true))
    }

    @Test
    fun no_live_contract_at_the_hub_says_its_word_alone() {
        val said = cover(contracts = emptyList())!!
        assertFalse(said.promises)
        assertEquals(listOf("No contract at one.example: held on the hub's word alone."), said.lines)
        // Closed or ending ones protect nothing.
        for (state in listOf(ContractState.Closed, ContractState.Ending)) {
            assertFalse(cover(contracts = listOf(contract(one, state = state)))!!.promises)
        }
    }

    @Test
    fun a_contract_being_set_up_or_a_mock_one_or_another_hubs_is_never_counted() {
        for (state in listOf(ContractState.Opening, ContractState.Confirming)) {
            val said = cover(contracts = listOf(contract(one, state = state)))!!
            assertFalse("$state", said.promises)
            assertTrue("$state", words(said).contains("One is being set up."))
        }
        val opening = cover(contracts = emptyList(), opening = "$one/")!!
        assertFalse(opening.promises)
        assertTrue(words(opening).contains("being set up"))
        // Opening at another hub says nothing of this one.
        assertFalse(words(cover(contracts = emptyList(), opening = two)).contains("being set up"))
        assertFalse(cover(contracts = listOf(contract(one, mock = true)))!!.promises)
        val elsewhere = cover(contracts = listOf(contract(two, covers = 20_000_000uL)))!!
        assertFalse(elsewhere.promises)
        assertTrue(words(elsewhere).contains("No contract at"))
    }

    @Test
    fun a_contract_gives_its_cover_and_the_headroom_of_an_amountless_code() {
        val said = cover()!!
        assertTrue(said.promises)
        assertEquals(
            listOf(
                "Contract at one.example covers up to 100,000 sat, 20,000 sat held.",
                "Room for 80,000 sat more. Any excess isn't covered.",
            ),
            said.lines,
        )
    }

    @Test
    fun an_amount_asked_is_split_into_what_fits_and_the_excess() {
        // 80,000 sat of room: 50,000 fits whole.
        assertTrue(words(cover(amount = 50_000_000L)).contains("This 50,000 sat fits within cover."))
        // 100,000 asked: 80,000 fit, 20,000 do not.
        val over = cover(amount = 100_000_000L)!!
        assertFalse(over.promises)
        assertTrue(words(over).contains("80,000 sat of 100,000 sat fits; 20,000 sat isn't covered."))
        // Asked in part of a sat: rounded up.
        assertTrue(words(cover(amount = 1_500L)).contains("This 2 sat fits within cover."))
    }

    @Test
    fun a_full_contract_has_no_room_and_promises_nothing_new() {
        val said = cover(
            amount = 1_000_000L,
            holding = Holding(one, 100_000_000uL, 0uL),
            contracts = listOf(contract(one, covers = 100_000_000uL)),
        )!!
        assertFalse(said.promises)
        assertTrue(words(said).contains("No room left"))
        assertFalse(words(said).contains("fits"))
    }

    @Test
    fun what_is_held_over_the_cover_is_said_not_covered_and_takes_no_room() {
        val said = cover(
            holding = Holding(one, 30_000_000uL, 0uL),
            contracts = listOf(contract(one, covers = 10_000_000uL)),
        )!!
        assertTrue(words(said).contains("covers up to 100,000 sat, 30,000 sat held, 20,000 sat of it not covered."))
        // Room counts what is held, not only what is covered: 100,000 less 30,000.
        assertTrue(words(said).contains("Room for 70,000 sat more"))
    }

    @Test
    fun another_hubs_contracts_and_notes_are_not_counted() {
        val said = cover(
            holding = Holding(one, 20_000_000uL, 0uL),
            notes = notes(one, 2) + notes(two, 90),
            contracts = listOf(contract(one, covers = 20_000_000uL), contract(two, cap = 5_000uL, covers = 5_000_000uL)),
        )!!
        assertTrue(said.promises)
        assertTrue(words(said).contains("covers up to 100,000 sat"))
        assertTrue(words(said).contains("Room for 80,000 sat more"))
    }

    @Test
    fun pending_receipts_use_room_first_and_are_said() {
        val said = cover(arriving = Arriving(2, 30_000_000uL))!!
        assertTrue(said.promises)
        assertTrue(words(said).contains("2 arriving (30,000 sat), counted against room."))
        assertTrue(words(said).contains("Room for 50,000 sat more"))
        assertTrue(words(cover(arriving = Arriving(1, 1_001uL))).contains("1 arriving (2 sat)"))
        // More arriving than there is room for: none left.
        assertFalse(cover(arriving = Arriving(1, 90_000_000uL))!!.promises)
    }

    @Test
    fun only_pending_receipts_are_arriving_each_counted_once() {
        fun line(kind: Kind, id: String, state: State = State.PENDING, msat: ULong = 5_000uL) =
            Activity(id, kind, state, msat, 0uL, one, null)
        val history = listOf(
            line(Kind.INVOICE, "a"),
            line(Kind.RECEIVED, "b", State.DONE),
            line(Kind.SENT, "c"),
            line(Kind.ONCHAIN, "d", msat = 7_000uL),
        )
        // Onchain coins are not Licash receipts.
        val incoming = listOf(line(Kind.ONCHAIN, "d", msat = 7_000uL), line(Kind.MOVED, "e", msat = 1_000uL))
        assertEquals(Arriving(2, 6_000uL), arriving(history, incoming))
        assertEquals(Arriving(0, 0uL), arriving(emptyList(), emptyList()))
    }

    @Test
    fun the_note_limit_withholds_every_promise_once_it_may_be_reached() {
        for (count in listOf(64, 80)) {
            val said = cover(notes = notes(one, count))!!
            assertFalse("$count", said.promises)
            assertTrue("$count", words(said).contains("may not be covered"))
            assertFalse("$count", words(said).contains("fits within cover"))
        }
        // Notes arriving count too.
        assertFalse(cover(notes = notes(one, 62), arriving = Arriving(2, 1_000uL))!!.promises)
        assertTrue(cover(notes = notes(one, 62), arriving = Arriving(1, 1_000uL))!!.promises)
        // Other hubs' notes are not this hub's.
        assertTrue(cover(notes = notes(two, 200))!!.promises)
    }

    @Test
    fun a_hub_holding_nothing_still_has_its_contract_room() {
        val said = cover(holding = null, notes = emptyList())!!
        assertTrue(said.promises)
        assertTrue(words(said).contains("0 sat held"))
        assertTrue(words(said).contains("Room for 100,000 sat more"))
    }

    @Test
    fun fractional_holdings_do_not_overstate_room() {
        assertFalse(cover(holding = Holding(one, 99_999_900uL, 0uL), amount = 1000L)!!.promises)
    }
}
