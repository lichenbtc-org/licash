package org.licash.wallet.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

/** A page of the tour: what it says, big, and a line under it, with the `picture` of [TourDrawing] beside them. */
internal data class Slide(val title: String, val line: String, val picture: Int)

/**
 * How Licash works, told with gold: Bitcoin is like gold, real and safe but
 * heavy to move; paying with it is slow, costly and public; so people pay with
 * digital cash a hub issues, only a promise (an IOU); Licash's is backed by a
 * contract of real bitcoin locked for the payer alone, redeemed for sure; and
 * that contract protects her balance, as much as she chooses, the hub adding
 * its own to it: said as what it does, so that what is beyond it is plainly
 * not, and never as insurance, which pays out at an insurer's discretion, not
 * for sure. No figures and no dates: the pictures carry it.
 */
internal val SLIDES = listOf(
    Slide("Bitcoin is like gold", "Real and safe, but heavy to move.", 0),
    Slide("A gold bar for a loaf of bread?", "Paying onchain is slow, costs a fee, and is public.", 1),
    Slide("So people pay with digital cash", "Instant and private. But it is only a promise (an IOU) from the hub that issues it.", 2),
    Slide(
        "Yours is backed by a contract",
        "Real bitcoin is locked for you alone. If the hub fails, you take your balance back onchain.",
        3,
    ),
    Slide(
        "Your contract protects your balance",
        "You choose how much. You lock bitcoin in it, and your hub can add its own. " +
            "Your balance is protected up to that amount.",
        4,
    ),
)

internal val ONBOARDING_SLIDES = listOf(
    Slide("Pay like cash", "Send and receive bitcoin instantly with other Licash users. Pay Lightning invoices too.", 2),
    Slide("Keep payments private", "Your everyday Licash payments stay off the public Bitcoin ledger.", 5),
    Slide(
        "Stay in control",
        "A contract lets you recover your protected balance if your hub disappears. Keep savings in cold storage.",
        3,
    ),
)

/**
 * A tour of `slides`: a page at a time, swiped or with Next, Skip to its
 * last, or out of it through `leave` where there is nothing after it to
 * make. Its last page ends with `last`, what to do next: make a wallet, or
 * go back.
 */
@Composable
internal fun Tour(
    modifier: Modifier = Modifier,
    slides: List<Slide> = SLIDES,
    leave: (() -> Unit)? = null,
    last: @Composable ColumnScope.() -> Unit,
) {
    val pager = rememberPagerState { slides.size }
    val scope = rememberCoroutineScope()
    val end = pager.currentPage == slides.lastIndex
    Column(modifier.fillMaxSize().padding(horizontal = 24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
            Wordmark(Modifier.align(Alignment.CenterStart))
            if (!end) {
                TextButton(
                    onClick = { leave?.invoke() ?: scope.launch { pager.animateScrollToPage(slides.lastIndex) } },
                    modifier = Modifier.align(Alignment.CenterEnd).testTag("tour-skip"),
                ) { Text("Skip") }
            }
        }
        HorizontalPager(pager, Modifier.fillMaxWidth().weight(1f)) { page ->
            Column(
                Modifier.fillMaxSize(),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                TourDrawing(
                    slides[page].picture,
                    Modifier.weight(1f, fill = false).widthIn(max = 360.dp).fillMaxWidth().aspectRatio(1f),
                    // Comes in once come to, not while its neighbor is shown.
                    play = pager.settledPage == page,
                )
                Spacer(Modifier.height(24.dp))
                Text(
                    slides[page].title,
                    modifier = Modifier.testTag("tour-title"),
                    style = MaterialTheme.typography.headlineSmall,
                    textAlign = TextAlign.Center,
                )
                Text(
                    slides[page].line,
                    modifier = Modifier.padding(top = 8.dp),
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
        }
        Dots(pager.currentPage, slides.size, Modifier.padding(vertical = 16.dp))
        if (end) {
            last()
        } else {
            BigButton("Next", Modifier.fillMaxWidth().testTag("tour-next")) {
                scope.launch { pager.animateScrollToPage(pager.currentPage + 1) }
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}

/** Which of the tour's pages is shown, of `count`. */
@Composable
private fun Dots(at: Int, count: Int, modifier: Modifier = Modifier) {
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        repeat(count) { i ->
            val color by animateColorAsState(
                if (i == at) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline,
                label = "dot",
            )
            val width by animateDpAsState(if (i == at) 20.dp else 8.dp, label = "dot")
            Box(Modifier.size(width, 8.dp).background(color, CircleShape))
        }
    }
}
