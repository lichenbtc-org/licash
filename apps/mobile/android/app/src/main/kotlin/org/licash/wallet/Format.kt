package org.licash.wallet

import java.text.DateFormat
import java.util.Date
import java.util.Locale
import org.licash.core.Activity
import org.licash.core.Balance
import org.licash.core.ChainException
import org.licash.core.LicashException
import org.licash.core.PayoutRange

/** `12,345 sat`, commas between thousands: an amount in whole sat, as on Bitcoin. */
fun sat(amount: ULong): String = "${digits(amount)} sat"

/** `12,345`. */
fun digits(amount: ULong): String = String.format(Locale.US, "%,d", amount.toLong())

/** Millisatoshis in a satoshi. */
const val MSAT_PER_SAT = 1_000uL

/** `12,345.5 sat`: an amount in msat, as notes count, in sat with up to three decimals. */
fun msat(amount: ULong): String = "${msatDigits(amount)} sat"

/** `12,345.5`: [amount] msat in sat, its thousandths as decimals, trailing zeros dropped. */
fun msatDigits(amount: ULong): String {
    val whole = digits(amount / MSAT_PER_SAT)
    val rest = amount % MSAT_PER_SAT
    if (rest == 0uL) return whole
    return whole + "." + rest.toString().padStart(3, '0').trimEnd('0')
}

/**
 * [amounts] in msat, said to be compared (the parts of a fee, the rows of a
 * card): `12.500 sat`, all with three decimals when any has a fraction, so
 * their lengths compare; as [msat] when none has. A lone amount is [msat].
 */
fun msatGroup(amounts: List<ULong>): List<String> {
    if (amounts.all { it % MSAT_PER_SAT == 0uL }) return amounts.map(::msat)
    return amounts.map { "${digits(it / MSAT_PER_SAT)}.${(it % MSAT_PER_SAT).toString().padStart(3, '0')} sat" }
}

/**
 * What a line received added to the balance, in msat: its amount less its
 * fee, as a bearer note is taken (the amount is the note's, the fee what
 * taking it cost).
 */
val Activity.gained: ULong
    get() = amountMsat - minOf(amountMsat, feeMsat)

/** `, fee 2 sat` after what a line says of its amount, if it had a fee: nothing if not. */
fun feeAfter(fee: ULong): String = if (fee == 0uL) "" else ", fee ${msat(fee)}"

/** `sat` on Bitcoin in msat, saturating, to add to or show beside notes. */
fun satToMsat(sat: ULong): ULong = if (sat > ULong.MAX_VALUE / MSAT_PER_SAT) ULong.MAX_VALUE else sat * MSAT_PER_SAT

/**
 * `12.5` or `12,345` typed as sat, in msat: at most three decimals, else
 * null, as is anything but an amount.
 */
fun msatOf(typed: String): ULong? {
    val text = typed.trim().replace(",", "")
    val whole = text.substringBefore('.')
    val decimals = if ('.' in text) text.substringAfter('.') else ""
    if (whole.isEmpty() && decimals.isEmpty()) return null
    if (decimals.length > 3 || !(whole + decimals).all(Char::isDigit)) return null
    val sat = if (whole.isEmpty()) 0uL else whole.toULongOrNull() ?: return null
    if (sat > ULong.MAX_VALUE / MSAT_PER_SAT) return null
    return sat * MSAT_PER_SAT + (decimals.padEnd(3, '0').toULongOrNull() ?: 0uL)
}

/**
 * All the wallet holds, in msat: in notes, on Bitcoin, and its reserves in
 * contracts, which are its own though not to spend until each ends.
 */
val Balance.total: ULong
    get() = notesMsat + notesPendingMsat + satToMsat(onchain + moving + opening + reserved)

/**
 * Of [total], what hubs owe on trust alone, in msat: the notes no contract
 * covers. The rest, on Bitcoin or covered by a contract, is the wallet's
 * own.
 */
val Balance.credit: ULong
    get() {
        val held = notesMsat + notesPendingMsat
        return if (held > coveredMsat) held - coveredMsat else 0uL
    }

/**
 * [credit] as a share of [total], in whole percent: 0 if nothing is held.
 * Never 0 with some on credit, nor 100 with some protected.
 */
val Balance.creditPercent: Int
    get() {
        if (total == 0uL) return 0
        val rounded = ((credit.toDouble() * 100 / total.toDouble()) + 0.5).toInt()
        return when {
            credit > 0uL && rounded == 0 -> 1
            credit < total && rounded == 100 -> 99
            else -> rounded
        }
    }

/**
 * What [fee] is of [of], to two significant digits: `0.24%`, `1.2%`, `5%`,
 * `12%`, and as [percent] says a rate below 0.01%: `3 ppm`, `<1 ppm`. Null
 * for no fee, or a fee of nothing.
 */
fun share(fee: ULong, of: ULong): String? {
    if (fee == 0uL || of == 0uL) return null
    val at = { scale: Long -> Math.round(fee.toDouble() * scale / of.toDouble()) }
    val millionths = at(1_000_000)
    if (millionths < PPM_PERCENT) return if (millionths == 0L) "<1 ppm" else "$millionths ppm"
    val hundredths = at(10_000)
    if (hundredths < 100) return String.format(Locale.US, "0.%02d%%", hundredths)
    val tenths = at(1_000)
    return when {
        tenths < 100 && tenths % 10 != 0L -> "${tenths / 10}.${tenths % 10}%"
        tenths < 100 -> "${tenths / 10}%"
        // From 10% whole numbers; 100% only for all of it, as 99.7% is not.
        else -> at(100).let { if (it >= 100 && fee < of) "99%" else "${digits(it.toULong())}%" }
    }
}

/** A fee and what it is of [of], both in sat: `12 sat · 0.24%`. */
fun feeOf(fee: ULong, of: ULong): String = sat(fee) + (share(fee, of)?.let { " · $it" } ?: "")

/** A fee and what it is of [of], both in msat: `12.5 sat · 0.24%`. */
fun msatFeeOf(fee: ULong, of: ULong): String = msat(fee) + (share(fee, of)?.let { " · $it" } ?: "")

/** The ppm from which a rate reads as a percent (0.01%); below, as ppm. */
private const val PPM_PERCENT = 100L

/**
 * `ppm` millionths as a rate, the one way every screen says one: a percent
 * to two significant digits (`0.5%`, `1.2%`), and ppm where a percent
 * cannot be read, below 0.01% (`3 ppm`).
 */
fun percent(ppm: ULong): String {
    if (ppm in 1uL until PPM_PERCENT.toULong()) return "$ppm ppm"
    val rounded = java.math.BigDecimal(ppm.toString()).movePointLeft(4).round(java.math.MathContext(2))
    return (if (rounded.signum() == 0) "0" else rounded.stripTrailingZeros().toPlainString()) + "%"
}

/** What taking, or taking back, a bearer note says when somebody took it first. */
const val BEARER_CLAIMED = "Someone already took this bearer note."

/** What choosing a bridge says when none is open to keep: one is added by its address. */
const val NO_BRIDGE = "No bridge found. Add one by its address below."

/** What a move to notes says when the contracts there would not protect it, the coin still the wallet's. */
const val MOVE_UNPROTECTED = "Your contracts would not protect this move right now."

/** What went wrong, for the user. */
fun explain(e: Throwable): String = when (e) {
    is LicashException.Invalid -> plain(e.reason)
    is LicashException.Unavailable -> plain(e.reason)
    is LicashException.Pending -> "Still under way: it finishes by itself."
    is LicashException.Insufficient ->
        "Not enough: ${msat(e.neededMsat)} needed, ${msat(e.availableMsat)} available."
    is LicashException.NeedsTor -> "This hub is on Tor: turn Tor on in Settings, Network."
    is LicashException.UnknownHub -> "This payment is at a hub you don't use yet: ${e.url}"
    is LicashException.FeesRaised ->
        "${host(e.hub)} raised its fees since your contract there opened. Approve them in Settings, under Hubs, to pay there."
    is LicashException.Failed -> plain(e.reason)
    is LicashException.BearerClaimed -> BEARER_CLAIMED
    is LicashException.NoBridge -> NO_BRIDGE
    is LicashException.Unprotected -> MOVE_UNPROTECTED
    is LicashException.NoteUnkept -> "${host(e.hub)} can't carry a note with a payment."
    is LicashException.OutsideRange -> payoutRangeSaid(PayoutRange(e.least, e.most), null)
    is LicashException.ContractEndsSoon -> contractEndsSoonSaid(e.hub)
    is ChainException.Failed -> plain(e.reason)
    else -> plain(e.message ?: e.toString())
}

/**
 * Why a protection was not set up, `reason` as [explain] says it: a hub
 * with no room for one, at its limit or its own bitcoin short, said as
 * that, and what to do about it.
 */
internal fun openFailure(reason: String): String =
    if (NO_ROOM.any { it.containsMatchIn(reason) }) HUB_NO_ROOM else reason

/**
 * Why a vault was not closed, `reason` as [explain] says it: the notes she
 * funded it with not received yet, which a close would lose, said as that
 * and what to do about it. Anything else as it was.
 */
internal fun closeFailure(reason: String): String = when {
    UNRECEIVED.containsMatchIn(reason) -> NOTES_UNRECEIVED
    TOO_NEAR_THE_END.containsMatchIn(reason) -> CLOSE_TOO_LATE
    else -> reason
}

/** Said of a contract too near its end to close with its hub (the hub could not be left time to fold). */
internal const val CLOSE_TOO_LATE = "This contract is too close to its end to close with the hub. Cash out what you hold there instead."

/** The core's refusal to close a contract that near its end (holder/fold.rs). */
private val TOO_NEAR_THE_END = Regex("too near the end of this contract to close it with the hub", RegexOption.IGNORE_CASE)

/** Said of a vault whose funded notes are not in the balance yet: closing waits for them. */
internal const val NOTES_UNRECEIVED = "This contract's notes are still being received. Try closing it again in a moment."

/** The core's refusal to close a vault before its funded notes are received (they would be lost). */
private val UNRECEIVED = Regex("the notes she funded it with are not received yet", RegexOption.IGNORE_CASE)

/** Said of a hub that opens no vault now. */
internal const val HUB_NO_ROOM = "This hub can't open new contracts right now. Try later, or use another hub."

/** The hub's refusals for want of room: its wallet short, its contracts as many as it takes, its openings too many. */
private val NO_ROOM = listOf(
    Regex("the hub's wallet funds [\\d,]+ sat of a contract at most now", RegexOption.IGNORE_CASE),
    Regex("the hub has [\\d,]+ contracts live, its most", RegexOption.IGNORE_CASE),
    Regex("too many openings (under way|signed and not funded)", RegexOption.IGNORE_CASE),
)

/**
 * A reason the core gives, in the app's words: a sentence, its amounts
 * grouped, and no one to pay out or move said without naming providers.
 */
internal fun plain(reason: String): String {
    fun amount(m: MatchResult) = msatOf(m.groupValues[1])?.let(::msat) ?: "${m.groupValues[1]} sat"
    if (NO_PAYOUT.matches(reason)) return NO_PAYOUT_SAID
    NO_MOVE.matchEntire(reason)?.let { return "No one can move ${amount(it)} between your hubs right now. Try less, or later." }
    NO_SWAP.matchEntire(reason)?.let {
        return "Your money is at another hub than the payee's, and no one can move it there right now. Try later."
    }
    NO_HUB.matchEntire(reason)?.let { return "Your balance can't pay ${amount(it)} and its fee here." }
    hubTrouble(reason)?.let { return it }
    return onchain(AMOUNT.replace(reason, ::amount)).replaceFirstChar { it.uppercase() }
}

/** Said of a hub that cannot be reached: the transport's words stay in the log. */
internal const val HUB_UNREACHABLE = "Couldn't reach the hub. Try again."

/** Said of an address that is no hub. */
internal const val NO_HUB_THERE = "No hub at that address. Check it."

/** Said of a hub that speaks another version of the protocol. */
internal const val HUB_OTHER_VERSION = "This hub runs a different version."

private val BAD_ADDRESS = Regex(
    "hostname lookup|failed to lookup|\\bdns\\b|name or service not known|no such host|invalid (url|uri|host|port)|" +
        "relative url without a base|empty host|unsupported scheme",
    RegexOption.IGNORE_CASE,
)
private val OTHER_VERSION = Regex("keyset framing|unsupported .*version|protocol version", RegexOption.IGNORE_CASE)
private val UNREACHABLE = Regex(
    "timed out|timeout|hidden service circuit|over Tor:|connection (refused|reset|closed|failed)|unreachable|" +
        "error sending request|is unavailable|no route to host|could not connect",
    RegexOption.IGNORE_CASE,
)

/** What a failure to reach a hub says, said plainly, or null if `reason` is no such failure. */
internal fun hubTrouble(reason: String): String? = when {
    BAD_ADDRESS.containsMatchIn(reason) -> NO_HUB_THERE
    OTHER_VERSION.containsMatchIn(reason) -> HUB_OTHER_VERSION
    UNREACHABLE.containsMatchIn(reason) -> HUB_UNREACHABLE
    else -> null
}

/**
 * The core's "on Bitcoin", said as the app says the rail: "an address on
 * Bitcoin" as "an onchain address", else "onchain". The core keeps its
 * words, which the command line says.
 */
internal fun onchain(reason: String): String =
    reason.replace(ADDRESS_ON_BITCOIN, "$1onchain address").replace(ON_BITCOIN, "onchain")

private val ADDRESS_ON_BITCOIN = Regex("\\b(an? )?address on Bitcoin\\b")
private val ON_BITCOIN = Regex("\\bon Bitcoin\\b")

/** An amount as the core says it, in sat with up to three decimals: `1500`, `0.5`. */
private const val SAID = "\\d+(?:\\.\\d{1,3})?"

private val NO_PAYOUT = Regex("no swap provider found pays ($SAID) sat out on Bitcoin now")
private val NO_MOVE = Regex("no swap provider found moves ($SAID) sat from \\S+ to \\S+ now")

/** The core's reason when no hub a code names holds the amount and its fee, with where to pay on Bitcoin instead, if the code says. */
private val NO_HUB = Regex("no hub it names is one trusted holding ($SAID) sat and the fee(?:: pay \\S+ on Bitcoin)?")
/** [NO_HUB], held at another hub but no swap provider found to bring it to the payee's. */
private val NO_SWAP = Regex(
    "no hub it names is one trusted holding $SAID sat and the fee(?:: pay \\S+ on Bitcoin)?, " +
        "and no swap provider found brings $SAID sat to \\S+ now",
)
private val AMOUNT = Regex("\\b(\\d{4,}(?:\\.\\d{1,3})?) sat\\b")

/** Whether `url` is that of an onion service: reached only through Tor. */
fun onion(url: String): Boolean = host(url).substringBefore(':').lowercase().endsWith(".onion")

/**
 * The host of a hub's `url`, to name it short: with its port if it names
 * one, as hubs sharing a host do.
 */
fun host(url: String): String = runCatching {
    val uri = java.net.URI(url)
    val host = uri.host ?: return@runCatching null
    if (uri.port == -1) host else "$host:${uri.port}"
}.getOrNull() ?: url

/** About how long `blocks` take, `blockSecs` each (ten minutes on Bitcoin's networks): `about 6 days`. */
fun duration(blocks: Long, blockSecs: Long = 600): String {
    val minutes = blocks * blockSecs / 60
    return when {
        blocks <= 0 -> "now"
        minutes < 90 -> "about $minutes minutes"
        minutes < 48 * 60 -> "about ${(minutes + 30) / 60} hours"
        else -> "about ${(minutes + 720) / 1440} days"
    }
}

/** When, from seconds since 1970. */
fun at(seconds: Long): String =
    DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(seconds * 1000))

/** Whether `e` says no swap provider pays the amount out on Bitcoin now. */
fun noPayout(e: Throwable): Boolean = e is LicashException.Invalid && NO_PAYOUT.matches(e.reason)

/** Whether `e` says the wallet has no hub it trusts that holds notes: nothing in Licash to pay an address from. */
fun noNotesHeld(e: Throwable): Boolean = e is LicashException.Invalid && e.reason == "no hub trusted holds notes"

/** Said when no one pays out, and the range they would is not known. */
internal const val NO_PAYOUT_SAID = "No one can send onchain right now. Try later."

/**
 * What may be sent onchain now, said once `asked` is outside it: the least
 * it takes, or the most, whichever `asked` passes; both if it is not known.
 */
fun payoutRangeSaid(range: PayoutRange, asked: ULong?): String = when {
    asked != null && asked < range.least -> "The smallest onchain payment is ${sat(range.least)}."
    asked != null && asked > range.most -> "The largest onchain payment is ${sat(range.most)}."
    else -> "Onchain payments here are ${digits(range.least)} to ${sat(range.most)}."
}

/** What the amount step says of what providers pay out, once it is known. */
fun payoutLeastSaid(range: PayoutRange): String = "The smallest onchain payment is ${sat(range.least)}"

/** Said of a contract that ends before a lock a payout needs could be protected: what to do about it. */
fun contractEndsSoonSaid(hub: String): String = "Your contract at ${host(hub)} ends too soon for this. Renew it first."

/** Said of a payout that failed: the sentence, its core reason kept for Advanced. */
fun payoutFailedSaid(e: Throwable): String = when (e) {
    is LicashException.Unavailable -> "Couldn't reach the provider. Try again in a moment."
    else -> "The payment didn't go through."
}

/** The amount nearest `asked` that `range` allows, if `asked` is outside it: raised to the least, or lowered to the most. None if all of it, or within. */
fun nearestAllowed(asked: ULong?, range: PayoutRange?): ULong? = when {
    asked == null || range == null -> null
    asked < range.least -> range.least
    asked > range.most -> range.most
    else -> null
}

/** Whether `e` says no hub the code names holds the amount and its fee: the payer holds too little there. */
fun noHub(e: Throwable): Boolean = e is LicashException.Invalid && NO_HUB.matches(e.reason)
