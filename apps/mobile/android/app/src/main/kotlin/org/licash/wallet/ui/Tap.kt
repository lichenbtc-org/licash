package org.licash.wallet.ui

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.nfc.NfcAdapter
import android.nfc.tech.IsoDep
import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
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
import org.licash.core.LicashException
import org.licash.wallet.AppLog
import org.licash.wallet.Engine
import org.licash.wallet.TapServer
import org.licash.wallet.TapService
import org.licash.wallet.TapSession
import org.licash.wallet.TapStatus
import org.licash.wallet.Tapped
import org.licash.wallet.bleReady
import org.licash.wallet.tapOffer
import org.licash.wallet.tapRead
import org.licash.wallet.tapped
import org.licash.wallet.msat

/** How long a code is presented to be tapped, at most: then shown only. */
private const val PRESENTED_MS = 5 * 60 * 1000L

/**
 * `code`, shown, presented to a payer's phone held against this one, while
 * the app is in sight, for [PRESENTED_MS] at most or until paid: over NFC,
 * with a session in which Bluetooth hands the payment over (Android 12 or
 * later), taken at once and said `taken`, in words and as its line of
 * the history. Without Bluetooth the payment comes as for a code scanned.
 */
@Composable
fun Presented(engine: Engine, code: String, taken: (String, org.licash.core.Activity) -> Unit) {
    val context = LocalContext.current
    val inSight by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val nfc = remember { NfcAdapter.getDefaultAdapter(context) }
    var over by remember(code) { mutableStateOf(false) }
    val live = nfc != null && inSight.isAtLeast(Lifecycle.State.STARTED) && !over
    val scope = rememberCoroutineScope()
    val said by rememberUpdatedState(taken)
    LaunchedEffect(code, live) {
        if (live) {
            delay(PRESENTED_MS)
            over = true
        }
    }
    DisposableEffect(code, live) {
        if (!live) return@DisposableEffect onDispose {}
        val session = TapSession.fresh().takeIf { bleReady(context) }
        // Android 12 or later only ([bleReady]): its Bluetooth permissions need no location.
        val server = if (session != null) {
            TapServer(
                context,
                session,
                scope,
                take = { json ->
                    engine.receive(json, false).fold(
                        {
                            said("Received ${msat(it.amountMsat)}", it)
                            TapStatus.TAKEN
                        },
                        { e ->
                            val already = (e as? LicashException.Invalid)?.reason?.contains("received already") == true
                            if (already) TapStatus.ALREADY else TapStatus.FAILED
                        },
                    )
                },
                done = { over = true },
            ).also { it.start() }
        } else {
            null
        }
        TapService.presented = tapOffer(code, session).toByteArray()
        onDispose {
            TapService.presented = null
            server?.stop()
        }
    }
    if (live) {
        Text(
            if (nfc?.isEnabled == true) "Or hold the phones together to pay" else "Turn NFC on to be paid by tapping phones",
            modifier = Modifier.padding(top = 8.dp).testTag("tap-hint"),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
    }
}

/**
 * Reading a payee's phone held against this one while `on` and in sight:
 * what it presents, `read` on the main thread, as a code scanned is.
 */
@Composable
fun TapReader(on: Boolean, read: (Tapped) -> Unit) {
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
                val offer = runCatching {
                    IsoDep.get(tag)?.use { dep ->
                        dep.connect()
                        dep.timeout = 2_000
                        tapRead(dep::transceive)
                    }
                }.onFailure { AppLog.info("tap: not read (${it.javaClass.simpleName})") }.getOrNull()
                offer?.let(::tapped)?.let { main.post { latest(it) } }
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
