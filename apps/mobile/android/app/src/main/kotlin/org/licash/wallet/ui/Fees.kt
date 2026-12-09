package org.licash.wallet.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import org.licash.core.ContractFee
import org.licash.core.InvoiceQuote
import org.licash.core.Rate
import org.licash.wallet.msat
import org.licash.wallet.msatGroup
import org.licash.wallet.percent
import org.licash.wallet.share
import java.math.BigInteger

/**
 * A fee and what it is of, in msat, as notes count: only supplied or
 * recorded components, never inferred from current terms.
 */
internal data class FeeBreakdown(
    val amount: ULong,
    val fee: ULong,
    val components: List<Pair<String, ULong>> = emptyList(),
    val rate: Rate? = null,
    /** What the hub charges for each note a payment makes, in msat: with `rate`, the terms its fee was figured by. */
    val noteMsat: ULong = 0uL,
    val explanation: String = "This total includes the quoted costs. Separate hub, provider and miner charges were not supplied.",
    val title: String = "Fee breakdown",
    val totalLabel: String = "Total fee",
    val amountLabel: String = "Amount",
)

internal fun recordedFee(amount: ULong, fee: ULong, components: List<Pair<String, ULong>> = emptyList()) = FeeBreakdown(
    amount, fee, components,
    explanation = "Recorded cost only. Base/rate terms and any further recipient split were not saved. A pending or refunded cost may not be final.",
)

/** What protection costs, `fee`: its opening fee and interest, the reserve apart, as it is not spent. */
internal fun ContractFee.cost(): ULong = opening + interest + interestFunded

/** What the reserve is, said behind its (i). */
internal const val RESERVE_MEANS = "The reserve is yours, not a fee, and counts in your balance. It stays in " +
    "the contract until it ends, so it can't be spent before: it pays the Bitcoin fees if you ever recover " +
    "your money without the hub. When the contract ends, it is yours to spend again."

/** What the reserves held in contracts are called, where the balance is split. */
internal const val RESERVE_HELD = "In reserve"

/**
 * A fee's parts by who gets them, as quoted or recorded: those of 0 left
 * out, and none at all unless they add up to the whole fee.
 */
internal fun feeParts(fee: ULong, parts: List<Pair<String, ULong>>): List<Pair<String, ULong>> {
    val shown = parts.filter { it.second > 0uL }
    val sum = shown.fold(0uL) { total, (_, part) -> if (ULong.MAX_VALUE - total < part) ULong.MAX_VALUE else total + part }
    return if (shown.isNotEmpty() && sum == fee) shown else emptyList()
}

/**
 * A payout's fee, in msat: the hub's on the lock, the payout provider's (its
 * coin's miners in it) and the claim's miners; `quoted`, before it is made.
 */
internal fun payoutFee(amount: ULong, fee: ULong, hub: ULong, provider: ULong, network: ULong, quoted: Boolean): FeeBreakdown {
    val parts = feeParts(fee, listOf("Hub" to hub, "Payout provider" to provider, "Bitcoin network" to network))
    val provided = "The payout provider's fee includes the miners of its own coin."
    return when {
        parts.isEmpty() -> if (quoted) FeeBreakdown(amount, fee) else recordedFee(amount, fee)
        quoted -> FeeBreakdown(amount, fee, parts, explanation = provided)
        else -> FeeBreakdown(amount, fee, parts, explanation = "As recorded. $provided Base and rate terms were not saved.")
    }
}

/**
 * A Lightning invoice's fee as quoted: the hub's on the lock and the swap
 * provider's, Lightning routing in it.
 */
internal fun invoiceFee(quote: InvoiceQuote): FeeBreakdown {
    val provider = quote.provider
    val parts = feeParts(quote.feeMsat, listOf("Hub" to provider.lockFeeMsat, "Swap provider" to provider.feeMsat))
    return if (parts.isEmpty()) FeeBreakdown(quote.amountMsat, quote.feeMsat)
    else FeeBreakdown(quote.amountMsat, quote.feeMsat, parts, explanation = "The swap provider's fee includes Lightning routing.")
}

/**
 * Said before paying a provider's `fee` on `amount` above the `usual` one
 * ([org.licash.core.usualFeeMsat]), all in msat: paid if she agrees, never
 * refused for it. None at or below it.
 */
internal fun highFee(fee: ULong, amount: ULong, usual: ULong): String? =
    if (fee <= usual) null else "High fee: ${share(fee, amount)} of the amount, more than the usual " +
        "${msat(usual)}. Pay only if that's fine with you."

/** A move's fee as recorded: the hub's on the lock and the swap provider's. */
internal fun swapFee(amount: ULong, fee: ULong, hub: ULong, provider: ULong): FeeBreakdown {
    val parts = feeParts(fee, listOf("Hub" to hub, "Swap provider" to provider))
    return if (parts.isEmpty()) recordedFee(amount, fee)
    else FeeBreakdown(amount, fee, parts, explanation = "As recorded. Base and rate terms were not saved.")
}

/** Match the SDK's base plus relative fee, in msat, rounded up to a msat and saturating. */
internal fun relativeFee(amount: ULong, ppm: ULong): ULong {
    val numerator = amount.toString().toBigInteger() * ppm.toString().toBigInteger()
    return ((numerator + BigInteger.valueOf(999_999)) / BigInteger.valueOf(1_000_000))
        .min(ULong.MAX_VALUE.toString().toBigInteger()).toString().toULong()
}

internal fun feeDue(amount: ULong, rate: Rate): ULong {
    val relative = relativeFee(amount, rate.ppm)
    return if (ULong.MAX_VALUE - relative < rate.baseMsat) ULong.MAX_VALUE else relative + rate.baseMsat
}

@Composable
internal fun FeeLine(
    label: String,
    fee: ULong,
    amount: ULong,
    tag: String = "fee",
    value: String = if (fee == 0uL) "None" else msat(fee),
    breakdown: FeeBreakdown = FeeBreakdown(amount, fee),
    modifier: Modifier = Modifier,
) {
    var showing by remember { mutableStateOf(false) }
    Line(label, value, modifier, tag = tag, share = share(fee, amount), onClick = { showing = true })
    if (showing) FeeSheet(breakdown) { showing = false }
}

/**
 * What a fee's rate says of it, as lines that add up to [FeeBreakdown.fee]:
 * the base fee, the rate on the amount, the notes made at their fee each,
 * and what is left, rounding. Null when it has no rate, or its terms do not
 * make up the fee (more than the fee): then nothing is said rather than
 * lines that do not add up.
 */
internal fun moreLines(fee: FeeBreakdown): List<Pair<String, ULong>>? {
    val rate = fee.rate ?: return null
    val relative = relativeFee(fee.amount, rate.ppm)
    val terms = if (ULong.MAX_VALUE - relative < rate.baseMsat) return null else relative + rate.baseMsat
    if (terms > fee.fee) return null
    val notes = if (fee.noteMsat == 0uL) 0uL else (fee.fee - terms) / fee.noteMsat
    val made = notes * fee.noteMsat
    val rounding = fee.fee - terms - made
    return listOfNotNull(
        ("Base fee" to rate.baseMsat).takeIf { rate.baseMsat > 0uL },
        ("${percent(rate.ppm)} × ${msat(fee.amount)}" to relative).takeIf { relative > 0uL },
        ("${if (notes == 1uL) "1 note" else "$notes notes"} × ${msat(fee.noteMsat)}" to made).takeIf { notes > 0uL },
        ("Rounding" to rounding).takeIf { rounding > 0uL },
    ).takeIf { it.isNotEmpty() }
}

/**
 * What a fee is made of, as one bar of its parts against the fee alone (the
 * amount's share is on its row), and a row of each, all said to the same
 * decimals; the terms it was figured by are for those who want them, under
 * More.
 */
@Composable
internal fun FeeSheet(fee: FeeBreakdown, dismiss: () -> Unit) {
    Sheet(fee.title, dismiss) {
        Line(fee.amountLabel, msat(fee.amount))
        val parts = fee.components.ifEmpty { listOf(fee.totalLabel to fee.fee) }.filter { it.second > 0uL }
        val said = msatGroup(parts.map { it.second } + fee.fee)
        Breakdown(parts.mapIndexed { i, (who, amount) -> Slice(who, amount, said[i], feePart(who)) })
        Line(fee.totalLabel, said.last(), share = share(fee.fee, fee.amount))
        Say(fee.explanation)
        moreLines(fee)?.let { lines ->
            val values = msatGroup(lines.map { it.second })
            More {
                lines.forEachIndexed { i, (label, _) -> Line(label, values[i]) }
                Say("The relative fee is rounded up to a whole millisatoshi.")
            }
        }
    }
}
