package org.licash.wallet.ui

import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.util.Locale
import org.licash.core.Activity
import org.licash.core.Balance
import org.licash.core.Contract
import org.licash.core.ContractState
import org.licash.core.Fees
import org.licash.core.FeesRaised
import org.licash.core.Hub
import org.licash.core.Kind
import org.licash.core.OpeningStep
import org.licash.core.Rate
import org.licash.core.Recovery
import org.licash.core.RecoveryStage
import org.licash.core.RecoveryStep
import org.licash.core.RecoveryStepKind
import org.licash.core.StepMark
import org.licash.core.State
import org.licash.core.Transfer
import org.licash.wallet.MSAT_PER_SAT
import org.licash.wallet.credit
import org.licash.wallet.digits
import org.licash.wallet.host
import org.licash.wallet.msat
import org.licash.wallet.percent
import org.licash.wallet.sat
import org.licash.wallet.satToMsat
import org.licash.wallet.total
import kotlin.math.roundToLong

/*
 * The app's words, where a screen does not own them: what is said the same
 * way wherever it shows. Protected, of what the wallet holds, is what is
 * its own whatever a hub does: on Bitcoin, or covered by a hub's
 * collateral. The rest is not protected: owed by a hub, on its word alone.
 * Pure, to be tested without a screen.
 */

/**
 * The least a payout output pays, in sat: Rust's `MIN_REST`
 * (crates/licash-api). What is not protected under it could not be claimed
 * in a dispute, so beside what is protected it is not said unprotected.
 */
const val LEAST_PAYOUT = 512uL

/** How much of what the wallet holds is protected: all, some or none of it. */
enum class Shield { ALL, SOME, NONE }

/**
 * Of what is protected, what is `bitcoin` held, what `contracts` cover and
 * what is `reserved` in them, and what is `opening`, on its way into a
 * contract: in msat.
 */
data class SafeSplit(val bitcoin: ULong, val contracts: ULong, val reserved: ULong = 0uL, val opening: ULong = 0uL)

/**
 * `share`'s protected part split into its reserves in contracts, what is on
 * Bitcoin, `onBitcoin` at most, what is being opened, `opening` at most (of
 * the rest), and what contracts cover.
 */
fun safeSplit(share: Protection, onBitcoin: ULong, opening: ULong = 0uL): SafeSplit {
    val own = share.protected - share.reserved
    val bitcoin = minOf(own, onBitcoin)
    val coming = minOf(own - bitcoin, opening)
    return SafeSplit(bitcoin, own - bitcoin - coming, share.reserved, coming)
}

/**
 * The bitcoin on its way, apart from what is onchain: what a contract being
 * opened takes (`opening`, `Ui.opening` or a contract being set up) or what
 * is being added to the balance, said as it is, in sat. None if none is.
 */
fun onTheWay(balance: Balance, opening: Boolean): Pair<String, ULong>? {
    val amount = balance.moving + balance.opening
    if (amount == 0uL) return null
    return (if (opening) OPENING_ROW else "Being added") to amount
}

/**
 * The rows of the Onchain page that explain its total: each as its label, its
 * sat and its tag for the tests, the ones holding nothing left out. `coming`
 * is what is on its way in, in sat.
 */
fun onchainRows(balance: Balance, coming: ULong): List<Triple<String, ULong, String>> = listOf(
    Triple("In your wallet", balance.onchain, "kept"),
    Triple("Of it, going into your contract", balance.openingCoins, "into-contract"),
    Triple("Of it, kept for fees", balance.fees, "fees"),
    Triple("Being added", balance.moving, "moving"),
    Triple("Change coming back", balance.opening, "change"),
    Triple("Arriving", coming, "coming"),
).filter { it.second > 0uL }

/** What the money paying a contract being opened is called, apart from what is onchain. */
const val OPENING_ROW = "Opening"

/** Whether a contract is being set up, as `ui` says it: asked for, or opening or confirming. */
fun settingUpContract(opening: Boolean, contracts: List<Contract>): Boolean =
    opening || contracts.any { it.state == ContractState.Opening || it.state == ContractState.Confirming }

/**
 * What the wallet holds, as `protected` and `open`, the rest: in msat. Of
 * `protected`, `reserved` is its reserves in contracts: its own, on
 * Bitcoin, but not to spend until each ends.
 */
data class Protection(
    val protected: ULong,
    val open: ULong,
    val reserved: ULong = 0uL,
    /**
     * Bitcoin onchain is all the wallet holds: nothing is in Licash yet, so
     * nothing is protected by a contract nor on a hub's credit. Home says
     * it held onchain rather than protected.
     */
    val onchainOnly: Boolean = false,
) {
    val total: ULong get() = protected + open

    /**
     * What is not protected, as said: [open], unless something is protected
     * and it is under [LEAST_PAYOUT], which a claim on Bitcoin could not pay
     * out: then none, as [hubCover] counts too. With nothing protected, any
     * amount is said not protected.
     */
    val exposed: ULong get() = if (protected > 0uL && open < LEAST_PAYOUT * MSAT_PER_SAT) 0uL else open

    /** Of what is protected, the share not reserved, for a gauge: 0 to 1. */
    val ownShare: Float get() = if (protected == 0uL) 0f else (protected - reserved).toFloat() / protected.toFloat()

    /** None while nothing is held: nothing to say of it. */
    val shield: Shield?
        get() = when {
            total == 0uL -> null
            exposed == 0uL -> Shield.ALL
            protected == 0uL -> Shield.NONE
            else -> Shield.SOME
        }

    /**
     * [protected] as a share of it and [exposed], in whole percent: never
     * 0 with some protected, nor 100 with some not.
     */
    val percent: Int
        get() {
            val counted = protected + exposed
            if (counted == 0uL) return 0
            val rounded = ((protected.toDouble() * 100 / counted.toDouble()) + 0.5).toInt()
            return when {
                protected > 0uL && rounded == 0 -> 1
                exposed > 0uL && rounded == 100 -> 99
                else -> rounded
            }
        }

    /** In a word or two, as Home says it. */
    val label: String?
        get() = when (shield) {
            null -> if (onchainOnly) HELD_ONCHAIN else null
            Shield.ALL -> if (onchainOnly) HELD_ONCHAIN else PROTECTED
            Shield.NONE -> NOT_PROTECTED
            Shield.SOME -> "$percent% protected"
        }
}

/** Whom a line of the history was paid to (one made) or by: its contact, if known. */
fun counterpart(kind: Kind, contact: String?): String? = contact?.let { if (kind == Kind.SENT) "To $it" else "From $it" }

/** Whom a dust donation went to: `To hub.example`, from the URL its line holds. */
fun donatedTo(activity: Activity): String? =
    activity.detail.takeIf { activity.kind == Kind.DUST_DONATION && it.isNotBlank() }?.let { "To ${name(it)}" }

/** How much of `balance` is protected, its reserves in contracts with it. */
fun protection(balance: Balance): Protection =
    Protection(
        balance.total - balance.credit,
        balance.credit,
        satToMsat(balance.reserved),
        onchainOnly = balance.onchain > 0uL && balance.notesMsat + balance.notesPendingMsat == 0uL &&
            balance.coveredMsat == 0uL && balance.opening == 0uL && balance.reserved == 0uL,
    )

/** Whether any contract still protecting or opening holds no reserve of hers: not one whose reserve is unknown. */
fun anyNoReserve(contracts: List<Contract>): Boolean = contracts.any {
    it.reserve == 0uL && (it.state == ContractState.Opening || it.state == ContractState.Confirming || it.state == ContractState.Protecting)
}

/** What a reserve held in a contract is called where what joins the balance is said. */
const val IN_RESERVE = "in reserve"

/**
 * How much of what is available in Licash, its notes, contracts cover, in
 * msat: pending notes, bitcoin onchain and reserves are not part of it.
 * What is not covered stays [Protection.open], and what is under
 * [LEAST_PAYOUT] of it beside a cover is never counted as covered. Only
 * bitcoin onchain and nothing in Licash is [Protection.onchainOnly].
 */
fun licashProtection(balance: Balance): Protection {
    val covered = minOf(balance.coveredMsat, balance.notesMsat)
    return Protection(covered, balance.notesMsat - covered, onchainOnly = protection(balance).onchainOnly)
}

/**
 * The protection Home says beside what is available in Licash
 * ([licashProtection]): none while one is being set up (`opening`), which
 * Home says instead, so it never says both.
 */
fun homeProtection(balance: Balance, opening: Boolean): Protection? = if (opening) null else licashProtection(balance)

const val PROTECTED = "Protected"
const val PROTECTED_BY_CONTRACTS = "Protected by contracts"
const val NOT_PROTECTED = "Not protected"

/** What Home says of a wallet holding bitcoin onchain and nothing in Licash: not protected, not in Licash yet. */
const val HELD_ONCHAIN = "Held onchain"

/** What each means, where asked. */
const val PROTECTED_MEANS =
    "Your Licash balance that you can recover onchain from a live contract, should its hub fail you. Recovering costs Bitcoin fees and needs the app opened before the contract's deadline."
const val NOT_PROTECTED_MEANS =
    "Held on credit: a hub owes it to you, on its word alone. Protect it with a contract, paid with a coin " +
        "you hold onchain, or cash it out onchain."

/** What bitcoin held is, beside what is protected: safe already, needing no contract. */
const val SAFE_ONCHAIN_MEANS =
    "Bitcoin you hold yourself: safe whatever a hub does. Paying for a contract with a coin of it protects " +
        "your balance at that hub, and adds the rest of the coin to it."

/**
 * What paying through a swap provider risks, said before paying: should it
 * decline or fail the payment, the sats wait `blocks` for their lock to
 * expire.
 */
fun refundWait(blocks: UInt, blockSecs: UInt = BITCOIN_BLOCK_SECONDS): String =
    "If the provider declines or fails the payment, your sats come back by themselves, in about ${span(blocks.toLong(), blockSecs)}."

/**
 * Where a payment through a swap provider that it declined or failed
 * stands: its sats back once its lock expires, `blocks` from now if known.
 */
fun notPaid(blocks: UInt?, blockSecs: UInt = BITCOIN_BLOCK_SECONDS): String = when {
    blocks == null || blocks == 0u -> "Not paid. Your money comes back by itself."
    else -> "Not paid. Your money comes back by itself in about ${span(blocks.toLong(), blockSecs)}."
}

/** Seconds a block takes on Bitcoin's networks, 10 minutes: Mutinynet's take 30. */
const val BITCOIN_BLOCK_SECONDS = 600u

/**
 * How long `blocks` take, `blockSecs` each (those of the wallet's network),
 * as a clock would say it: `6 days`. Never a block height: what a block is,
 * nobody needs to know.
 */
fun span(blocks: Long, blockSecs: UInt = BITCOIN_BLOCK_SECONDS): String {
    val seconds = blocks * blockSecs.toLong()
    val minutes = (seconds + 30) / 60
    val hours = (seconds + 1800) / 3600
    val days = (seconds + 43200) / 86400
    return when {
        blocks <= 0 -> "now"
        seconds < 60 -> "$seconds sec"
        seconds < 3600 -> "$minutes min"
        hours < 48 -> if (hours == 1L) "1 hour" else "$hours hours"
        else -> "$days days"
    }
}

/** The minutes `blocks` take, `blockSecs` each, rounded and at least one. */
fun minutes(blocks: Long, blockSecs: UInt = BITCOIN_BLOCK_SECONDS): Long =
    maxOf(1L, (blocks * blockSecs.toLong() + 30) / 60)

/**
 * A timelock's block `height`, for advanced mode: the block, then, from
 * the `tip` the light client reached (0 if not yet known: the block alone),
 * `blockSecs` a block, about when it comes and how long until then:
 * `Block 912,345 · about Dec 3, 14:20 · in 6 days`. Once reached,
 * `Block 912,345 · passed`. Blocks come when they come: about.
 */
fun atBlock(
    height: UInt,
    tip: Int,
    blockSecs: UInt,
    now: Long,
    zone: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
): String {
    val block = "Block ${digits(height.toULong())}"
    if (tip <= 0) return block
    val left = height.toLong() - tip
    if (left <= 0) return "$block · passed"
    val at = blockMoment(left, blockSecs, now, zone)
    val time = at.format(DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale))
    return "$block · about ${dateOf(at, now, zone, locale)}, $time · in ${span(left, blockSecs)}"
}

/**
 * The day a timelock's block `height` is expected, for everyone: `Dec 3`,
 * with its year once it is another, as [atBlock] says its date. Null while
 * the `tip` is unknown (0), or once the block is reached.
 */
fun blockDay(
    height: UInt,
    tip: Int,
    blockSecs: UInt,
    now: Long,
    zone: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
): String? {
    val left = height.toLong() - tip
    if (tip <= 0 || left <= 0) return null
    return dateOf(blockMoment(left, blockSecs, now, zone), now, zone, locale)
}

/** When a block `left` blocks away, `blockSecs` each, is expected. */
private fun blockMoment(left: Long, blockSecs: UInt, now: Long, zone: ZoneId) =
    Instant.ofEpochSecond(now + left * blockSecs.toLong()).atZone(zone)

/** `at` as a date: `Dec 3`, with its year once it is not `now`'s. */
private fun dateOf(at: ZonedDateTime, now: Long, zone: ZoneId, locale: Locale): String {
    val sameYear = at.year == Instant.ofEpochSecond(now).atZone(zone).year
    return at.format(DateTimeFormatter.ofPattern(if (sameYear) "MMM d" else "MMM d, yyyy", locale))
}

/**
 * When `seconds` since 1970 was, as short as `now` lets it be said: the
 * time today, `Yesterday`, `Nov 13`, and with its year once it is another.
 */
fun day(
    seconds: Long,
    now: Long,
    zone: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
): String {
    val at = Instant.ofEpochSecond(seconds).atZone(zone)
    val date = at.toLocalDate()
    val today = Instant.ofEpochSecond(now).atZone(zone).toLocalDate()
    val format = { pattern: String -> at.format(DateTimeFormatter.ofPattern(pattern, locale)) }
    return when {
        date == today -> at.format(
            DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale),
        )
        date == today.minusDays(1) -> "Yesterday"
        date.year == today.year -> format("MMM d")
        else -> format("MMM d, yyyy")
    }
}

/**
 * A hub's name, short, from its `url`: its host, with its port if it names
 * one; an onion service's by its first letters, the rest telling nobody
 * anything.
 */
fun name(url: String): String {
    val host = host(url)
    val onion = host.substringBefore(':').removeSuffix(".onion")
    return if (onion.length > 12 && host.substringBefore(':').endsWith(".onion")) {
        onion.take(8) + "….onion" + host.substring(host.substringBefore(':').length)
    } else {
        host
    }
}

/** A fee, as short as it can be said: `None`, `10 sat`, `0.5%`, `0.1 sat + 0.5%`. */
fun charge(rate: Rate): String = when {
    rate.baseMsat == 0uL && rate.ppm == 0uL -> "None"
    rate.ppm == 0uL -> msat(rate.baseMsat)
    rate.baseMsat == 0uL -> percent(rate.ppm)
    else -> "${msat(rate.baseMsat)} + ${percent(rate.ppm)}"
}

/**
 * What a hub charges a payment in Licash: its flat fee and, if it charges
 * for the notes a payment makes, that for each: `1 sat + 0.1 sat a note`.
 */
fun paying(hub: Hub): String = paying(Rate(hub.feeBaseMsat, 0uL), hub.feeOutputMsat)

/** [paying], of a `rate` and a fee of `outputMsat` thousandths of a sat for each note made. */
fun paying(rate: Rate, outputMsat: ULong): String {
    if (outputMsat == 0uL) return charge(rate)
    val each = msat(outputMsat)
    return if (rate.baseMsat == 0uL && rate.ppm == 0uL) "$each a note" else "${charge(rate)} + $each a note"
}

/** A fee a hub changed since it was agreed to: what it is on, what it is `now`, and what was `agreed`. */
data class Raise(val what: String, val now: String, val agreed: String)

/**
 * What a hub charging more than agreed changed, to approve: each of its
 * fees that differs, the others left unsaid. Approving takes none lower
 * than agreed.
 */
fun raises(raised: FeesRaised): List<Raise> {
    val (now, agreed) = raised.charged to raised.agreed
    fun said(fees: Fees) = paying(fees.spend, fees.outputMsat)
    return listOfNotNull(
        Raise("Paying", said(now), said(agreed)).takeIf { it.now != it.agreed },
        Raise("Holding a payment", charge(now.lock), charge(agreed.lock)).takeIf { now.lock != agreed.lock },
        Raise("Refunding one", charge(now.refund), charge(agreed.refund)).takeIf { now.refund != agreed.refund },
    )
}

/** Why a hub's fees are the owner's to approve, said wherever they are. */
const val RAISED_MEANS = "This hub raised its fees since your contract there opened. Nothing is paid there until you approve them."

/** A refresh moves no amount away: show only its fee, not `0 sat`. */
internal fun refreshCost(fee: ULong, state: State): String = when {
    state == State.FAILED -> "Not charged"
    fee == 0uL -> "Free"
    else -> "Fee ${msat(fee)}"
}

/**
 * The most a hub charges on paying, in msat: its flat fee, and its fee on
 * the two notes a payment makes, the payee's and the change.
 */
fun payingUpTo(hub: Hub): ULong {
    val made = if (hub.feeOutputMsat > ULong.MAX_VALUE / 2uL) ULong.MAX_VALUE else hub.feeOutputMsat * 2uL
    return if (ULong.MAX_VALUE - hub.feeBaseMsat < made) ULong.MAX_VALUE else hub.feeBaseMsat + made
}

/** What protection under the mock authority is worth, said wherever one shows. */
const val MOCK = "Test only: protects nothing"

/**
 * A protection as a row says it: where it `stands`, in a word; whether it
 * is `on`, protecting now, `runs`, protecting or about to, or `failed`;
 * whether the hub's bitcoin is `held` behind it; one line of `left`: while it
 * protects, how long it has and the day to renew it by, once ending, the day
 * its reserve comes back; and in how long it `ends`, the hub's bitcoin back
 * to it, while the chain's height is known.
 */
data class Cover(
    val stands: String,
    val on: Boolean,
    val runs: Boolean,
    val failed: Boolean,
    val held: Boolean,
    val left: String?,
    val ends: String?,
)

/** `contract`, in words, at the chain's `height`: 0 while unknown. */
fun cover(
    contract: Contract,
    height: Int,
    blockSecs: UInt = BITCOIN_BLOCK_SECONDS,
    now: Long = System.currentTimeMillis() / 1000,
    zone: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
): Cover {
    val state = contract.state
    val on = state == ContractState.Protecting
    val runs = on || state == ContractState.Opening || state == ContractState.Confirming
    val held = on || state == ContractState.Confirming || state == ContractState.Ending
    val known = height > 0
    return Cover(
        stands = when (state) {
            ContractState.Opening -> "Setting up"
            ContractState.Confirming -> "Confirming"
            // Keep the live status distinct from regtest's mock protection.
            ContractState.Protecting -> if (contract.mock) "Protecting" else "Live"
            ContractState.Ending -> "Ending"
            ContractState.Closed -> "Ended"
            is ContractState.Failed -> "Failed"
        },
        on = on,
        runs = runs,
        failed = state is ContractState.Failed,
        held = held,
        left = when {
            !known -> null
            on -> {
                val by = contract.renewal()
                val day = blockDay(by, height, blockSecs, now, zone, locale)
                if (day == null) "Renew now" else "${span(by.toLong() - height, blockSecs)} left · renew by $day"
            }
            state == ContractState.Ending ->
                blockDay(contract.closesAt, height, blockSecs, now, zone, locale)?.let { "Reserve back around $it" }
            else -> null
        },
        ends = if ((runs || held) && known) span(contract.closesAt.toLong() - height, blockSecs) else null,
    )
}

/**
 * What an ending contract says in place of a close: neither a close with
 * the hub nor a forced close is left once its protection ended, so what is
 * `held` (sat) at its hub is told to be cashed out, and else that its
 * reserve comes back by itself.
 */
fun endedSays(held: ULong): String =
    if (held > 0uL) {
        "Its protection has ended, so it can't be closed early. What you hold at this hub is not protected: cash out to keep it safe."
    } else {
        "Its protection has ended. Your reserve comes back by itself."
    }

/**
 * A protection forced closed, or closed with its hub and awaiting the
 * fold that pays it, as its row says it: where it `stands`, in a
 * word, and what it waits for (`says`), at the chain's `height`, 0 while
 * unknown; whether it may still be given up, and whether it failed.
 */
data class Forcing(val stands: String, val says: String?, val revocable: Boolean, val failed: Boolean)

/** `recovery`, in words, at the chain's `height`. */
fun forcing(recovery: Recovery, height: Int, blockSecs: UInt = BITCOIN_BLOCK_SECONDS): Forcing {
    val wait = recovery.nextAt?.takeIf { height > 0 }?.let { span(it.toLong() - height, blockSecs) }
    val revocable = recovery.stage == RecoveryStage.CLAIMED && !recovery.irrevocable
    val (stands, says) = when (recovery.stage) {
        RecoveryStage.FOLDING -> "Closing with the hub" to if (recovery.reserve == 0uL) {
            "Waiting for the hub. If it is late, it needs coins of yours onchain to go on"
        } else {
            "Waiting for the hub. Back onchain once it confirms"
        }
        RecoveryStage.CLAIMED -> "Forcing closed" to wait?.let { "Final in $it: it can be given up until then" }
        RecoveryStage.REQUESTING -> "Requesting" to "Asking onchain for what the hub holds"
        RecoveryStage.REQUESTED -> "Requested" to (wait?.let { "The hub has $it to answer" } ?: "The hub may answer")
        RecoveryStage.TIMING_OUT -> "Paying back" to (wait?.let { "Back onchain in $it" } ?: "The hub did not answer")
        RecoveryStage.SWEEPING -> "Sweeping" to "To your onchain address, once in a block"
        RecoveryStage.DONE -> "Recovered" to "${sat(recovery.received ?: recovery.claimed)} back onchain"
        RecoveryStage.ANSWERED -> "Answered" to answered(recovery, height, blockSecs)
        RecoveryStage.LOST -> "Lost" to "Its bitcoin went elsewhere"
        RecoveryStage.ASSERTED -> "Hub proved" to (wait?.let { "${owed(recovery)}: paid in $it" } ?: "Being paid")
        RecoveryStage.CHALLENGING -> "Challenging" to "The hub's proof does not check: challenging it onchain"
        RecoveryStage.CHALLENGED -> "Challenged" to (wait?.let { "The hub has $it to answer the challenge" } ?: "Being paid")
        RecoveryStage.PAID -> "Paying back" to (wait?.let { "Back onchain in $it" } ?: "Paid onchain")
    }
    val failed = recovery.stage == RecoveryStage.LOST
    return Forcing(stands, says, revocable, failed)
}

/** The title of each step of a forced close's timeline: the web UI says the same words. The hub's fold reads `Closing` until `done`. */
fun stepTitle(kind: RecoveryStepKind, done: Boolean = true): String = when (kind) {
    RecoveryStepKind.CLAIMED -> "Claimed"
    RecoveryStepKind.REQUEST -> "Request"
    RecoveryStepKind.PUBLICATION -> "Claim filed"
    RecoveryStepKind.ANSWER_WINDOW -> "Hub's time to answer"
    RecoveryStepKind.ANSWER -> "Hub's answer"
    RecoveryStepKind.CONTEST -> "Your contest"
    RecoveryStepKind.PROOF -> "Hub's proof"
    RecoveryStepKind.BAD_PROOF -> "Hub's proof does not check"
    RecoveryStepKind.CHALLENGE -> "Your challenge"
    RecoveryStepKind.PAYBACK -> "Payback"
    RecoveryStepKind.PAYOUT -> "Payout"
    RecoveryStepKind.SWEEP -> "Back onchain"
    RecoveryStepKind.FOLD -> if (done) "Closed with the hub" else "Closing with the hub"
    RecoveryStepKind.LOST -> "Lost"
}

/** The mark a step is drawn with: the core's, but a bitcoin lost is a failure. */
fun stepMark(step: RecoveryStep): Mark =
    if (step.kind == RecoveryStepKind.LOST) {
        Mark.FAILED
    } else {
        when (step.mark) {
            StepMark.DONE -> Mark.DONE
            StepMark.NOW -> Mark.NOW
            StepMark.NEXT -> Mark.NEXT
        }
    }

/**
 * What a step says under its title, its parts joined by ` · `: its amount,
 * `Checks` for a proof done that the recovery `proved`, what a loss means,
 * the block it is in once done, or the block it is expected by (or must be
 * by) while not, as [atBlock] says it at the chain's `height`. Null when
 * it says nothing more.
 */
fun stepDetail(
    step: RecoveryStep,
    proved: Boolean,
    height: Int,
    blockSecs: UInt,
    now: Long,
    zone: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
): String? {
    val parts = mutableListOf<String>()
    step.amount?.let {
        parts += when (step.kind) {
            RecoveryStepKind.CLAIMED -> "${sat(it)} out of your balance"
            RecoveryStepKind.ANSWER -> "Says ${sat(it)} is owed"
            else -> sat(it)
        }
    }
    if (step.kind == RecoveryStepKind.PROOF && step.mark == StepMark.DONE && proved) parts += "Checks"
    if (step.kind == RecoveryStepKind.LOST) parts += "Its bitcoin went elsewhere"
    val at = step.height
    val by = step.by
    if (step.mark == StepMark.DONE) {
        if (at != null) parts += "In block ${digits(at.toULong())}"
    } else if (by != null) {
        parts += atBlock(by, height, blockSecs, now, zone, locale)
    }
    return parts.joinToString(" · ").ifEmpty { null }
}

/** What the hub says the claim is owed, in words. */
private fun owed(recovery: Recovery): String =
    recovery.corrected?.let { "The hub says ${sat(it)} is owed" } ?: "The hub answered"

/** A forced close the hub answered: its proof awaited, by its deadline. */
private fun answered(recovery: Recovery, height: Int, blockSecs: UInt): String {
    val deadline = recovery.deadline ?: return owed(recovery)
    val left = span(deadline.toLong() - height, blockSecs).takeIf { height > 0 }
    return left?.let { "${owed(recovery)}: it must prove so within $it, or you are paid your claim" }
        ?: "${owed(recovery)}: it must prove so, or you are paid your claim"
}

/** The steps of setting a protection up, the last its payment confirming. */
const val SETUP_STEPS = 7f

/** What setting a protection up waits on, in a word or two. */
fun setupSays(step: OpeningStep): String = when (step) {
    OpeningStep.Terms -> "Asking the hub"
    is OpeningStep.Preparing -> preparingSays(step)
    OpeningStep.Choosing -> "The hub is choosing"
    OpeningStep.Uploading -> "Sending to the hub"
    OpeningStep.Signatures -> "Waiting for the hub"
    OpeningStep.Signing -> "Signing"
    is OpeningStep.Confirming -> if (step.confirmations == 0u) "Waiting for Bitcoin" else "Confirming"
}

/** Which of the [SETUP_STEPS] `step` is, from 1. */
fun stepNumber(step: OpeningStep): Int = when (step) {
    OpeningStep.Terms -> 1
    is OpeningStep.Preparing -> 2
    OpeningStep.Choosing -> 3
    OpeningStep.Uploading -> 4
    OpeningStep.Signatures -> 5
    OpeningStep.Signing -> 6
    is OpeningStep.Confirming -> 7
}

/**
 * Whether `t` knows how much it sends in all: the hub said, not the core's
 * guess, which is no knowledge: no size is told from it.
 */
fun sized(t: Transfer): Boolean = t.expectedKnown

/**
 * What preparing a contract says: how many parts are done when they are
 * counted (never on this phone: the core garbles in one go), else just
 * that it is being prepared: the time left is said once, apart.
 */
fun preparingSays(step: OpeningStep.Preparing): String = when {
    step.total == 0u -> "Preparing the contract"
    step.done < step.total -> "Preparing the contract: ${step.done} of ${step.total} parts"
    else -> "Preparing the contract: finishing"
}

/** `seconds` as a clock ticks them: `45 s`, `2 min 05 s`. */
fun ticking(seconds: ULong): String {
    val (m, s) = seconds.toLong() / 60 to seconds.toLong() % 60
    return if (m == 0L) "$s s" else "$m min ${s.toString().padStart(2, '0')} s"
}

/**
 * About how long setting a protection up takes still, from the core's
 * estimate in `seconds`: `About 15 min left`, never 0 while it goes on.
 */
fun timeLeft(seconds: ULong): String {
    val left = seconds.toLong()
    return when {
        left < 60 -> "Less than a minute left"
        left < 90 * 60 -> "About ${(left + 30) / 60} min left"
        else -> "About ${(left + 1800) / 3600} hours left"
    }
}

/** Said of a funding that waits on Bitcoin's next block longer than a block takes, in place of a figure. */
const val WAITING_FOR_BITCOIN = "Waiting for Bitcoin, any minute"

/** What is said of how long `c`, being set up, takes still: [timeLeft] of the core's estimate, or [WAITING_FOR_BITCOIN] once overdue. */
fun timeLeft(c: Contract): String = if (c.overdue) WAITING_FOR_BITCOIN else timeLeft(c.secondsLeft)

/** How far `c`, being set up, is, from 0 to 1: the core's, by the same estimate as its time left. */
fun openingBar(c: Contract): Float = (c.progress.toFloat() / 1000f).coerceIn(0f, 1f)

/**
 * What setting a protection up sent and got so far and its speed: `12 MB of
 * about 100 MB · 1.5 MB/s`, for advanced mode and details. Its speed once a
 * second has passed; not while the wallet works out a step itself (`busy`),
 * which its seconds count too: what little went then said nothing of the
 * network.
 */
fun transferred(t: Transfer, busy: Boolean = false): String {
    val parts = mutableListOf(if (sized(t)) "${megabytes(t.bytes)} of about ${megabytes(t.expected)}" else "${megabytes(t.bytes)} sent")
    if (!busy && t.seconds > 0uL && t.bytes > 0uL) {
        val rate = t.bytes / t.seconds
        // Under 0.1 MB/s, as over Tor at times, in kB/s: not 0.0 MB/s.
        parts += if (rate < 100_000uL) "${rate / 1000uL} kB/s" else "${megabytes(rate)}/s"
    }
    return parts.joinToString(" · ")
}

/** `bytes` in megabytes, to a tenth below 10: `0.4 MB`, `12 MB`. */
private fun megabytes(bytes: ULong): String {
    val mb = bytes.toDouble() / 1_000_000
    return if (mb < 10) String.format(Locale.US, "%.1f MB", mb) else "${mb.roundToLong()} MB"
}

/**
 * Whether `contract` shows outside advanced mode at `now`, in seconds
 * since 1970: not once ended, nor failed over a day ago.
 */
fun shown(contract: Contract, now: Long): Boolean = when (contract.state) {
    ContractState.Closed -> false
    is ContractState.Failed -> now - contract.createdAt < 86_400
    else -> true
}

/**
 * What a swap provider's fee rising since its quote means:
 * nothing was paid, and it is the owner's to accept at the new price.
 */
fun feeRose(agreed: ULong, asked: ULong): String =
    "The fee went up from ${msat(agreed)} to ${msat(asked)} since it was quoted. Nothing was paid: " +
        "see the new price to accept it."

/** `amount` sat in bitcoin, as a payment link says it: `0.00033000`. */
fun btc(amount: ULong): String =
    "%d.%08d".format(Locale.US, (amount / 100_000_000uL).toLong(), (amount % 100_000_000uL).toLong())

/** What a payment that finds too little to pay with is told to do about it. */
enum class Lack {
    /** Protect what is on Bitcoin: a contract is offered for it. */
    OFFER,

    /** Open what is on Bitcoin, held or on its way: it is not in the balance yet. */
    BITCOIN,

    /** Nothing is held at all: receive first. */
    NOTHING,

    /** Not to be told apart: the reason says it. */
    OTHER,
}

/**
 * Where a payment that failed sends its payer. A contract offered comes
 * first, as it always has, for `insufficient` or an empty balance, whatever
 * else went wrong. Then a balance too small (`insufficient`) with `bitcoin`
 * held or coming, notes held or not: adding it mends that. Otherwise only
 * `noHub` (no hub the code names holds the amount) with no notes at all is
 * told to look at bitcoin, or to receive: any other failure is said as it
 * is, and so is `noHub` with notes held elsewhere, which more bitcoin does
 * not mend.
 */
fun lack(insufficient: Boolean, noHub: Boolean, notes: ULong, bitcoin: ULong, offered: Boolean): Lack = when {
    offered && (insufficient || notes == 0uL) -> Lack.OFFER
    insufficient && bitcoin > 0uL -> Lack.BITCOIN
    notes != 0uL || !(insufficient || noHub) -> Lack.OTHER
    bitcoin > 0uL -> Lack.BITCOIN
    else -> Lack.NOTHING
}

/**
 * Said after a payment found too little (`insufficient`) while `reserved`
 * sat of the balance are reserves in contracts: counted, not to spend. None
 * otherwise.
 */
fun heldBack(insufficient: Boolean, reserved: ULong): String? =
    if (insufficient && reserved > 0uL) {
        "Your balance counts ${sat(reserved)} $IN_RESERVE, which can't be spent until its contract ends."
    } else {
        null
    }

/**
 * Whether bitcoin held can be added to the balance now: a coin on Bitcoin,
 * none being added already, and none paying for a protection being set up
 * (`opening`). Otherwise it is on its way, and only waited for.
 */
fun addable(balance: Balance, opening: Boolean): Boolean =
    balance.onchain > 0uL && balance.moving == 0uL && !opening

/**
 * What is on Bitcoin, paid to the wallet and not its own to keep, that is
 * not in the balance and that nothing is being done about: none offered
 * to protect it, no protection being set up, none of it being added. The
 * wallet's own change and payouts (`kept`) wait on purpose and are not
 * counted. Null if there is none, and while the wallet has not yet looked
 * for an offer for this coin (`looked`): a card saying none is offered would
 * be taken back as the offer arrives.
 */
fun waiting(balance: Balance, offered: Boolean, opening: Boolean, looked: Boolean = true): ULong? {
    if (offered || opening || !looked || balance.moving > 0uL) return null
    return coinWaiting(balance)
}

/** What is on Bitcoin, paid to the wallet, beyond what it keeps on purpose: none if nothing. */
fun coinWaiting(balance: Balance): ULong? =
    if (balance.onchain > balance.kept) balance.onchain - balance.kept else null
