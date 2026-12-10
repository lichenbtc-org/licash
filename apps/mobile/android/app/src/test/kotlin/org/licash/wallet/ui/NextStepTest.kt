package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test
import org.licash.core.Balance
import org.licash.core.Contract
import org.licash.core.ContractQuote
import org.licash.core.ContractState
import org.licash.core.DepositCoin
import org.licash.core.Hub
import org.licash.core.NoOffer
import org.licash.core.Rate
import org.licash.wallet.ChainStatus
import org.licash.wallet.Ui

class NextStepTest {
    private val one = "https://one.example"
    private val two = "https://two.example"

    private fun contract(hub: String, until: UInt, state: ContractState = ContractState.Protecting, renewBy: UInt = 0u) = Contract(
        id = "c$until", hub = hub, state = state, mock = false, cap = 131_071uL, price = 1_000uL, funded = 0uL,
        fundedReceived = false, paidFrom = 50_000uL, protectsUntil = until, renewBy = renewBy, closesAt = until + 100u, funding = null,
        createdAt = 0L, coversMsat = 0uL, step = null, transfer = null,
    )

    private fun hub() = Hub(
        url = one, feeBaseMsat = 0uL, feePpm = 0uL, feeOutputMsat = 0uL, deposits = null, silent = false, mailbox = false,
        lockFee = Rate(0uL, 0uL), refundFee = Rate(0uL, 0uL), depositFee = null,
        contracts = null,
    )

    private val offer = ContractQuote(
        hub = two, price = 23_000uL, cap = 131_071uL, blocks = 1_000u, protectsFor = 820u, mock = false,
        coin = 32_331uL, download = 100_100_000uL, range = null, afterAssert = 180u,
        coins = listOf(DepositCoin("aa:0", 32_331uL)), suggestedCap = 131_071uL, suggestedBlocks = 26_280u, dust = 330uL,
        denominations = emptyList(), fundedNotes = 0u, exitBlocks = 864u,
    )

    private val held = Ui(
        wallet = true,
        hubs = listOf(hub()),
        balance = Balance(10_000uL, 0uL, 0uL, 0uL, 0uL, 0uL, 0uL),
        chain = ChainStatus(height = 10_000),
    )

    @Test
    fun a_vault_ending_soon_is_renewed_unless_another_takes_over() {
        val soon = contract(one, 11_000u)
        assertEquals(Next.Renew(one, 1_000u), renewing(listOf(soon), 10_000u, null))
        // Past two weeks of blocks: not yet.
        assertNull(renewing(listOf(contract(one, 12_100u)), 10_000u, null))
        // Ended already, or the chain's height unknown: nothing to say.
        assertNull(renewing(listOf(contract(one, 9_000u)), 10_000u, null))
        assertNull(renewing(listOf(soon), 0u, null))
        // A new one opening, confirming or protecting longer at that hub.
        assertNull(renewing(listOf(soon), 10_000u, "$one/"))
        assertNull(renewing(listOf(soon, contract(one, 0u, ContractState.Confirming)), 10_000u, null))
        assertNull(renewing(listOf(soon, contract(one, 20_000u)), 10_000u, null))
        // At another hub: no help. The soonest first.
        assertEquals(
            Next.Renew(two, 500u),
            renewing(listOf(soon, contract(two, 10_500u), contract(one, 20_000u)), 10_000u, null),
        )
    }

    @Test
    fun a_vault_is_renewed_by_the_block_payments_fail_from_not_the_one_it_stops_protecting_at() {
        // Protecting for 10,000 more blocks, but to be renewed within 500: now.
        val early = contract(one, 20_000u, renewBy = 10_500u)
        assertEquals(Next.Renew(one, 500u), renewing(listOf(early), 10_000u, null))
        // Past that block already, still protecting: renew now.
        assertEquals(Next.Renew(one, 0u), renewing(listOf(contract(one, 20_000u, renewBy = 9_900u)), 10_000u, null))
        // Protecting far past two weeks of blocks, and to be renewed after them: not yet.
        assertNull(renewing(listOf(contract(one, 20_000u, renewBy = 15_000u)), 10_000u, null))
        // Another protecting past that block at its hub renewed it.
        assertNull(renewing(listOf(early, contract(one, 30_000u, renewBy = 25_000u)), 10_000u, null))
    }

    @Test
    fun one_step_at_a_time_the_most_pressing_first() {
        val protect = Next.Protect(one, 5_000uL)
        assertEquals(Next.Fund, nextStep(held, true, 1_000uL, true, protect))
        assertEquals(Next.OnBitcoin(1_000uL), nextStep(held, false, 1_000uL, true, protect))
        // Why no vault is offered for it, once the wallet looked, goes with it.
        assertEquals(
            Next.OnBitcoin(1_000uL, NoOffer.TooLittle),
            nextStep(held.copy(noOffer = NoOffer.TooLittle), false, 1_000uL, true, protect),
        )
        assertEquals(Next.Backup, nextStep(held, false, null, true, protect))
        // Nothing held: no backup to nag about yet.
        assertEquals(protect, nextStep(held.copy(balance = Balance(0uL, 0uL, 0uL, 0uL, 0uL, 0uL, 0uL)), false, null, true, protect))
        val ending = held.copy(contracts = listOf(contract(one, 10_100u)))
        assertEquals(Next.Renew(one, 100u), nextStep(ending, false, null, false, protect))
        assertEquals(protect, nextStep(held, false, null, false, protect))
        assertNull(nextStep(held, false, null, false, null))
    }

    @Test
    fun while_a_contract_opens_its_coin_still_onchain_gets_no_card_of_its_own() {
        // The coin paying for it counts onchain until its funding is signed, but no contract is offered for it then.
        val coin = Balance(0uL, 0uL, 105_898uL, 0uL, 0uL, 0uL, 0uL)
        val before = held.copy(balance = coin, noOffer = NoOffer.NoCoin)
        assertEquals(
            Next.OnBitcoin(105_898uL, NoOffer.NoCoin),
            nextStep(before, false, waiting(coin, offered = false, opening = false), false, null),
        )
        // Opening: Home's "Opening a contract" says it, not a card that it is not in Licash yet.
        val opening = before.copy(opening = one)
        assertNull(nextStep(opening, false, waiting(coin, offered = false, opening = opening.opening != null), false, null))
    }

    @Test
    fun a_contract_is_never_offered_for_bitcoin_the_live_contracts_have_room_to_cover() {
        // The owner's case: a contract protecting at one hub, a coin onchain, and an offer at another hub.
        val coin = Balance(0uL, 0uL, 87_331uL, 0uL, 55_000uL, 0uL, 0uL)
        val ui = held.copy(
            balance = coin,
            offer = offer,
            contracts = listOf(contract(one, 20_000u)),
        )
        // Without room counted: the card proposing a contract, as it was.
        assertEquals(Next.Confirm, nextStep(ui, false, waiting(coin, offered = true, opening = false), false, null))
        // The contract has room for the 32,331 sat that is not its own change: moved, not given a contract.
        val room = 131_071uL
        assertEquals(true, roomFor(coin, room))
        val next = nextStep(ui, false, waiting(coin, offered = false, opening = false), false, null, room)
        assertEquals(Next.OnBitcoin(32_331uL, null, roomy = true), next)
        val words = stepWords(next!!)!!
        assertEquals("32,331 sat ready to move", words.title)
        assertEquals(ROOMY, words.line)
        assertFalse(words.line.contains("contract with it"))
        // Not enough room for all of it: the offer stays.
        assertEquals(Next.Confirm, nextStep(ui, false, null, false, null, room = 32_330uL))
        // An offer declined says nothing more, room or not.
        assertNull(nextStep(ui.copy(offerDeclined = true), false, waiting(coin, offered = true, opening = false), false, null, room))
    }

    @Test
    fun a_coin_that_arrived_is_said_as_one_to_use_in_licash() {
        assertEquals(
            StepWords("Your bitcoin arrived", "Open a contract with it to use it in Licash.", "Review"),
            stepWords(Next.Confirm),
        )
    }

    @Test
    fun each_step_says_what_to_do_in_a_line() {
        assertNull(stepWords(Next.Fund))
        assertEquals(
            StepWords("Renew your contract at One within 7 days", "Open a new one to keep paying there.", "Renew"),
            stepWords(Next.Renew(one, 1_008u), "One"),
        )
        assertEquals("Back up", stepWords(Next.Backup)?.action)
        assertEquals("5,000 sat at One not protected", stepWords(Next.Protect(one, 5_000uL), "One")?.title)
        // The first vault: paid from the balance, no deposit needed.
        assertEquals(
            "Open a contract paid from your balance: no deposit needed.",
            stepWords(Next.Protect(one, 5_000uL, first = true), "One")?.line,
        )
    }

    @Test
    fun bitcoin_no_vault_is_offered_for_says_only_the_reason_the_wallet_found() {
        // Not looked yet, or looking: no reason claimed, "too little" least of all.
        val unknown = stepWords(Next.OnBitcoin(105_898uL))
        assertEquals("105,898 sat ready to move", unknown?.title)
        assertEquals("Move it", unknown?.action)
        assertEquals("Not in Licash yet. Open a contract with it, or move it to Licash to use it there.", unknown?.line)
        assertFalse(unknown!!.line.contains("little"))
        assertEquals(unknown.line, notOffered(NoOffer.NoCoin))
        // Each reason found, in its own words.
        assertEquals("Too little for a contract. Move it to Licash to use it there.", notOffered(NoOffer.TooLittle))
        assertEquals("None of your hubs opens contracts. Move it to Licash to use it there.", notOffered(NoOffer.NoHub))
        assertEquals(
            "You have a contract at hub.example already. Move it to Licash to use it there.",
            notOffered(NoOffer.Busy("https://hub.example", closing = false)),
        )
        assertEquals(
            "Your contract at hub.example is still closing. Move it to Licash, or protect it once that is over.",
            notOffered(NoOffer.Busy("https://hub.example/", closing = true)),
        )
        assertEquals("No hub offers a contract long enough to be of use. Move it to Licash to use it there.", notOffered(NoOffer.TooShort))
        assertEquals("A contract would cost more than half of it. Move it to Licash to use it there.", notOffered(NoOffer.Costly))
        assertEquals("No contract takes this coin whole. See what each hub offers.", notOffered(NoOffer.NoFit))
        assertEquals(
            "hub.example offers no contract right now. Try later, or move it to Licash.",
            notOffered(NoOffer.Unanswered("https://hub.example")),
        )
        assertEquals(notOffered(NoOffer.Costly), stepWords(Next.OnBitcoin(40_000uL, NoOffer.Costly))?.line)
    }
}
