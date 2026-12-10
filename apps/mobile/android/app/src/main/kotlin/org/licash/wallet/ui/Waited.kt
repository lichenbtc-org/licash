package org.licash.wallet.ui

import android.os.SystemClock
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/**
 * A wait the user sees through: since when it lasts, while it does, and
 * how long the last one took once over. Times are `SystemClock` ms.
 */
class Wait {
    var since: Long? by mutableStateOf(null)
        private set
    var took: Long? by mutableStateOf(null)
        private set

    /**
     * The wait starts, or ends, at `now`: told each time it may have. A wait
     * that `failed` says nothing of how long it took: only that it failed.
     */
    fun turn(waiting: Boolean, now: Long, failed: Boolean = false) {
        val began = since
        if (waiting && began == null) {
            since = now
            took = null
        } else if (!waiting && began != null) {
            took = if (failed) null else now - began
            since = null
        } else if (!waiting && failed) {
            took = null
        }
    }

    /** What [Waited] says at `now`: the seconds so far, how long it took, or nothing. */
    fun says(now: Long): String? =
        since?.let { ticking(((now - it) / 1000).toULong()) } ?: took?.takeIf { it >= NOTICED_MS }?.let { "Took ${lasted(it)}" }

    private companion object {
        /** A wait shorter goes unsaid once over: nothing was waited on. */
        const val NOTICED_MS = 100L
    }
}

/** `ms` as said once over: `0.4 s` and `9.9 s`, then as a clock ticks them. */
fun lasted(ms: Long): String =
    if (ms < 10_000) "${ms / 1000}.${ms % 1000 / 100} s" else ticking((ms / 1000).toULong())

/** The wait of a screen, `waiting` or not now, and `failed` if what it waited on did. */
@Composable
fun rememberWait(waiting: Boolean, failed: Boolean = false): Wait {
    val wait = remember { Wait() }
    // Once each time `waiting` or `failed` changes, before what reads it composes.
    remember(waiting, failed) { wait.turn(waiting, SystemClock.elapsedRealtime(), failed) }
    return wait
}

/** The wait of the screen shown, for the parts all its steps share. */
val LocalWait = compositionLocalOf<Wait?> { null }

/** Said while the work goes on without the screen: leaving it loses nothing. */
const val LEAVE_SCREEN = "You can leave this screen"

/**
 * What a wait shows, a line each, in order: the `stage` it is in, if the
 * caller knows one, the seconds, and that the screen may be left.
 */
internal fun waitLines(stage: String?, seconds: String, leave: Boolean): List<String> =
    listOfNotNull(stage, seconds, LEAVE_SCREEN.takeIf { leave })

/**
 * What is waited on, in one place: while it lasts, a spinner with the
 * `stage` it is in (only one the code knows), the seconds ticking, and,
 * `leave`, that the screen may be left because the work goes on without
 * it. With neither, just the seconds, softly. Once over, how long it took.
 * Nothing before any wait. The view's `Waited` (parts.tsx) says the same.
 */
@Composable
fun Waited(
    wait: Wait? = LocalWait.current,
    modifier: Modifier = Modifier,
    center: Boolean = false,
    stage: String? = null,
    leave: Boolean = false,
) {
    wait ?: return
    val since = wait.since
    val now by produceState(SystemClock.elapsedRealtime(), since) {
        while (since != null) {
            delay(1000 - (SystemClock.elapsedRealtime() - since) % 1000)
            value = SystemClock.elapsedRealtime()
        }
    }
    val says = wait.says(maxOf(now, since ?: 0L)) ?: return
    val colors = MaterialTheme.colorScheme
    val align = if (center) TextAlign.Center else null
    if (since == null || (stage == null && !leave)) {
        Text(
            says,
            modifier = modifier.testTag("elapsed"),
            style = MaterialTheme.typography.bodySmall,
            color = colors.onSurfaceVariant,
            textAlign = align,
        )
        return
    }
    Row(modifier.testTag("waiting"), verticalAlignment = Alignment.CenterVertically) {
        CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, trackColor = colors.outlineVariant)
        Column(Modifier.padding(start = 12.dp)) {
            for (line in waitLines(stage, says, leave)) {
                Text(
                    line,
                    modifier = if (line == says) Modifier.testTag("elapsed") else Modifier,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                    textAlign = align,
                )
            }
        }
    }
}
