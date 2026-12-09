package org.licash.wallet.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import org.licash.core.Notes
import org.licash.wallet.digits
import org.licash.wallet.msatDigits

/*
 * The notes held, in advanced mode, as a picture: each denomination a small
 * note, as wide as its size on a logarithmic scale (a doubling is one fixed
 * step wider), its amount beside it, and how many there are. Twin of
 * apps/ui/src/notes.tsx.
 */

/** A note's width in steps: the base 2 logarithm of its `denominationMsat`, so a doubling is one more. */
internal fun noteSteps(denominationMsat: ULong): Double =
    if (denominationMsat == 0uL) 0.0 else Math.log(denominationMsat.toDouble()) / Math.log(2.0)

/** Of the notes held, one row each denomination, the smallest first, tagged `denomination`. */
@Composable
internal fun NoteList(notes: List<Notes>) {
    val colors = MaterialTheme.colorScheme
    notes.sortedBy { it.denominationMsat }.forEach { n ->
        Row(
            Modifier.fillMaxWidth().padding(vertical = 6.dp).testTag("denomination"),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            // The picture's room is as wide as the largest note, so the amounts line up.
            Box(Modifier.width(NOTE_ROOM.dp)) {
                Box(
                    Modifier.width((NOTE_BASE + NOTE_STEP * noteSteps(n.denominationMsat)).coerceAtMost(NOTE_ROOM.toDouble()).dp).height(14.dp)
                        .background(colors.primaryContainer, RoundedCornerShape(3.dp)),
                )
            }
            Spacer(Modifier.width(12.dp))
            Text("${msatDigits(n.denominationMsat)} sat", style = MaterialTheme.typography.bodyMedium)
            Text(
                "${digits(n.count)} ×",
                Modifier.weight(1f),
                style = Amounts,
                color = colors.onSurfaceVariant,
                textAlign = TextAlign.End,
            )
        }
    }
}

/** Dp a note is wide with no steps, and each step (a doubling) adds. */
private const val NOTE_BASE = 4.0
private const val NOTE_STEP = 4.0

/** Dp of room for the picture: a note of 2^33 msat (4M sat) and a little over. */
private const val NOTE_ROOM = 140
