package org.licash.wallet.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.em

/*
 * The decimals of an amount in a value slot, drawn smaller (and lighter where
 * the slot's color is not already the quiet one), so whole sat and their parts
 * tell apart at a glance. One text still: it is read whole. Amounts inside
 * sentences are not touched (apps/DESIGN.md, "Amounts").
 */

/** An amount with decimals, alone: `12,345.5`, `+0.250 sat`, `−1.5 sat`. */
private val FRACTION = Regex("""^([+\u2212-]?\d[\d,]*)(\.\d+)( sat)?$""")

/**
 * [value] as it is said, its decimals set in [size] and [quiet] if it is an
 * amount with some, and plain if it is anything else (a sentence, a rate, a
 * whole amount).
 */
internal fun withFraction(value: String, size: TextUnit = 0.8.em, quiet: Color = Color.Unspecified): AnnotatedString {
    val match = FRACTION.matchEntire(value) ?: return AnnotatedString(value)
    val (whole, fraction, unit) = match.destructured
    return buildAnnotatedString {
        append(whole)
        withStyle(SpanStyle(fontSize = size, color = quiet)) { append(fraction) }
        append(unit)
    }
}

/** An amount as a figure (a heading): its decimals at half the size, in the quiet color (the web's `.figure-number .fraction`). */
@Composable
internal fun figureFraction(value: String): AnnotatedString =
    withFraction(value, 0.5.em, MaterialTheme.colorScheme.onSurfaceVariant)
