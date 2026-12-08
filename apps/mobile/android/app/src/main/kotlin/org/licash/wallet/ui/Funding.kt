package org.licash.wallet.ui

import org.licash.core.Contract
import org.licash.core.ContractRange
import org.licash.core.ContractState
import org.licash.core.Kind
import org.licash.wallet.Ui
import org.licash.wallet.sat
import org.licash.wallet.total
import org.licash.wallet.satToMsat

/** Where a first funding stands, in the order it goes. */
internal enum class FundingStage(val title: String) {
    WAITING("Waiting"),
    SEEN("Seen"),
    IN_BLOCK("In a block"),
    OPENING("Opening contract"),
    READY("Ready"),
}

/**
 * Whether the first funding is guided unasked: a hub chosen, and nothing
 * protected, held in notes or paid in or out with them yet. A wallet that
 * ever did more is never guided again.
 */
internal fun guiding(ui: Ui): Boolean =
    ui.hubs.isNotEmpty() && ui.contracts.isEmpty() && ui.paid.isEmpty() &&
        ui.balance.notesMsat == 0uL && ui.balance.notesPendingMsat == 0uL && ui.balance.moving == 0uL &&
        ui.history.all { it.kind == Kind.ONCHAIN || it.kind == Kind.CONTRACT }

/**
 * Whether the guide asked for again at `since` (seconds since 1970) still
 * shows: with a hub, until a vault asked for since then protects (or did,
 * and ended). Never asked: no.
 */
internal fun guideAsked(ui: Ui, since: Long?): Boolean =
    since != null && ui.hubs.isNotEmpty() && ui.contracts.none {
        it.createdAt >= since &&
            (it.state == ContractState.Protecting || it.state == ContractState.Ending || it.state == ContractState.Closed)
    }

/**
 * The vault the guide asked for at `since` led to, if any yet: the newest
 * of those made since that is being set up or protects. None never asked.
 */
internal fun guidedVault(ui: Ui, since: Long?): Contract? = since?.let { from ->
    ui.contracts.filter { it.createdAt >= from }.sortedByDescending { it.createdAt }.firstOrNull {
        it.state == ContractState.Opening || it.state == ContractState.Confirming || it.state == ContractState.Protecting
    }
}

/**
 * Where the first funding of `ui` stands, guided since `since` if ever:
 * its vault being set up or protecting, once there is one, whatever is on
 * Bitcoin then; before, what was paid there.
 */
internal fun stage(ui: Ui, since: Long? = ui.guideSince): FundingStage {
    val vault = guidedVault(ui, since)
    return when {
        vault?.state == ContractState.Protecting -> FundingStage.READY
        ui.opening != null || vault != null || ui.paid.isNotEmpty() -> FundingStage.OPENING
        ui.balance.onchain > ui.balance.kept -> FundingStage.IN_BLOCK
        ui.incoming.isNotEmpty() -> FundingStage.SEEN
        else -> FundingStage.WAITING
    }
}

/**
 * The mark of `step` once the funding is at `at`: done before it, to come
 * after it, and under way at it, but where nothing more is waited for: in
 * a block is enough, and ready is the end.
 */
internal fun markOf(step: FundingStage, at: FundingStage): Mark = when {
    step.ordinal < at.ordinal -> Mark.DONE
    step != at -> Mark.NEXT
    step == FundingStage.IN_BLOCK || step == FundingStage.READY -> Mark.DONE
    else -> Mark.NOW
}

/** What `stage` says under its title, once at it: `coming`, the sat on their way. */
internal fun stageSays(stage: FundingStage, coming: ULong): String = when (stage) {
    FundingStage.WAITING -> "Send bitcoin to this address, from any wallet or exchange."
    FundingStage.SEEN -> "${sat(coming)} on its way. One block is enough, about 10 minutes."
    FundingStage.IN_BLOCK -> "Your bitcoin is here. Open your contract to use it in Licash."
    FundingStage.OPENING -> "This takes a few minutes. You can leave the app."
    FundingStage.READY -> "Protected. Pay and receive in a tap."
}

/**
 * What a first deposit is asked to be, at least, in sat: one figure, the
 * same at every hub, above what the smallest vault costs with its reserve
 * at any of them but one nearly full. Not a quote: the vault's own page
 * says what it costs, before it is paid.
 */
internal const val FIRST_DEPOSIT = 50_000uL

/** How much to send, said over the address: one short line, the split below it says where it goes. */
internal val HOW_MUCH = "Send at least ${sat(FIRST_DEPOSIT)}."

/**
 * Where a first deposit goes at a hub of `range`, as its terms say now, in
 * sat: `fee`, the hub's opening fee (flat, so a larger deposit loses less of
 * itself to it); `reserve`, hers, counted in the balance and held until the
 * contract ends; and the rest, `spend`. `interest`: the hub takes interest
 * on her part, which comes off too.
 */
internal data class DepositSplit(val fee: ULong, val reserve: ULong, val spend: ULong, val interest: Boolean)

/** [DepositSplit] of `deposit` at `range`: none if it pays for no more than the reserve and that fee. */
internal fun depositSplit(deposit: ULong, range: ContractRange): DepositSplit? {
    if (deposit <= range.reserve + range.fee) return null
    return DepositSplit(range.fee, range.reserve, deposit - range.reserve - range.fee, range.ppmYearFunded > 0u)
}

/** What a deposit's parts are called in its legend. */
internal const val SPLIT_FEE = "Hub fee"
internal const val SPLIT_RESERVE = "Reserve, held for you"
internal const val SPLIT_SPEND = "To spend"

/** Said under the split of a deposit when the hub takes interest. */
internal const val SPLIT_INTEREST = "Interest comes off too."

/**
 * The hub a first vault can be paid for from the balance at, with no
 * deposit: the first opening vaults, not full, while the notes held are
 * more than its reserve and opening fee. None otherwise.
 */
internal fun balanceHub(ui: Ui): String? = ui.hubs.firstOrNull { hub ->
    val terms = hub.contracts ?: return@firstOrNull false
    val range = terms.range ?: return@firstOrNull false
    !terms.full && ui.balance.notesMsat > satToMsat(range.reserve + range.fee)
}?.url

/** What paying for a first vault from the balance is, said over its button. */
internal const val USE_BALANCE_SAYS = "Pay for your contract from your balance: no deposit needed. A swap provider " +
    "turns part of it into the contract's coin, and the contract opens on it by itself."

/** The range of the hub a first vault is opened at: the first that opens them, as its terms last said. */
internal fun firstRange(ui: Ui): ContractRange? = ui.hubs.firstNotNullOfOrNull { it.contracts?.range }

/**
 * How much more to send, folded under the address: her deposit sizes her
 * vault, the hub adding the rest of it, so more than she means to spend
 * leaves room to swap some out later, for more room to receive protected.
 */
internal const val DEPOSIT_MORE =
    "Send a bit more than you expect to spend. Your contract is sized to your deposit, so the extra leaves " +
        "room to swap some out later if you need more room to receive."

/** Said of bitcoin in a block that no vault is offered for. */
internal const val NO_VAULT_YET = "No contract fits it yet. Send more, or see it under your balance."

/** Home's card back to the guide, the funding at `at`. */
internal fun setupWords(at: FundingStage): StepWords = StepWords(
    if (at == FundingStage.OPENING) "Opening your contract" else "Set up your contract",
    when (at) {
        FundingStage.WAITING -> "Send bitcoin to open it. It protects what you hold."
        FundingStage.SEEN -> "Your bitcoin is on its way."
        FundingStage.IN_BLOCK -> "Your bitcoin arrived. Open your contract."
        FundingStage.OPENING -> "A few minutes. You can leave the app."
        FundingStage.READY -> "Your contract is ready."
    },
    // While it opens there is nothing to do: the card is the way to its progress, with no button.
    if (at == FundingStage.OPENING) "" else "Continue",
)

/**
 * How far the contract being opened is, 0 to 1, for Home's card: none unless
 * the funding is at [FundingStage.OPENING]. 0 while its first step is not
 * known.
 */
internal fun openingProgress(ui: Ui, at: FundingStage = stage(ui)): Float? {
    if (at != FundingStage.OPENING) return null
    val vault = guidedVault(ui, ui.guideSince) ?: return 0f
    val step = vault.step ?: return 0f
    return setup(step, vault.transfer).first / SETUP_STEPS
}

/**
 * Whether the wallet is set up step by step, on screens of their own
 * ([Setup]): with no hub yet; with one and nothing held or done yet
 * ([guiding]); or guided since `since`, until its vault protects and that
 * was said once. A wallet in use that never asked is not.
 */
internal fun setupDue(ui: Ui, since: Long? = ui.guideSince): Boolean =
    ui.hubs.isEmpty() || guiding(ui) || guideAsked(ui, since) || (since != null && stage(ui, since) == FundingStage.READY)

/**
 * Whether there is anything to send with: a balance, or a vault open or
 * being opened, which one is on its way to. Else Send only says what is
 * missing.
 */
internal fun canSend(ui: Ui): Boolean = ui.balance.total > 0uL || hasVault(ui.contracts)

/**
 * Whether the tour replayed from Settings offers the guide to a vault: for
 * a wallet with a hub and no vault protecting or being set up yet. One
 * with a vault would be guided to fund another, waiting for bitcoin it
 * never meant to send.
 */
internal fun guideOffered(ui: Ui): Boolean = ui.wallet && ui.hubs.isNotEmpty() && !hasVault(ui.contracts)

/**
 * Whether the notes a vault was funded with are not in the balance yet: the
 * core's driver records their receipt (`fundedReceived`), and a close before
 * it would lose them, so it waits.
 */
internal fun notesPending(c: Contract): Boolean = c.funded > 0uL && !c.fundedReceived

/** Whether a vault of `contracts` protects, or is being set up to. */
internal fun hasVault(contracts: List<Contract>): Boolean = contracts.any {
    it.state == ContractState.Opening || it.state == ContractState.Confirming || it.state == ContractState.Protecting
}

/**
 * The vault of `now` seen turning on: protecting, and being set up as
 * `before` (states by id) last saw it. None at the first look, whose
 * `before` is empty, so a vault on before the app was opened is not said.
 */
internal fun turnedOn(before: Map<String, ContractState>, now: List<Contract>): Contract? = now.firstOrNull {
    it.state == ContractState.Protecting &&
        (before[it.id] == ContractState.Opening || before[it.id] == ContractState.Confirming)
}

/** What a vault being opened says while it waits to catch up with Bitcoin, its first step. */
internal const val CATCHING_UP_FIRST = "Catching up with Bitcoin first. It opens by itself once done."

/** Said in a line where a vault turning on does not take her away from: paying or being paid. */
internal const val VAULT_ON = "Your contract is ready"

/** Said under what is paid into a hub with no vault there ([hasVault]): each time, as it is true each time. */
internal const val RECEIVED_UNPROTECTED = "No contract yet: what you receive is held by your hub, not protected."

/** Said where Send was asked for with nothing to send. */
internal const val NOTHING_TO_SEND = "Nothing to send yet. Fund your contract first."
