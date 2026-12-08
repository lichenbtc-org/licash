package org.licash.wallet.ui

import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.ContextWrapper
import android.nfc.NfcAdapter
import android.nfc.cardemulation.CardEmulation
import android.nfc.tech.IsoDep
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.delay
import org.licash.core.BearerItem
import org.licash.core.BearerStatus
import org.licash.wallet.AppLog
import org.licash.wallet.Engine
import org.licash.wallet.TapService
import org.licash.wallet.Type4Tag
import org.licash.wallet.ndefRead
import org.licash.wallet.ndefUri

/** How long a note is presented to be tapped, at most: then shown only. */
private const val PRESENTED_MS = 5 * 60 * 1000L

/** How often, and for how long, the hubs are asked whether a note read was taken. */
private const val TAKEN_EVERY_MS = 5_000L
private const val TAKEN_FOR_MS = 60_000L

/**
 * The waiting bearer note `item`, shown, presented to a phone held against
 * this one, if tapping is turned on and the phone has NFC: while the app is
 * in sight, for [PRESENTED_MS] at most or until read once ([Type4Tag]).
 * Once read, the hubs are asked for a minute whether it was taken, and it
 * says so. The note is as safe as its code: whoever reads it can take it.
 */
@Composable
fun PresentedNote(engine: Engine, item: BearerItem) {
    val text = item.text
    if (!engine.prefs.tapToSend || text == null) return
    val context = LocalContext.current
    val activity = remember(context) { context.activity() }
    val inSight by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val nfc = remember(context) { NfcAdapter.getDefaultAdapter(context) }
    val until = remember(item.id) { SystemClock.elapsedRealtime() + PRESENTED_MS }
    var expired by remember(item.id) { mutableStateOf(false) }
    var read by remember(item.id) { mutableStateOf(false) }
    var taken by remember(item.id) { mutableStateOf(false) }
    val live = nfc != null && item.state == BearerStatus.WAITING &&
        inSight.isAtLeast(Lifecycle.State.STARTED) && !expired && !read
    LaunchedEffect(item.id, live) {
        if (live) {
            delay(maxOf(0L, until - SystemClock.elapsedRealtime()))
            expired = true
        }
    }
    DisposableEffect(item.id, live) {
        if (!live || nfc == null) return@DisposableEffect onDispose {}
        val main = Handler(Looper.getMainLooper())
        // Read on the NFC service's thread.
        TapService.presented = Type4Tag(ndefUri(text)) { main.post { read = true } }
        // This service answers first while the note is shown, whatever else the phone has for the tap.
        val service = activity?.let { ComponentName(it, TapService::class.java) }
        if (activity != null && service != null) {
            runCatching { CardEmulation.getInstance(nfc).setPreferredService(activity, service) }
                .onFailure { AppLog.info("tap: not preferred (${it.javaClass.simpleName})") }
        }
        onDispose {
            TapService.presented = null
            if (activity != null) runCatching { CardEmulation.getInstance(nfc).unsetPreferredService(activity) }
        }
    }
    // Read: asked of the hubs now and then whether it was taken, for a minute; a failed ask says nothing.
    LaunchedEffect(item.id, read) {
        if (!read) return@LaunchedEffect
        val stop = SystemClock.elapsedRealtime() + TAKEN_FOR_MS
        while (SystemClock.elapsedRealtime() < stop) {
            delay(TAKEN_EVERY_MS)
            val now = engine.checkBearers().getOrNull()?.find { it.id == item.id } ?: continue
            if (now.state != BearerStatus.WAITING) {
                taken = now.state == BearerStatus.CLAIMED
                return@LaunchedEffect
            }
        }
    }
    val said = when {
        nfc == null -> null
        taken -> "Taken"
        read -> "Read by the other phone. It's theirs once they take it."
        live -> if (nfc.isEnabled) "Or hold the phones together to hand it over" else "Turn NFC on to hand it over by tapping phones"
        else -> null
    }
    if (said != null) {
        Text(
            said,
            modifier = Modifier.padding(bottom = 12.dp).testTag("tap-hint"),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
    }
}

/**
 * Reading a sender's phone held against this one while `on` and in sight:
 * the text of the tag it presents ([ndefRead]), `read` on the main thread,
 * as a code scanned is.
 */
@Composable
fun TapReader(on: Boolean, read: (String) -> Unit) {
    val context = LocalContext.current
    val activity = remember(context) { context.activity() } ?: return
    val inSight by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val reading = on && inSight.isAtLeast(Lifecycle.State.RESUMED)
    val latest by rememberUpdatedState(read)
    DisposableEffect(reading, activity) {
        val nfc = NfcAdapter.getDefaultAdapter(activity)
        if (!reading || nfc == null) return@DisposableEffect onDispose {}
        val main = Handler(Looper.getMainLooper())
        val flags = NfcAdapter.FLAG_READER_NFC_A or NfcAdapter.FLAG_READER_NFC_B or
            NfcAdapter.FLAG_READER_SKIP_NDEF_CHECK or NfcAdapter.FLAG_READER_NO_PLATFORM_SOUNDS
        runCatching {
            nfc.enableReaderMode(activity, { tag ->
                val text = runCatching {
                    IsoDep.get(tag)?.use { dep ->
                        dep.connect()
                        dep.timeout = 2_000
                        ndefRead(dep::transceive)
                    }
                }.onFailure { AppLog.info("tap: not read (${it.javaClass.simpleName})") }.getOrNull()
                text?.let { main.post { latest(it) } }
            }, flags, null)
        }.onFailure { AppLog.warn("tap: no reader", it) }
        onDispose { runCatching { nfc.disableReaderMode(activity) } }
    }
}

private tailrec fun Context.activity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.activity()
    else -> null
}
