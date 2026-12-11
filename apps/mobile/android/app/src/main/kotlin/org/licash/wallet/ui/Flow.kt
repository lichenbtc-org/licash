package org.licash.wallet.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import org.licash.core.Activity
import org.licash.core.Kind
import org.licash.core.NotesOf
import org.licash.core.PaidTo
import org.licash.core.State
import org.licash.wallet.msat
import org.licash.wallet.msatDigits

/*
 * The notes a line of the history spent and made, drawn: each a bar as long
 * as its amount's bits (a note twice as large, a step longer), those spent on
 * the left, those made on the right by whom they went to.
 */

/** Notes made for one part of a payment, in msat: `to` whom, or the wallet's (`null`, as received). */
internal data class Bucket(val to: PaidTo?, val amount: ULong, val notes: List<ULong>)

/** The notes spent, and those made, by whom they went to: in msat. */
internal data class Flow(val spent: List<ULong>, val out: List<Bucket>)

/** The bits of `amount`: 1 for 1 msat, 10 for 1 sat (1,000 msat), 13 for 4,096 msat. */
internal fun bits(amount: ULong): Int = 64 - amount.countLeadingZeroBits()

/**
 * What `notes` spent and made, drawn: the parts paid, payee first; or,
 * none paid (as received), the notes made the wallet's. The hub's fee is
 * one bar, not notes: the hub's notes are not the wallet's to count. Nothing
 * to draw, `null`.
 */
internal fun flowOf(notes: NotesOf): Flow? {
    val spent = notes.spent.map { it.amountMsat }
    // The note paid to the wallet itself is among those it made: drawn once, as that part, not again as kept.
    val kept = notes.made.map { it.amountMsat }.toMutableList().also { made ->
        notes.paid.firstOrNull { it.to == PaidTo.ITSELF }?.let { made.remove(it.amountMsat) }
    }
    val paid = notes.paid.filter { it.amountMsat > 0uL }.sortedBy { it.to.ordinal }.map {
        // A part paid is one note; the wallet's own change are those it made; the hub's fee none.
        val notes = when (it.to) {
            PaidTo.KEPT -> kept
            PaidTo.HUB -> emptyList()
            else -> listOf(it.amountMsat)
        }
        Bucket(it.to, it.amountMsat, notes)
    }
    val out = paid.ifEmpty {
        notes.made.takeIf { it.isNotEmpty() }
            ?.let { made -> listOf(Bucket(null, made.sumOf { it.amountMsat }, made.map { it.amountMsat })) }
            .orEmpty()
    }
    return if (spent.isEmpty() && out.isEmpty()) null else Flow(spent, out)
}

/** `1 note`, `3 notes`. */
private fun notes(count: Int): String = if (count == 1) "1 note" else "$count notes"

/**
 * How many notes `flow` spent and made, not to count its bars: `41 notes
 * in, 22 out (3 kept).`, those out the wallet's change said kept, if any;
 * or, none spent (as received), `2 notes made.`. The hub's fee is no
 * notes. Under way, a part whose notes are not made yet counts none.
 */
internal fun inAndOut(flow: Flow): String {
    val out = flow.out.sumOf { it.notes.size }
    if (flow.spent.isEmpty()) return "${notes(out)} made."
    val kept = flow.out.filter { it.to == PaidTo.KEPT }.sumOf { it.notes.size }
    return "${notes(flow.spent.size)} in, $out out" + (if (kept > 0) " ($kept kept)." else ".")
}

/**
 * How many notes a refresh spent and how many the wallet keeps instead:
 * `41 in, 22 kept`. Null if it spent none, as one given up.
 */
internal fun refreshedNotes(notes: NotesOf): String? {
    if (notes.spent.isEmpty()) return null
    val kept = notes.made.size
    return "${notes.spent.size} in, $kept kept"
}

/** Where notes of none spent came from, in words. */
private fun from(kind: Kind): String = when (kind) {
    Kind.MOVED, Kind.FUNDED, Kind.ONCHAIN -> "From onchain"
    Kind.INVOICE -> "Over Lightning"
    Kind.SWAP -> "From the provider"
    else -> "From the payer"
}

/** Whom a part went to, in a word: a heading of the drawing. */
internal fun shortTo(kind: Kind, to: PaidTo?): String = when (to) {
    PaidTo.PAYEE -> when (kind) {
        Kind.LIGHTNING -> "Invoice"
        Kind.PAYOUT, Kind.SWAP -> "Provider"
        else -> "Payee"
    }
    PaidTo.ITSELF -> "This wallet"
    PaidTo.HUB -> "Hub fee"
    PaidTo.KEPT -> "Kept"
    null -> "Yours"
}

private val ROW = 22.dp
private val BAR = 14.dp
private val HEAD = 22.dp
private val LABEL = 46.dp

/** A bar's color by whom it went to; spent, `null`. */
@Composable
private fun colors(): (PaidTo?) -> Color {
    val scheme = MaterialTheme.colorScheme
    return { to ->
        when (to) {
            PaidTo.PAYEE, PaidTo.ITSELF -> scheme.primary
            PaidTo.HUB -> Color(0xFFC98A2B)
            PaidTo.KEPT -> scheme.secondary
            null -> scheme.primary
        }
    }
}

/**
 * The notes `activity` spent and made, drawn: no identifiers, only how
 * large each is and where it went. Under way, the notes not made yet show
 * faint, as one bar for their part.
 */
@Composable
internal fun NotesFlow(activity: Activity, flow: Flow) {
    val measurer = rememberTextMeasurer()
    val colorOf = colors()
    val spentColor = MaterialTheme.colorScheme.onSurfaceVariant
    val small = MaterialTheme.typography.labelSmall
    val pending = activity.state == State.PENDING
    // Each bucket shows its notes, or one bar for its part if none made yet.
    val shown = flow.out.map { b -> b to b.notes.ifEmpty { listOf(b.amount) } }
    val most = (flow.spent + shown.flatMap { it.second }).maxOfOrNull(::bits)?.coerceAtLeast(1) ?: 1
    val leftRows = flow.spent.size.coerceAtLeast(1)
    val rightRows = shown.sumOf { it.second.size }
    val height = maxOf(HEAD + ROW * leftRows, HEAD * shown.size + ROW * rightRows)
    val described = buildString {
        append("Spent ").append(flow.spent.joinToString { msatDigits(it) }.ifEmpty { "none" }).append(". ")
        shown.forEach { (b, notes) ->
            append(shortTo(activity.kind, b.to)).append(": ").append(notes.joinToString { msatDigits(it) }).append(". ")
        }
    }
    Text(
        inAndOut(flow),
        modifier = Modifier.padding(top = 8.dp, bottom = 8.dp).testTag("notes-in-out"),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    Canvas(Modifier.fillMaxWidth().height(height).semantics { contentDescription = described }) {
        val w = size.width
        // Spent on the left, made on the right, the lines between.
        val leftEdge = w * 0.36f
        val rightEdge = w * 0.56f
        val longest = minOf(leftEdge, w - rightEdge) - LABEL.toPx()
        fun length(amount: ULong) = longest * bits(amount).coerceAtLeast(1) / most
        val row = ROW.toPx()
        val text = 3.dp.toPx()

        // Spent: bars ending at the column's edge, amounts outside.
        var y = (size.height - (HEAD + ROW * leftRows).toPx()) / 2
        val heading = if (flow.spent.isEmpty()) from(activity.kind) else "Spent · ${msat(flow.spent.sumOf { it })}"
        label(measurer, heading, small.copy(color = spentColor), 0f, y + text, leftEdge)
        y += HEAD.toPx()
        val ends = mutableListOf<Offset>()
        if (flow.spent.isEmpty()) ends += Offset(leftEdge, y + row / 2)
        for (amount in flow.spent) {
            val len = length(amount)
            bar(Offset(leftEdge - len, y + (row - BAR.toPx()) / 2), len, spentColor, 0.8f)
            label(measurer, msatDigits(amount), small.copy(color = spentColor), 0f, y + text, leftEdge - len - 4.dp.toPx(), end = true)
            ends += Offset(leftEdge, y + row / 2)
            y += row
        }
        val middle = Offset((leftEdge + rightEdge) / 2, size.height / 2)
        for (end in ends) curve(end, middle, spentColor.copy(alpha = 0.45f))

        // Made, by whom: a heading, then bars from the column's edge, amounts outside.
        y = (size.height - (HEAD * shown.size + ROW * rightRows).toPx()) / 2
        for ((bucket, notes) in shown) {
            val color = colorOf(bucket.to)
            val title = "${shortTo(activity.kind, bucket.to)} · ${msat(bucket.amount)}"
            label(measurer, title, small.copy(color = color), rightEdge, y + text, w - rightEdge)
            y += HEAD.toPx()
            val faint = pending && bucket.notes.isEmpty() && bucket.to != PaidTo.HUB
            for (amount in notes) {
                val len = length(amount)
                curve(middle, Offset(rightEdge, y + row / 2), color.copy(alpha = if (faint) 0.25f else 0.55f))
                bar(Offset(rightEdge, y + (row - BAR.toPx()) / 2), len, color, if (faint) 0.35f else 1f)
                label(measurer, msatDigits(amount), small.copy(color = color), rightEdge + len + 4.dp.toPx(), y + text, w - rightEdge - len - 4.dp.toPx())
                y += row
            }
        }
        drawCircle(spentColor, radius = 3.dp.toPx(), center = middle)
    }
}

private fun DrawScope.bar(at: Offset, length: Float, color: Color, alpha: Float) {
    drawRoundRect(color, at, Size(length, BAR.toPx()), CornerRadius(4.dp.toPx()), alpha = alpha)
}

/** A line from `a` to `b`, leaving and arriving level. */
private fun DrawScope.curve(a: Offset, b: Offset, color: Color) {
    val mid = (a.x + b.x) / 2
    val path = Path().apply {
        moveTo(a.x, a.y)
        cubicTo(mid, a.y, mid, b.y, b.x, b.y)
    }
    drawPath(path, color, style = Stroke(width = 1.5.dp.toPx()))
}

/** `text` on one line at most `width` wide from `x`, or ending at `x + width` if `end`. */
private fun DrawScope.label(
    measurer: TextMeasurer,
    text: String,
    style: TextStyle,
    x: Float,
    y: Float,
    width: Float,
    end: Boolean = false,
) {
    if (width <= 0f) return
    val laid = measurer.measure(
        text,
        style,
        overflow = TextOverflow.Ellipsis,
        maxLines = 1,
        constraints = Constraints(maxWidth = width.toInt()),
    )
    val left = if (end) x + width - laid.size.width else x
    drawText(laid, topLeft = Offset(left, y))
}
