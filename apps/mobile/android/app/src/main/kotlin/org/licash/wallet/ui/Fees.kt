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
import org.licash.wallet.percent
import org.licash.wallet.satToMsat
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
    val explanation: String = "This total includes the quoted costs. Separate hub, provider and miner charges were not supplied.",
    val title: String = "Fee breakdown",
    val totalLabel: String = "Total fee",
    val amountLabel: String = "Amount",
)

internal fun recordedFee(amount: ULong, fee: ULong, components: List<Pair<String, ULong>> = emptyList()) = FeeBreakdown(
    amount, fee, components,
    explanation = "Recorded cost only. Base/rate terms and any further recipient split were not saved. A pending or refunded cost may not be final.",
)

/** A contract's setup `cost` for covering up to `amount`, both in sat on Bitcoin. */
internal fun setupCost(amount: ULong, cost: ULong) = FeeBreakdown(
    satToMsat(amount), satToMsat(cost),
    explanation = "Setup cost relative to the maximum payout, not a payment fee. A separate hub-fee and reserve split is not supplied here; reserves may return during recovery.",
    title = "Setup cost", totalLabel = "Total cost", amountLabel = "Maximum payout",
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
 * What a fee is made of, as one bar of its parts against the amount it is
 * of, and a row of each; the rate it was figured by is for those who want
 * it, under More.
 */
@Composable
internal fun FeeSheet(fee: FeeBreakdown, dismiss: () -> Unit) {
    Sheet(fee.title, dismiss) {
        Line(fee.amountLabel, msat(fee.amount))
        val parts = fee.components.ifEmpty { listOf(fee.totalLabel to fee.fee) }
        Breakdown(feeSlices(parts) { msat(it) }, whole = fee.amount)
        Line(fee.totalLabel, msat(fee.fee))
        Say(fee.explanation)
        fee.rate?.let { rate ->
            More {
                Line("Base fee", msat(rate.baseMsat))
                Line("Rate", percent(rate.ppm))
                Line("${percent(rate.ppm)} × ${msat(fee.amount)}", msat(relativeFee(fee.amount, rate.ppm)))
                Say("The relative fee is rounded up to a whole millisatoshi.")
            }
        }
    }
}
