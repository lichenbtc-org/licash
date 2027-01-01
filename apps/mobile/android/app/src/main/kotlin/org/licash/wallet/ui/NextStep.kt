package org.licash.wallet.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.licash.core.Balance
import org.licash.core.Contract
import org.licash.core.ContractState
import org.licash.core.ExitStep
import org.licash.core.Kind
import org.licash.core.State
import org.licash.core.NoOffer
import org.licash.core.Recovery
import org.licash.wallet.DISPUTED
import org.licash.wallet.Ui
import org.licash.wallet.carriedOn
import org.licash.wallet.sat
import org.licash.wallet.total

/**
 * The one thing Home suggests doing next, the most pressing first: act on a
 * vault whose deadline is near; fund a first vault; open one for bitcoin
 * that arrived; renew a vault about to end; move from a
 * wallet with no recovery words; back up a wallet made here;
 * protect what a hub holds beyond its vaults; send what is held onchain.
 * Nothing if all is well.
 */
internal sealed interface Next {
    /** The vault at `hub` (none if not known) needs her by a deadline, as `need` says, for `amount` sat. */
    data class Urgent(val need: Need, val hub: String?, val amount: ULong = 0uL) : Next

    /** No vault yet: Home guides the first funding. */
    data object Fund : Next

    /** Bitcoin arrived that a vault is offered for. */
    data object Confirm : Next

    /**
     * Bitcoin arrived that no vault is offered for: `coin` sat, to use in
     * Licash once moved there; `why` none is, once the wallet looked. `roomy`:
     * the live contracts have room to cover it, so it is moved, not given one.
     */
    data class OnBitcoin(val coin: ULong, val why: NoOffer? = null, val roomy: Boolean = false) : Next

    /** A wallet made here, never backed up, holding something. */
    data object Backup : Next

    /** A wallet with no recovery words, made before they were 12: to move from. */
    data object Wordless : Next

    /** The vault at `hub` is to be renewed within `blocks` blocks: 0 if that is past. */
    data class Renew(val hub: String, val blocks: UInt) : Next

    /**
     * `missing` sat at `hub` not protected, as [suggestProtecting] says:
     * the `first` vault, if none is open or being opened.
     */
    data class Protect(val hub: String, val missing: ULong, val first: Boolean = false) : Next

    /**
     * `coin` sat held onchain and nothing in Licash, all of it the wallet's
     * own payouts and change: sent from the Onchain page, not offered a
     * contract at once.
     */
    data class Onchain(val coin: ULong) : Next
}

/**
 * What is held onchain when that is all the wallet holds and all of it is
 * its own payouts and change (a contract closed, a payment sent out), none
 * on its way anywhere: [Next.Onchain]. Not while a contract is being opened.
 */
internal fun heldOnchain(ui: Ui): Next.Onchain? {
    val b = ui.balance
    if (b.onchain == 0uL || b.moving != 0uL || ui.opening != null || !protection(b).onchainOnly) return null
    val returned = ui.history.firstOrNull { it.state == State.DONE && (it.kind == Kind.CLOSED || it.kind == Kind.ONCHAIN) }
    return Next.Onchain(b.onchain).takeIf { b.onchain <= b.kept || returned?.kind == Kind.CLOSED }
}

/** What a vault needs of her by a deadline, the most pressing first. */
internal enum class Need {
    /** A forced close's claim needs a higher fee than she allowed. */
    FEE,

    /** A forced close due failed: tried again while the app is open. */
    FORCE_FAILED,

    /** A hub answered a forced close: the app is to stay online to check it. */
    DISPUTE,

    /** Its money is to be paid out as it ends, and she did not allow it. */
    CONSENT,

    /** It ends sooner than her exit margin: nothing is done by itself, allowed or not. */
    TOO_SHORT,
}

/**
 * The most pressing [Need] of `ui`'s vaults, if any: what [exitNotices]
 * tells her in a notification, which she may have turned off.
 */
internal fun urgent(ui: Ui): Next.Urgent? {
    fun of(r: Recovery, need: Need) = Next.Urgent(need, ui.contracts.find { it.id == r.id }?.hub, r.claimed)
    val closing = ui.recoveries.mapNotNull {
        when {
            it.feeCapped && carriedOn(it) -> of(it, Need.FEE)
            it.stage in DISPUTED -> of(it, Need.DISPUTE)
            else -> null
        }
    }
    // As last looked at, while any protects: not of one ended or being forced closed since.
    val live = ui.contracts.filter { it.state == ContractState.Protecting }.map { it.id } - ui.recoveries.map { it.id }.toSet()
    val exiting = ui.exits.filter { it.id in live }.mapNotNull {
        when (it.step) {
            ExitStep.NEEDS_CONSENT -> Next.Urgent(Need.CONSENT, it.hub, it.uncovered + it.owed)
            ExitStep.NEVER_FITTED -> Next.Urgent(Need.TOO_SHORT, it.hub, it.uncovered + it.owed)
            ExitStep.FORCE_CLOSING -> if (it.error != null) Next.Urgent(Need.FORCE_FAILED, it.hub, it.uncovered + it.owed) else null
            else -> null
        }
    }
    return (closing + exiting).minByOrNull { it.need }
}

/** The block a vault is to be renewed by: where its terms are not read, the block it stops protecting. */
internal fun Contract.renewal(): UInt = if (renewBy > 0u) renewBy else protectsUntil

/** Blocks before a vault is to be renewed by that Home suggests renewing it: two weeks of Bitcoin's. */
internal const val RENEW_BLOCKS = 2_016u

/**
 * The vault to renew in `contracts` at chain `height`: one protecting that
 * is to be renewed within `within` blocks, at a hub with no other vault protecting
 * longer nor one being opened (`opening`). The soonest to end first.
 */
internal fun renewing(contracts: List<Contract>, height: UInt, opening: String?, within: UInt = RENEW_BLOCKS): Next.Renew? {
    if (height == 0u) return null
    // A vault on its way, or one protecting past the window, at that hub: renewed already.
    fun renewed(hub: String) = opening?.let { sameHub(it, hub) } == true || contracts.any {
        sameHub(it.hub, hub) && (
            it.state == ContractState.Opening || it.state == ContractState.Confirming ||
                (it.state == ContractState.Protecting && it.renewal() > height + within)
            )
    }
    return contracts
        .filter { it.state == ContractState.Protecting && it.protectsUntil > height && it.renewal() <= height + within }
        .filter { !renewed(it.hub) }
        .minByOrNull { it.renewal() }
        ?.let { Next.Renew(it.hub, if (it.renewal() > height) it.renewal() - height else 0u) }
}

/**
 * Whether the live contracts' `room` covers what is waiting on Bitcoin
 * ([coinWaiting]) whole: then it is moved to Licash, never given a contract
 * of its own.
 */
internal fun roomFor(balance: Balance, room: ULong): Boolean = coinWaiting(balance)?.let { it <= room } == true

/**
 * The next step for `ui`, of those [Next] lists, in its order: `guided`
 * while [guiding], `onBitcoin` a coin no vault is offered for ([waiting]),
 * `backupDue` for a wallet made here not backed up yet, `unprotected` what
 * a hub holds beyond its vaults, if suggested. `room` is what the live
 * vaults could still cover ([liveRoom]), `wordless` a wallet with no recovery words.
 */
internal fun nextStep(
    ui: Ui,
    guided: Boolean,
    onBitcoin: ULong?,
    backupDue: Boolean,
    unprotected: Next.Protect?,
    room: ULong = 0uL,
    wordless: Boolean = false,
): Next? = urgent(ui) ?: when {
    guided -> Next.Fund
    heldOnchain(ui) != null && !hasVault(ui.contracts) -> if (wordless) Next.Wordless else if (backupDue) Next.Backup else unprotected ?: heldOnchain(ui)
    ui.offer != null && !ui.offerDeclined && ui.opening == null && !roomFor(ui.balance, room) -> Next.Confirm
    onBitcoin != null -> Next.OnBitcoin(onBitcoin, ui.noOffer, roomFor(ui.balance, room))
    else -> renewing(ui.contracts, ui.chain.height.toUInt(), ui.opening)
        ?: Next.Wordless.takeIf { wordless }
        ?: Next.Backup.takeIf { backupDue && ui.balance.total > 0uL }
        ?: unprotected ?: heldOnchain(ui)
}

/** What a step says: its title and a line under it, and its button. */
internal data class StepWords(val title: String, val line: String, val action: String)

/** The words of `next`, at `hub` as named to her, `blockSecs` a block. */
internal fun stepWords(next: Next, hub: String = "", blockSecs: UInt = BITCOIN_BLOCK_SECONDS): StepWords? = when (next) {
    Next.Fund -> null
    is Next.Urgent -> urgentWords(next, hub)
    Next.Confirm -> StepWords("Your bitcoin arrived", "Open a contract with it to use it in Licash.", "Review")
    is Next.OnBitcoin -> StepWords("${sat(next.coin)} not in Licash yet", if (next.roomy) ROOMY else notOffered(next.why), "Open a contract")
    Next.Backup -> StepWords(
        "Back up your wallet",
        "Save your recovery words. Without them, a lost phone is lost money.",
        "Back up",
    )
    Next.Wordless -> StepWords("Move to a new wallet", NO_WORDS, "Why")
    is Next.Renew -> StepWords(
        if (next.blocks == 0u) "Renew your contract at $hub now" else "Renew your contract at $hub within ${span(next.blocks.toLong(), blockSecs)}",
        "Open a new one so what you hold there stays protected.",
        "Renew",
    )
    is Next.Protect -> StepWords(
        "${sat(next.missing)} at $hub not protected",
        if (next.first) "Open a contract paid from your balance: no deposit needed." else "Beyond your contract, you trust the hub.",
        "Protect",
    )
    is Next.Onchain -> StepWords("${sat(next.coin)} held onchain", "Yours to send. Open a contract only when you want it in Licash.", "Send")
}

/** The words of a vault needing her, at `hub` as named to her (empty if not known). */
private fun urgentWords(next: Next.Urgent, hub: String): StepWords {
    val at = if (hub.isEmpty()) "" else " at $hub"
    return when (next.need) {
        Need.FEE -> StepWords("Closing your contract$at needs a higher fee", "Allow it now, or ${sat(next.amount)} may be lost.", "Review")
        Need.FORCE_FAILED -> StepWords("Your contract$at could not be closed", "Keep Licash open: it tries again.", "Review")
        Need.DISPUTE -> StepWords("Keep Licash online", "The hub answered your forced close$at. Licash checks its proof in time only while online.", "Review")
        Need.CONSENT -> StepWords("Your contract$at ends soon", "${sat(next.amount)} there needs your OK to be paid out to you.", "Review")
        Need.TOO_SHORT -> StepWords("Your contract$at ends soon", "Pay out ${sat(next.amount)} there, or force the contract closed.", "Review")
    }
}

/** What is said of bitcoin onchain that the live contracts have room to cover. */
internal const val ROOMY = "Open a contract with it to use it in Licash."

/**
 * What is said of bitcoin onchain that no vault is offered for: why, as far
 * as the wallet found (`why`, null before it looked), then what to do. Never
 * a reason it did not find.
 */
internal fun notOffered(why: NoOffer?): String = when (why) {
    null, NoOffer.NoCoin -> "Open a contract with it to use it in Licash."
    NoOffer.NoHub -> "None of your hubs opens contracts. Try another hub."
    is NoOffer.Busy -> if (why.closing) {
        "Your contract at ${name(why.hub)} is still closing. Open a new one once that is over."
    } else {
        "You have a contract at ${name(why.hub)} already. Try another hub."
    }
    NoOffer.TooLittle -> "Too little for a contract."
    NoOffer.Costly -> "A contract would cost more than half of it."
    NoOffer.NoFit -> "No contract takes this coin whole. See what each hub offers."
    is NoOffer.Unanswered -> "${name(why.hub)} offers no contract right now. Try later."
    NoOffer.TooShort -> "No hub offers a contract long enough to be of use."
}

/**
 * A step Home suggests, in a card: `tag` names it for the tests. No button
 * if its action says nothing: the card itself is tapped. `progress`, 0 to 1,
 * draws a bar under it, for a step that goes on by itself.
 */
@Composable
internal fun StepCard(words: StepWords, icon: ImageVector, tag: String, progress: Float? = null, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Column(
        Modifier.fillMaxWidth().padding(top = 16.dp).clip(RoundedCornerShape(20.dp))
            .background(colors.surfaceContainer).clickable(onClick = onClick).padding(16.dp).testTag(tag),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, contentDescription = null, Modifier.size(24.dp), tint = colors.primary)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(words.title, style = MaterialTheme.typography.titleMedium)
                Text(words.line, style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
            }
        }
        if (progress != null) {
            Spacer(Modifier.height(12.dp))
            LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth().testTag("$tag-progress"))
        }
        if (words.action.isNotEmpty()) {
            Spacer(Modifier.height(12.dp))
            BigButton(words.action, Modifier.fillMaxWidth().testTag("$tag-go"), quiet = true, onClick = onClick)
        }
    }
}

/** Whether `next` is shown as a line ([StepRow]) rather than a card: a warning that asks one thing. */
internal fun asRow(next: Next): Boolean = next == Next.Backup || next == Next.Wordless

/**
 * A step that warns, on one line: its title and its action beside it, tagged
 * `tag` and, for the action, `tag-go`. The line under the title is for the
 * card, not for a row.
 */
@Composable
internal fun StepRow(words: StepWords, tag: String, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth().padding(top = 16.dp).clip(RoundedCornerShape(16.dp))
            .background(colors.error.copy(alpha = 0.12f)).clickable(onClick = onClick)
            .heightIn(min = 48.dp).padding(start = 16.dp, end = 4.dp).testTag(tag),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Default.Warning, contentDescription = null, Modifier.size(20.dp), tint = colors.error)
        Spacer(Modifier.width(12.dp))
        Text(
            words.title,
            Modifier.weight(1f),
            style = MaterialTheme.typography.titleSmall,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        TextButton(onClick = onClick, modifier = Modifier.testTag("$tag-go")) { Text(words.action) }
    }
}

/**
 * How much of what is available in Licash its contracts cover, as a gauge:
 * gold for what they cover, the rest of the track what the hubs hold on
 * their word. Its words, under it, tagged `protection`. With only bitcoin
 * onchain held, no gauge: it says so ([HELD_ONCHAIN]).
 */
@Composable
internal fun VaultGauge(held: Protection, onClick: () -> Unit) {
    val label = held.label ?: return
    val colors = MaterialTheme.colorScheme
    val onchain = label == HELD_ONCHAIN
    Column(
        Modifier.padding(top = 12.dp).clip(RoundedCornerShape(12.dp)).clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        // Bitcoin held onchain is neither protected nor on credit: no gauge to fill, its own sign, none of the gold.
        if (!onchain) {
            Box(Modifier.width(180.dp).height(8.dp).clip(RoundedCornerShape(4.dp)).background(colors.surfaceContainerHighest)) {
                val share = if (held.shield == Shield.ALL) 1f else held.percent / 100f
                if (share > 0f) {
                    Box(Modifier.fillMaxWidth(share).fillMaxHeight().clip(RoundedCornerShape(4.dp)).background(colors.primary))
                }
            }
        }
        Row(Modifier.padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(
                when {
                    onchain -> Glyphs.bitcoin
                    held.shield == Shield.NONE -> Glyphs.shieldOff
                    else -> Glyphs.shield
                },
                contentDescription = null,
                Modifier.size(16.dp),
                tint = if (held.shield == Shield.ALL && !onchain) colors.primary else colors.onSurfaceVariant,
            )
            Spacer(Modifier.width(6.dp))
            Text(
                label,
                modifier = Modifier.testTag("protection"),
                style = MaterialTheme.typography.labelLarge,
                color = colors.onSurfaceVariant,
            )
        }
    }
}
