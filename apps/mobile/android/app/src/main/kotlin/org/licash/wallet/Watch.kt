package org.licash.wallet

import org.licash.core.Activity
import org.licash.core.Contract
import org.licash.core.ContractExit
import org.licash.core.ContractState
import org.licash.core.ExitStep
import org.licash.core.Details
import org.licash.core.Kind
import org.licash.core.Recovery
import org.licash.core.RecoveryStage
import org.licash.core.State
import org.licash.wallet.ui.BITCOIN_BLOCK_SECONDS
import org.licash.wallet.ui.PublishWindow
import org.licash.wallet.ui.blockClock
import org.licash.wallet.ui.publishWindow

/*
 * What keeps the app at work out of sight, and what it tells of then. A
 * payment under way finishes only while the app runs: a payout's coin is
 * claimed before its deadline, notes locked to the wallet are claimed, a
 * deposit is swapped in. Pure, apart from Android: the engine acts on it.
 */

/** How closely to watch what is under way. */
enum class Watch {
    /** Nothing under way. */
    NONE,

    /** Nothing urgent: a look now and then. */
    LATER,

    /** A payment the app finishes: kept at work, in a foreground service. */
    NOW,
}

/**
 * Lines under way for longer are stuck, their hub or provider gone: nothing
 * left to finish in time, and not to keep the app at work for ever.
 */
internal const val STALE_SECS = 7 * 24 * 3600L

/** A Lightning invoice asked is looked for so long after: perhaps paid out of sight. */
internal const val ASKED_SECS = 24 * 3600L

/**
 * Seconds past an invoice's expiry the app stays at work: a payment made in
 * time is locked to the wallet by its provider a round or two later.
 */
internal const val PAYABLE_GRACE_SECS = 60L

/** The most an invoice keeps the app at work, from when one was last asked: a day, as long as a provider's invoice is payable. */
internal const val PAYABLE_MOST_SECS = ASKED_SECS

/**
 * Whether a payment of an invoice asked may still come at `now`: before
 * the last one expires and a minute after, within a day of the last
 * asked. Its provider gives the wallet minutes to claim it once paid, or the
 * payment goes back to the payer, so the app stays at work meanwhile. Not
 * known when one was asked (another install's, restored): not payable.
 */
internal fun payable(ui: Ui, now: Long): Boolean {
    val until = ui.payableUntil ?: return false
    val asked = ui.asked ?: return false
    return now <= until + PAYABLE_GRACE_SECS && now < asked + PAYABLE_MOST_SECS
}

/** Whether only an invoice that may still be paid keeps the app at work now, nothing else under way. */
internal fun waitingForLightning(ui: Ui, now: Long): Boolean =
    payable(ui, now) && watchOf(ui.copy(payableUntil = null), now) != Watch.NOW

/** How closely to watch what `ui` shows under way, at `now` in seconds since the epoch. */
internal fun watchOf(ui: Ui, now: Long): Watch {
    val contracting = ui.opening != null || ui.balance.moving > 0uL || ui.paid.isNotEmpty() ||
        ui.contracts.any { it.state == ContractState.Opening || it.state == ContractState.Confirming }
    // Of unknown age: perhaps not stuck.
    // A bearer note waiting is in limbo for as long as its owner leaves it: nothing to watch.
    val under = ui.history.filter { it.state == State.PENDING && it.kind != Kind.BEARER && (it.at ?: now) > now - STALE_SECS }
    val asked = ui.asked?.let { it > now - ASKED_SECS } ?: false
    // A forced close moves on with blocks, an hour or a day apart: a look now and then.
    val forcing = ui.recoveries.any { carriedOn(it) }
    // A proof posted: a challenge of it is answered within hours, not when a periodic job comes.
    val disputed = ui.recoveries.any { it.stage in DISPUTED }
    // Mailed to its payee within the hour unless collected at its hub: a look now and then does.
    val delivering = ui.onTheirWay > 0u
    // A contract protecting nears its end by blocks: its exit is looked at now and then.
    val protecting = ui.contracts.any { it.state == ContractState.Protecting }
    return when {
        contracting || disputed || payable(ui, now) || under.any { it.kind != Kind.REFRESHED && it.kind != Kind.HUB_BACKUP && !unpaid(it, ui.under[it.key]) } -> Watch.NOW
        under.isNotEmpty() || asked || forcing || delivering || protecting -> Watch.LATER
        else -> Watch.NONE
    }
}

/**
 * Whether the app is behind Bitcoin: its light client downloading or
 * catching up, or the wallet's payments not looked for up to the blocks
 * its hubs index, or without a hub, to the chain's tip: a wallet with no hub
 * looks for the coins of its addresses all the same.
 */
internal fun behind(ui: Ui): Boolean {
    if (ui.chain.importing >= 0 || !ui.chain.synced) return true
    val scan = ui.scan ?: return true
    return scan.next <= scan.height
}

/** Blocks behind past which catching up is long, a first start or days away: about a day. */
internal const val FAR_BEHIND = 144

/** Behind Bitcoin for a while in sight, after which the service keeps catching up out of sight. */
internal const val CATCH_UP_AFTER_MS = 15_000L

/**
 * Whether the service should keep catching up, should she leave the app:
 * behind for [CATCH_UP_AFTER_MS] in sight (`behindMs`), or at once if it is
 * far behind, headers imported, or many blocks to download or look in. A
 * catch-up of seconds shows none.
 */
internal fun catchUpOutOfSight(ui: Ui, behindMs: Long): Boolean {
    if (!behind(ui)) return false
    if (behindMs >= CATCH_UP_AFTER_MS) return true
    val chain = ui.chain
    val downloading = chain.importing >= 0 || chain.peerHeight - chain.height > FAR_BEHIND
    val looking = ui.scan?.let { it.height.toLong() - it.next.toLong() > FAR_BEHIND } ?: false
    return downloading || looking
}

/** A forced close's stages from the hub's answer until paid: kept at work, the hub's proof to check and challenge in time. */
internal val DISPUTED = setOf(
    RecoveryStage.ANSWERED,
    RecoveryStage.ASSERTED,
    RecoveryStage.CHALLENGING,
    RecoveryStage.CHALLENGED,
)

/** A notification of a contract's exit or forced close: `key` told once, `urgent` asking her to act or stay online. */
internal data class ExitNotice(val key: String, val urgent: Boolean, val text: String)

/**
 * The keys told once each of `notices` not `told` yet is posted (`post`
 * says whether it could be shown): one that could not is not told, so it
 * is tried again, and shown once notifications are allowed.
 */
internal fun telling(notices: List<ExitNotice>, told: Set<String>, post: (ExitNotice) -> Boolean): Set<String> =
    told + notices.filter { it.key !in told && post(it) }.map { it.key }

/**
 * What to tell of the contracts' `exits` this round and of the forced
 * closes `recoveries` disputed or held back by their claim's fee: what the
 * exit did, what she must do, and when to keep the app online. Amounts
 * only, never a hub's name. A claim's time is told from the chain's `height`
 * (0 while unknown), `blockSecs` a block and `now` in seconds.
 */
internal fun exitNotices(
    exits: List<ContractExit>,
    recoveries: List<Recovery>,
    height: Int = 0,
    blockSecs: UInt = BITCOIN_BLOCK_SECONDS,
    now: Long = 0L,
): List<ExitNotice> {
    val told = exits.mapNotNull { e ->
        val key = "exit ${e.id} ${e.step}"
        val done = e.error == null
        when (e.step) {
            ExitStep.NEEDS_CONSENT -> ExitNotice(
                key,
                true,
                if (e.owed == 0uL) {
                    "The contract protecting ${sat(e.uncovered)} ends soon. Allow exits on Home, " +
                        "or pay that money out yourself."
                } else {
                    "The contract protecting ${sat(e.uncovered)}, and ${sat(e.owed)} of payments owed to you that only " +
                        "forcing it closed recovers, ends soon. Allow exits on Home."
                },
            )
            ExitStep.NEVER_FITTED -> ExitNotice(
                key,
                true,
                "A contract ends sooner than your exit margin allows. Pay its money out or force close it yourself.",
            )
            ExitStep.CASHING_OUT -> if (done) ExitNotice(key, false, "Paying out ${sat(e.uncovered)} to your address as their contract ends") else null
            ExitStep.FOLDING -> if (done) ExitNotice(key, false, paidOutAndClosed(e.reserve)) else null
            ExitStep.FORCE_CLOSING -> if (done) {
                ExitNotice(key, true, "Not paid out in time: a contract forced closed. Keep Licash online until it is done.")
            } else {
                ExitNotice("$key failed", true, "A contract ending could not be forced closed. Open Licash to try again.")
            }
            ExitStep.WAITING, ExitStep.COVERED, ExitStep.PAYING -> null
        }
    }
    val disputed = recoveries.filter { it.stage in DISPUTED }.map {
        ExitNotice(
            "dispute ${it.id}",
            true,
            "A hub answered a forced close. Keep Licash online with a connection until it is done, " +
                "so a false proof is challenged in time.",
        )
    }
    // Its claim's window short: told at once.
    val capped = recoveries.filter { it.feeCapped && carriedOn(it) }.map {
        ExitNotice(
            "fee ${it.id}",
            true,
            feeCappedSays(it.reserve, it.publishBy, height, blockSecs, now),
        )
    }
    return told + disputed + capped
}

/** What a contract closed with its hub after its notes were paid out says comes back: its reserve only if it holds one of hers (0: none; not known: as with one). */
internal fun paidOutAndClosed(reserve: ULong?): String =
    if (reserve == 0uL) {
        "Contract paid out and closed: what was left is on its way back onchain"
    } else {
        "Contract paid out and closed: what was left and its reserve are on their way back onchain"
    }

/**
 * What a forced close held back by its claim's fee says pays it, by its
 * contract's reserve (0: none, her own coins; not known: as with one), and
 * the time its claim has (`publishBy`). Told long before it is read, so it
 * names a time of day, never a span.
 */
internal fun feeCappedSays(reserve: ULong?, publishBy: UInt?, height: Int, blockSecs: UInt, now: Long): String {
    val lead = if (reserve == 0uL) {
        "A forced close needs a higher fee than the one set for it to get its claim onchain, paid from your coins. "
    } else {
        "A forced close needs a higher fee than its reserve pays to get its claim onchain. "
    }
    return lead + when (val window = publishWindow(publishBy, height, blockSecs)) {
        is PublishWindow.Left ->
            "Open Licash and allow it now: it has until about ${blockClock(window.blocks, blockSecs, now)}."
        PublishWindow.Unknown -> "Open Licash and allow it now: how long it has left is not known."
        PublishWindow.Passed ->
            "Open Licash and allow it now: its time has run out, and the close fails if the hub takes back what it claimed first."
    }
}

/**
 * Whether `contract` still has steps to carry on: being opened or
 * confirmed, or protecting while the notes she funded it with are not in
 * her balance yet, issued only once its funding is buried.
 */
internal fun carriedOn(contract: Contract): Boolean = when (contract.state) {
    ContractState.Opening, ContractState.Confirming -> true
    ContractState.Protecting -> contract.funded > 0uL && !contract.fundedReceived
    else -> false
}

/** Whether `recovery` still has steps to carry on. */
internal fun carriedOn(recovery: Recovery): Boolean =
    recovery.stage !in setOf(RecoveryStage.DONE, RecoveryStage.LOST)

/**
 * A deposit whose own payment on Bitcoin was never sent: it ends only once
 * its hub cancels it. Where it stands unread, perhaps sent.
 */
internal fun unpaid(activity: Activity, details: Details?): Boolean =
    activity.kind == Kind.MOVED && details is Details.Moved && details.payment == null

/** The lines finished since last looked, and those under way now, by [key]. */
internal data class Look(val finished: List<Activity>, val under: Set<String>)

/**
 * Compare `history` with the lines under way `before`, and with every line
 * `seen` last time if known. Never looked before (`before` null, as on the
 * first start of an app that did not keep them): none finished, so nothing
 * done long ago is told of as new. A Lightning invoice paid and its notes
 * taken at once, never seen under way, finished too if not `seen` before.
 */
internal fun look(history: List<Activity>, before: Set<String>?, seen: Set<String>? = null): Look {
    val under = history.filter { it.state == State.PENDING }.map { it.key }.toSet()
    val finished = before?.let { b ->
        history.filter {
            it.state != State.PENDING &&
                (it.key in b || (seen != null && it.kind == Kind.INVOICE && it.key !in seen))
        }
    }
    return Look(finished.orEmpty(), under)
}

/**
 * What to tell of a line finished, if anything, in a notification: amounts
 * only, never why one failed (it may name a hub or a transaction); a coin
 * moving in shows as its deposit.
 */
internal fun news(activity: Activity): String? =
    finishedWords(activity)?.let { if (activity.state == State.FAILED) "$it: open Licash for why" else it }

/**
 * What to tell, in sight, of a line that finished while the app was open
 * ([look]): said over the screen and felt, done or failed. Money in is
 * `received`, as money in from the mailbox is. A contract turned on is not:
 * the app says it itself, once, as its own arrival ([news] is for when it is
 * out of sight), so it is never said twice.
 */
internal fun settled(activity: Activity): Event? {
    val words = finishedWords(activity) ?: return null
    return when (activity.state) {
        State.PENDING -> null
        State.DONE -> if (activity.kind == Kind.CONTRACT) null else Event(
            words,
            received = activity.amountMsat.takeIf { activity.kind == Kind.INVOICE || activity.kind == Kind.MOVED },
            settled = true,
        )
        State.FAILED -> Event("$words: see History for why", settled = false)
    }
}

/** A line finished, in words, `failed` said of one that did: none for those not told of. */
private fun finishedWords(activity: Activity): String? {
    val amount = msat(activity.amountMsat)
    return when (activity.state) {
        State.PENDING -> null
        State.DONE -> when (activity.kind) {
            Kind.SENT -> "Sent $amount"
            Kind.LIGHTNING -> "Paid $amount over Lightning"
            Kind.PAYOUT, Kind.SENT_ONCHAIN -> "Sent $amount onchain"
            Kind.SWAP -> "Moved $amount between hubs"
            Kind.MOVED -> "$amount added to your balance"
            Kind.INVOICE -> "Received $amount over Lightning"
            Kind.CONTRACT -> "Contract ready"
            Kind.DUST_DONATION -> "Donated $amount"
            Kind.RECEIVED, Kind.FUNDED, Kind.ONCHAIN, Kind.REFRESHED, Kind.HUB_BACKUP, Kind.CLOSED, Kind.BEARER, Kind.SENT_TO_SELF -> null
        }
        State.FAILED -> when (activity.kind) {
            Kind.SENT -> "Sending $amount"
            Kind.LIGHTNING -> "Paying $amount over Lightning"
            Kind.PAYOUT, Kind.SENT_ONCHAIN -> "Sending $amount onchain"
            Kind.SWAP -> "Moving $amount between hubs"
            Kind.MOVED -> "Adding $amount to your balance"
            Kind.INVOICE -> "Receiving $amount over Lightning"
            Kind.CONTRACT -> "Opening a contract"
            Kind.DUST_DONATION -> "Donating $amount"
            Kind.RECEIVED, Kind.FUNDED, Kind.ONCHAIN, Kind.REFRESHED, Kind.HUB_BACKUP, Kind.CLOSED, Kind.BEARER, Kind.SENT_TO_SELF -> null
        }?.let { "$it failed" }
    }
}

/** Blocks before a payout's deadline to warn at: about two hours. */
internal const val WARN_BLOCKS = 12u

/**
 * The payouts whose provider sent its coin, not claimed yet within
 * [WARN_BLOCKS] of the block to claim it by: that block, by [key]. Past it,
 * the provider may take its coin back and the payout fails.
 */
internal fun nearing(ui: Ui): Map<String, UInt> = buildMap {
    for (activity in ui.history) {
        if (activity.kind != Kind.PAYOUT || activity.state != State.PENDING) continue
        val steps = (ui.under[activity.key] as? Details.Payout)?.progress ?: continue
        val by = steps.claimBy ?: continue
        val tip = maxOf(steps.tip, ui.chain.height.coerceAtLeast(0).toUInt())
        if (steps.coin != null && steps.claim == null && tip + WARN_BLOCKS >= by) put(activity.key, by)
    }
}
