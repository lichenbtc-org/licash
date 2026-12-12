package org.licash.wallet.ui

import android.content.ClipData
import android.os.PersistableBundle
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.licash.core.BearerDropCode
import org.licash.core.BearerItem
import org.licash.core.BearerStatus
import org.licash.core.LicashException
import org.licash.core.State
import org.licash.core.ScanRead
import org.licash.core.bearerFrameMs
import org.licash.core.bearerFrames
import org.licash.wallet.AppLog
import org.licash.wallet.BEARER_CLAIMED
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.at
import org.licash.wallet.explain
import org.licash.wallet.feeAfter
import org.licash.wallet.host
import org.licash.wallet.msat
import org.licash.wallet.plain
import org.licash.wallet.sharePaymentText

/** What a bearer note is, said before one is made. */
internal const val BEARER_WARNING =
    "Whoever has this note can take the money. Until someone does, you can take it back. It never expires."

/** What a note on show says under its code. */
internal const val BEARER_SHOWN =
    "Whoever has it can take it. Until then, you can take it back."

/** A bearer note in words: where it stands, and why if it failed. */
internal fun bearerState(item: BearerItem): String = when (item.state) {
    BearerStatus.MAKING -> "Making"
    BearerStatus.WAITING -> "Waiting"
    BearerStatus.TAKING -> "Taking"
    BearerStatus.TAKEN_BACK -> "Taken back"
    BearerStatus.RECEIVED -> "Received"
    BearerStatus.CLAIMED -> "Claimed by someone"
    BearerStatus.FAILED -> item.reason?.takeIf { it.isNotBlank() }?.let { "Failed: ${plain(it)}" } ?: "Failed"
}

/** How long ago, `then` to `now` in seconds since 1970, as a span: `about 2 hours ago`. */
internal fun bearerAge(now: Long, then: Long): String {
    val minutes = maxOf(0L, now - then) / 60
    val hours = (minutes + 30) / 60
    val days = (minutes + 720) / 1440
    return when {
        minutes < 1 -> "just now"
        minutes < 60 -> "$minutes min ago"
        minutes < 24 * 60 -> if (hours == 1L) "about 1 hour ago" else "about $hours hours ago"
        days < 60 -> if (days == 1L) "1 day ago" else "$days days ago"
        days < 730 -> "about ${(days + 15) / 30} months ago"
        else -> "about ${(days + 182) / 365} years ago"
    }
}

/** What a note's row says under its amount: where it stands, and how long ago it was made or taken. */
internal fun bearerRow(item: BearerItem, now: Long): String = "${bearerState(item)} · ${bearerAge(now, item.createdAt)}"

/** What taking a note says when it was taken already, by `state` as the wallet knows it: none if it may still be. */
internal fun bearerTaken(state: BearerStatus?): String? = when (state) {
    BearerStatus.RECEIVED, BearerStatus.TAKEN_BACK -> "You already took this bearer note."
    BearerStatus.CLAIMED -> BEARER_CLAIMED
    else -> null
}

/** Whether taking a note costs all of it, as its `fee` says: nothing is left, so it is not offered. Unknown fee: no. */
internal fun bearerWorthless(amount: ULong, fee: ULong?): Boolean = fee != null && fee >= amount

/** What making a note says when taking it would cost all of it: it can still be made, and taken back. */
internal const val BEARER_UNTAKEABLE =
    "Taking it would cost all of it, so no one could take it. You could only take it back."

/** A fee in words: `None` if there is none. */
internal fun bearerFeeWords(fee: ULong): String = if (fee == 0uL) "None" else msat(fee)

/**
 * The button to take a note, its cost on it: `Take, 2 sat fee`. A hub not
 * used yet (`fee` unknown) is trusted by taking, said there.
 */
internal fun bearerTake(madeHere: Boolean, fee: ULong?): String {
    val take = if (madeHere) "Take back" else "Take"
    return when {
        fee == null -> "Add hub and ${take.lowercase()}"
        fee == 0uL -> take
        else -> "$take, ${msat(fee)} fee"
    }
}

/** The frame shown after `index` of `count` that make an animated code: round again after the last. */
internal fun nextFrame(index: Int, count: Int): Int = if (count <= 1) 0 else (index + 1) % count

/** How long, in ms, a frame shows, `ms` as the core says: never so short it cannot be read. */
internal fun frameDelay(ms: UInt): Long = maxOf(ms.toLong(), 50L)

/** What the camera makes of a frame of an animated code: read as any scan, more of it to read, all of it, or no note. */
internal sealed interface Reading {
    data object Plain : Reading
    data class Progress(val percent: Int) : Reading
    data class Whole(val text: String) : Reading
    data class Bad(val why: String) : Reading
}

internal fun reading(read: ScanRead): Reading = when (read) {
    ScanRead.NotAFrame -> Reading.Plain
    is ScanRead.Progress -> Reading.Progress(read.percent.toInt().coerceIn(0, 99))
    is ScanRead.Complete -> Reading.Whole(read.text)
    is ScanRead.Invalid -> Reading.Bad(plain(read.reason))
}

/** What is said while the frames of an animated code are read. */
internal fun readingWords(percent: Int): String = "Reading animated code, $percent%"

/**
 * The code of a bearer note `text`: still if it fits one, else its frames
 * in a loop, made ahead, the screen kept on while it shows.
 */
@Composable
internal fun BearerCode(text: String) {
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
    val frames by produceState<Result<List<ImageBitmap>>?>(null, text) {
        value = withContext(Dispatchers.Default) { runCatching { bearerFrames(text).map(::qrBitmap) } }
    }
    val shown = frames
    LaunchedEffect(shown) { shown?.exceptionOrNull()?.let { AppLog.warn("showing a bearer note as a code", it) } }
    var index by remember(text) { mutableIntStateOf(0) }
    val count = shown?.getOrNull()?.size ?: 0
    LaunchedEffect(text, count) {
        val ms = frameDelay(bearerFrameMs())
        while (count > 1) {
            delay(ms)
            index = nextFrame(index, count)
        }
    }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        when {
            shown == null -> Box(Modifier.size(280.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            shown.isFailure -> {
                Text(
                    "Can't draw this note as a code. Copy or share it instead.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                    textAlign = TextAlign.Center,
                )
            }
            else -> {
                val list = shown.getOrThrow()
                QrCode(list[index.coerceAtMost(list.lastIndex)], description = "Bearer note code", modifier = Modifier.testTag("bearer-code"))
                if (list.size > 1) {
                    Text(
                        "Animated: keep it in view until it is read",
                        modifier = Modifier.padding(top = 8.dp).testTag("bearer-animated"),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )
                }
            }
        }
    }
}

/** What a small code says to whoever shows it: it is as good as the note while the note waits. */
internal const val BEARER_DROP_WARNING =
    "Anyone with this code can take the money until it is taken. The note's own code, text and tap still work without relays."

/** What fetching a note by its small code tells the relays. */
internal const val BEARER_DROP_FETCH_TELLS =
    "Fetching asks these relays for the note, and tells them this device's address."

/** The relays a small code names, by host, each once: no scheme. */
internal fun bearerDropRelays(relays: List<String>): List<String> = relays.map(::host).distinct()

/** Until when the relays keep a note left on them, `expiresAt` in seconds since 1970. */
internal fun bearerDropKept(expiresAt: ULong): String = "Kept on relays until ${at(expiresAt.toLong())}"

/** Copy and Share of a bearer `text`, sensitive as it is money; `tag` names the buttons `tag-copy` and `tag-share`. */
@Composable
private fun CopyShare(text: String, tag: String) {
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var copied by remember(text) { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        BigButton(if (copied) "Copied" else "Copy", Modifier.weight(1f).testTag("$tag-copy"), quiet = true) {
            scope.launch {
                val clip = ClipData.newPlainText("Bearer note", text)
                clip.description.extras = PersistableBundle().apply {
                    putBoolean("android.content.extra.IS_SENSITIVE", true)
                }
                clipboard.setClipEntry(ClipEntry(clip))
                copied = true
            }
        }
        BigButton("Share", Modifier.weight(1f).testTag("$tag-share"), quiet = true) {
            context.startActivity(sharePaymentText(text))
        }
    }
}

/** The small code `code` of a note: its static code, its text, where it is kept and until when, and what it risks. */
@Composable
private fun BearerDrop(code: BearerDropCode, back: () -> Unit) {
    val bitmap by produceState<Result<ImageBitmap>?>(null, code.qr) {
        value = withContext(Dispatchers.Default) { runCatching { qrBitmap(code.qr) } }
    }
    val drawn = bitmap
    LaunchedEffect(drawn) { drawn?.exceptionOrNull()?.let { AppLog.warn("showing a small bearer code", it) } }
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        when {
            drawn == null -> Box(Modifier.size(280.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            drawn.isFailure -> Text(
                "Can't draw this code. Copy or share its text instead.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.error,
                textAlign = TextAlign.Center,
            )
            else -> QrCode(drawn.getOrThrow(), description = "Small bearer note code", modifier = Modifier.testTag("bearer-drop-code"))
        }
        Text(
            code.text,
            modifier = Modifier.padding(top = 16.dp).testTag("bearer-drop-text"),
            style = MaterialTheme.typography.bodySmall,
            color = muted,
            maxLines = 3,
            overflow = TextOverflow.Ellipsis,
        )
        Spacer(Modifier.height(12.dp))
        CopyShare(code.text, "bearer-drop")
        Text(
            bearerDropRelays(code.relays).joinToString(", "),
            modifier = Modifier.padding(top = 16.dp).testTag("bearer-drop-relays"),
            style = MaterialTheme.typography.bodyMedium,
            textAlign = TextAlign.Center,
        )
        Text(
            bearerDropKept(code.expiresAt),
            modifier = Modifier.testTag("bearer-drop-kept"),
            style = MaterialTheme.typography.bodyMedium,
            color = muted,
            textAlign = TextAlign.Center,
        )
        Text(
            BEARER_DROP_WARNING,
            modifier = Modifier.padding(top = 12.dp).testTag("bearer-drop-warning"),
            style = MaterialTheme.typography.bodyMedium,
            color = muted,
            textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(16.dp))
        BigButton("Back to the full note", Modifier.fillMaxWidth().testTag("bearer-drop-back"), quiet = true, onClick = back)
    }
}

/**
 * A bearer note of `amount` to hand over: its code, Copy and Share, then
 * `buttons`. The note is money: what is copied is marked sensitive. If
 * `drop` is given, a small code can be had instead, the note left, encrypted,
 * on relays: a failure is said in place, the note stays as it is.
 */
@Composable
internal fun BearerNote(
    text: String,
    amount: ULong,
    drop: (suspend () -> Result<BearerDropCode>)? = null,
    buttons: @Composable () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var code by remember(text) { mutableStateOf<BearerDropCode?>(null) }
    var leaving by remember(text) { mutableStateOf(false) }
    var failure by remember(text) { mutableStateOf<String?>(null) }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(16.dp))
        Text(msat(amount), modifier = Modifier.testTag("bearer-amount"), style = Heading)
        Spacer(Modifier.height(16.dp))
        val left = code
        if (left != null) {
            BearerDrop(left) { code = null }
        } else {
            BearerCode(text)
            Text(
                BEARER_SHOWN,
                modifier = Modifier.padding(top = 16.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            Spacer(Modifier.height(16.dp))
            CopyShare(text, "bearer")
            if (drop != null) {
                Spacer(Modifier.height(12.dp))
                BigButton("Small code", Modifier.fillMaxWidth().testTag("bearer-drop"), quiet = true, busy = leaving) {
                    failure = null
                    leaving = true
                    scope.launch {
                        drop().fold({ code = it }, { failure = explain(it) })
                        leaving = false
                    }
                }
                failure?.let {
                    Text(
                        it,
                        modifier = Modifier.padding(top = 8.dp).testTag("bearer-drop-error"),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                        textAlign = TextAlign.Center,
                    )
                }
            }
        }
        Spacer(Modifier.height(12.dp))
        buttons()
    }
}

/** What the core's detail of a bearer note's line says once it was taken back (`BEARER_TAKEN_BACK`). */
private const val TAKEN_BACK_DETAIL = "taken back"

/** Where a bearer note stands, in a word, on its line of the history: Waiting, Taken, Taken back. */
internal fun bearerLineState(state: State, detail: String): String = when (state) {
    State.PENDING -> "Waiting"
    State.FAILED -> "Failed"
    else -> if (detail == TAKEN_BACK_DETAIL) "Taken back" else "Taken"
}

/**
 * A bearer note waiting, opened from its line of the history, `id` its id:
 * its code to hand over, and taking it back, as asked. The hubs are asked
 * on opening whether it was taken (offline, what the wallet knows stays).
 * Once it is not waiting any more, what became of it.
 */
@Composable
fun Bearers(engine: Engine, ui: Ui, id: String, back: () -> Unit) {
    val scope = rememberCoroutineScope()
    var items by remember { mutableStateOf<List<BearerItem>>(emptyList()) }
    var checking by remember { mutableStateOf(false) }
    var said by remember { mutableStateOf<String?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var recovering by remember { mutableStateOf(false) }
    var taking by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val check: () -> Unit = {
        if (!checking) {
            checking = true
            scope.launch {
                engine.checkBearers().fold(
                    { items = it; failure = null },
                    { failure = "Couldn't ask the hubs: ${explain(it)}" },
                )
                checking = false
            }
        }
    }
    // What the wallet knows, again when its history changes: a round may find one taken.
    LaunchedEffect(ui.history) { engine.bearers().onSuccess { items = it } }
    LaunchedEffect(Unit) { check() }
    val item = items.find { it.id == id }
    val note = item?.takeIf { it.state == BearerStatus.WAITING }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp)) {
        TopBar("Bearer note", back)
        said?.let {
            Text(
                it,
                modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp).testTag("bearer-said"),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.primary,
            )
        }
        failure?.let { Problem(it, error = false) }
        val text = note?.text
        if (note != null && text != null) {
            BearerNote(text, note.amountMsat, drop = { engine.bearerDrop(note.id) }) {
                PresentedNote(engine, note)
                BigButton("Take back", Modifier.fillMaxWidth().testTag("bearer-take-back"), danger = true) {
                    error = null
                    taking = true
                }
            }
        } else if (item != null || !checking) {
            // Not waiting any more: said, with the way out.
            Spacer(Modifier.height(32.dp))
            if (said == null) {
                item?.let {
                    Text(
                        msat(it.amountMsat),
                        modifier = Modifier.fillMaxWidth().testTag("bearer-gone-amount"),
                        style = MaterialTheme.typography.headlineMedium,
                        textAlign = TextAlign.Center,
                    )
                }
                Text(
                    item?.let { bearerRow(it, System.currentTimeMillis() / 1000) } ?: "No longer waiting",
                    modifier = Modifier.fillMaxWidth().testTag("bearer-gone"),
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            Spacer(Modifier.height(24.dp))
            BigButton("Done", Modifier.fillMaxWidth().testTag("done"), quiet = true, onClick = back)
        }
        Spacer(Modifier.height(48.dp))
    }
    if (taking && note != null) {
        Sheet("Take it back?", dismiss = { taking = false }, dismissable = !recovering) {
            Say("You get ${msat(note.amountMsat)} back, less the hub's fee. Whoever has the note can no longer take it.")
            BigButton(
                "Take back",
                Modifier.fillMaxWidth().testTag("bearer-confirm"),
                danger = true,
                busy = recovering,
            ) {
                recovering = true
                error = null
                scope.launch {
                    engine.recoverBearer(note.id).fold(
                        {
                            said = "Taken back ${msat(it.amountMsat)}${feeAfter(it.feeMsat)}"
                            taking = false
                        },
                        {
                            if (it is LicashException.BearerClaimed) {
                                said = BEARER_CLAIMED
                                taking = false
                                check()
                            } else {
                                error = explain(it)
                            }
                        },
                    )
                    recovering = false
                }
            }
            error?.let { Problem(it) }
        }
    }
}
