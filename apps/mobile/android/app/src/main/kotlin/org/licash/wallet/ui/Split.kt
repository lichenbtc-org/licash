package org.licash.wallet.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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

/** A part of an amount split: its `label`, its `amount` in sat, and the `color` it is drawn in. */
internal data class SplitPart(val label: String, val amount: ULong, val color: Color)

/**
 * An amount split in parts, drawn as one bar and a legend under it, a row
 * for each part with its amount. Parts of nothing are left out. The legend's
 * amounts are tagged `tag-` and the part's position.
 */
@Composable
internal fun SplitBar(parts: List<SplitPart>, tag: String, modifier: Modifier = Modifier) {
    val shown = parts.filter { it.amount > 0uL }
    Column(modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth().height(12.dp).clip(RoundedCornerShape(6.dp))
                .background(MaterialTheme.colorScheme.surfaceContainerHighest),
        ) {
            shown.forEach { Box(Modifier.weight(it.amount.toFloat()).fillMaxHeight().background(it.color)) }
        }
        shown.forEachIndexed { i, part ->
            Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(10.dp).clip(CircleShape).background(part.color))
                Spacer(Modifier.width(10.dp))
                Text(part.label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                Text(sat(part.amount), Modifier.testTag("$tag-$i"), style = Amounts)
            }
        }
    }
}
