package org.licash.wallet.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import org.licash.wallet.sat

/*
 * A whole split into its parts, as one bar and a legend of amounts: where a
 * coin paying for a contract goes, or what of an amount a fee is. One view of
 * it, in place of a sentence of percentages. The parts are pure data
 * ([Slice]), to be tested without a screen.
 */

/**
 * What a part of a [Breakdown] is, which gives its color: a contract's, or
 * a fee's by who gets it ([HUB], [PROVIDER], [NETWORK]).
 */
internal enum class Part { FEE, INTEREST, RESERVE, BALANCE, OTHER, HUB, PROVIDER, NETWORK }

/** One part of a [Breakdown]: `weight` its width of the bar, `value` as said in the legend, `tag` its row's test tag. */
internal data class Slice(val label: String, val weight: ULong, val value: String, val part: Part, val tag: String? = null)

/** A part in sat, said as `value` is. */
internal fun satSlice(label: String, amount: ULong, part: Part, tag: String? = null) = Slice(label, amount, sat(amount), part, tag)

/**
 * Where a coin of `coin` sat paying for a contract goes: the opening `fee`
 * and `interest` it pays, the `reserve` held in her balance until the
 * contract ends, the `funded` part into her balance to spend, and what is
 * left over (less than dust, as no change comes back) to the network's fee.
 * Parts of nothing left out; they add up to the coin, unless it is short of
 * them.
 */
internal fun coinSlices(coin: ULong, fee: ULong, interest: ULong, reserve: ULong, funded: ULong): List<Slice> {
    val spent = fee + interest + reserve + funded
    val rest = if (coin > spent) coin - spent else 0uL
    return listOf(
        satSlice("Opening fee", fee, Part.FEE, "contract-opening-fee"),
        satSlice("Interest", interest, Part.INTEREST, "contract-interest"),
        satSlice("Reserve, stays yours", reserve, Part.RESERVE, "contract-reserve"),
        satSlice("Into your balance", funded, Part.BALANCE, "contract-funded"),
        satSlice("Network fee", rest, Part.OTHER, "contract-network-fee"),
    ).filter { it.weight > 0uL }
}

/**
 * Who gets a part of a fee, by its name, which gives it its color: the hub,
 * a provider, the Bitcoin network. [Part.FEE] for any other.
 */
internal fun feePart(who: String): Part = when {
    who.startsWith("Hub") -> Part.HUB
    who.contains("provider", ignoreCase = true) -> Part.PROVIDER
    who.contains("network", ignoreCase = true) -> Part.NETWORK
    else -> Part.FEE
}

/**
 * The parts of a fee as slices, by who gets them, each in the color of its
 * party, `value` saying each amount.
 */
internal fun feeSlices(parts: List<Pair<String, ULong>>, value: (ULong) -> String): List<Slice> =
    parts.filter { it.second > 0uL }.map { (who, amount) -> Slice(who, amount, value(amount), feePart(who)) }

/** The color of a kind of part. */
@Composable
private fun Part.color(): Color {
    val colors = MaterialTheme.colorScheme
    return when (this) {
        Part.FEE -> colors.secondary
        Part.INTEREST -> colors.secondary.copy(alpha = 0.5f)
        Part.RESERVE -> colors.tertiary
        Part.BALANCE -> colors.primary
        Part.OTHER -> colors.outline
        Part.HUB -> colors.primary
        Part.PROVIDER -> colors.provider
        Part.NETWORK -> colors.onchain
    }
}

/**
 * `slices` as one bar, each part as wide as its weight, then a row of each
 * in a legend. The bar is `whole` wide (the sum of the parts if none): of
 * a larger one, the rest of it is left empty.
 */
@Composable
internal fun Breakdown(slices: List<Slice>, modifier: Modifier = Modifier, whole: ULong? = null) {
    val shown = slices.filter { it.weight > 0uL }
    val total = maxOf(whole ?: 0uL, shown.fold(0uL) { sum, s -> sum + s.weight })
    if (total == 0uL) return
    val colors = MaterialTheme.colorScheme
    Row(
        modifier.fillMaxWidth().padding(top = 4.dp, bottom = 8.dp).height(12.dp).clip(RoundedCornerShape(6.dp))
            .background(colors.surfaceContainerHighest).testTag("breakdown-bar"),
    ) {
        for (s in shown) {
            Box(Modifier.weight(s.weight.toFloat() / total.toFloat()).fillMaxHeight().background(s.part.color()))
        }
        // Weights share the row between them: the empty rest of the bar is a part too.
        val empty = total - shown.fold(0uL) { sum, s -> sum + s.weight }
        if (empty > 0uL) Spacer(Modifier.weight(empty.toFloat() / total.toFloat()).fillMaxHeight())
    }
    for (s in shown) {
        Row(
            Modifier.fillMaxWidth().padding(vertical = 4.dp).then(if (s.tag != null) Modifier.testTag(s.tag) else Modifier),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.size(10.dp).clip(CircleShape).background(s.part.color()))
            Spacer(Modifier.width(10.dp))
            Text(s.label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
            Text(s.value, style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant)
        }
    }
}
