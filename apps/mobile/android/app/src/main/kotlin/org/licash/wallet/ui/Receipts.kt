package org.licash.wallet.ui

import android.content.ClipData
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.licash.wallet.Checked
import org.licash.wallet.DELIVERED_SAYS
import org.licash.wallet.Engine
import org.licash.wallet.HANDOVER_SAYS
import org.licash.wallet.HELD_ONCE_SAYS
import org.licash.wallet.HELD_SAYS
import org.licash.wallet.INVOICE_ONCE_SAYS
import org.licash.wallet.IssuedInvoice
import org.licash.wallet.MAX_DESCRIPTION
import org.licash.wallet.NO_INVOICE_HUB
import org.licash.wallet.ONE_TIME_SAYS
import org.licash.wallet.PREVIEW_CHANGED
import org.licash.wallet.RECEIPT_ENTRY_GAP_MS
import org.licash.wallet.RECEIPT_POLL_MS
import org.licash.wallet.REQUIRE_RECEIPT_SAYS
import org.licash.wallet.ReceiptAct
import org.licash.wallet.ReceiptAnswer
import org.licash.wallet.ReceiptHandover
import org.licash.wallet.ReceiptHub
import org.licash.wallet.ReceiptIssued
import org.licash.wallet.ReceiptLine
import org.licash.wallet.ReceiptPreview
import org.licash.wallet.ReceiptProof
import org.licash.wallet.ReceiptRead
import org.licash.wallet.ReceiptRequest
import org.licash.wallet.ReceiptTerms
import org.licash.wallet.SyncGate
import org.licash.wallet.acceptable
import org.licash.wallet.canAccept
import org.licash.wallet.canShareOffer
import org.licash.wallet.explain
import org.licash.wallet.expiresWords
import org.licash.wallet.fitsQr
import org.licash.wallet.receiptQr
import org.licash.wallet.heightAt
import org.licash.wallet.host
import org.licash.wallet.inspected
import org.licash.wallet.invoiceRequest
import org.licash.wallet.invoicing
import org.licash.wallet.keepChecked
import org.licash.wallet.leftWords
import org.licash.wallet.lineStateWords
import org.licash.wallet.msat
import org.licash.wallet.needsInspect
import org.licash.wallet.notReadyWords
import org.licash.wallet.notSaid
import org.licash.wallet.notAcceptable
import org.licash.wallet.ordered
import org.licash.wallet.pastedReceipt
import org.licash.wallet.proofIdLabel
import org.licash.wallet.receiptNote
import org.licash.wallet.receiptTitle
import org.licash.wallet.receiptsExport
import org.licash.wallet.refundWords
import org.licash.wallet.reviewable
import org.licash.wallet.sendRequest
import org.licash.wallet.sharePaymentText
import org.licash.wallet.totalMsat
import org.licash.wallet.unsaid
import org.licash.wallet.untilWords

/**
 * The receipt lines the wallet keeps, and the invoices it issued, one feed for the
 * whole wallet so that what a check found is not lost by moving between screens:
 * read from what it holds at once (`local`, nothing asked of a hub), laid over what
 * the last check found, then asked of the hubs (`sync`) once the gate allows or
 * `force` says so. Nothing here loops: what is shown changing does not ask again.
 */
@Stable
internal class ReceiptFeed {
    var lines by mutableStateOf<List<ReceiptLine>?>(null)
        private set
    var invoices by mutableStateOf<List<IssuedInvoice>>(emptyList())
        private set
    var failure by mutableStateOf<String?>(null)
        private set
    var syncing by mutableStateOf(false)
        private set

    /** The chain height last said of each hub this session, by its URL: where the wallet's own is not known yet. */
    var said by mutableStateOf<Map<String, ULong>>(emptyMap())
        private set
    private val gate = SyncGate(RECEIPT_ENTRY_GAP_MS)
    private val turn = Mutex()

    /** Forgotten with the wallet: nothing of it stays for the next to see. */
    fun clear() {
        lines = null
        invoices = emptyList()
        failure = null
        said = emptyMap()
    }

    fun see(url: String, height: ULong?) {
        if (height != null) said = said + (url to height)
    }

    suspend fun load(engine: Engine, sync: Boolean, force: Boolean = false) = turn.withLock {
        engine.receiptAction(ReceiptRequest.local(), changes = false).mapCatching { ReceiptAnswer.lines(it) }
            .onSuccess { lines = ordered(keepChecked(lines, it)); failure = null }
            .onFailure { failure = explain(it) }
        readInvoices(engine)
        if (!sync || !gate.take(System.currentTimeMillis(), force)) return@withLock
        syncing = true
        engine.receiptAction(ReceiptRequest.sync(accept = true)).mapCatching { ReceiptAnswer.lines(it) }
            .onSuccess { lines = ordered(it); failure = null }
            .onFailure { failure = explain(it) }
        readInvoices(engine)
        learnHeight(engine)
        syncing = false
    }

    /** Where the chain stands, as each hub said, while the wallet does not know itself: no time can be said without it. */
    private suspend fun learnHeight(engine: Engine) {
        if (engine.ui.value.chain.height > 0) return
        engine.receiptAction(ReceiptRequest.hubs(), changes = false).mapCatching(ReceiptAnswer::hubs)
            .onSuccess { hubs -> hubs.forEach { see(it.url, it.height) } }
    }

    /** The invoices as the core holds them: one it cannot list leaves those shown as they are. */
    private suspend fun readInvoices(engine: Engine) {
        engine.receiptAction(ReceiptRequest.invoices(), changes = false).mapCatching(ReceiptAnswer::invoices)
            .onSuccess { invoices = it }
    }
}

private val feeds = java.util.WeakHashMap<Engine, ReceiptFeed>()

private fun feedOf(engine: Engine): ReceiptFeed = feeds.getOrPut(engine) { ReceiptFeed() }

/**
 * The wallet's feed, read as the screen opens and asked of the hubs if the gate
 * allows. With `poll`, again every [RECEIPT_POLL_MS] while the screen is in
 * the foreground (its lifecycle started), so a payment that arrives while it
 * stays open shows; never in the background, nor with no wallet open.
 */
@Composable
internal fun rememberReceiptFeed(engine: Engine, sync: Boolean = true, poll: Boolean = false): ReceiptFeed {
    val feed = remember(engine) { feedOf(engine) }
    val ui by engine.ui.collectAsState()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(feed, sync, poll, ui.wallet) {
        if (!ui.wallet) return@LaunchedEffect feed.clear()
        if (!poll) return@LaunchedEffect feed.load(engine, sync)
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                feed.load(engine, sync = true)
                delay(RECEIPT_POLL_MS)
            }
        }
    }
    return feed
}

/** What a receipt answer said of the chain's height at the hub at `url`, kept for the times receipts are said by. */
internal fun Engine.sees(url: String, height: ULong?) = feedOf(this).see(url, height)

/** Look again at once, after an action that changed a line: the hubs asked whatever the gate says. */
internal suspend fun refreshReceipts(engine: Engine) = feedOf(engine).load(engine, sync = true, force = true)

/**
 * When a block `expiry` comes at the hub at `url`, said as time from the
 * wallet's `own` height, else from what that hub `said`, never as a block
 * unless neither is known.
 */
@Stable
internal class Expiry(private val own: Int, private val said: Map<String, ULong>, private val blockSecs: UInt) {
    fun until(expiry: ULong, url: String?): String = untilWords(expiry, heightAt(own, said[url]), blockSecs)

    fun left(expiry: ULong, url: String?): String? = leftWords(expiry, heightAt(own, said[url]), blockSecs)

    /** [until] of a payment that comes back then, saying so where only its hub's word tells when. */
    fun refund(expiry: ULong, url: String): String = refundWords(until(expiry, url), own)
}

@Composable
internal fun rememberExpiry(engine: Engine): Expiry {
    val ui by engine.ui.collectAsState()
    return Expiry(ui.chain.height, feedOf(engine).said, LocalBlockSeconds.current)
}

@Composable
internal fun hubsOf(engine: Engine) = produceState<Result<List<ReceiptHub>>?>(null, engine) {
    value = engine.receiptAction(ReceiptRequest.hubs(), changes = false).mapCatching(ReceiptAnswer::hubs)
        .onSuccess { hubs -> hubs.forEach { engine.sees(it.url, it.height) } }
}

@Composable
private fun Trouble(title: String, why: String, tag: String) {
    Column(Modifier.fillMaxWidth().testTag(tag)) {
        Text(title, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.error)
        Text(why, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
        Spacer(Modifier.height(12.dp))
    }
}

@Composable
private fun Quiet(text: String, tag: String? = null, center: Boolean = false) {
    Text(
        text,
        modifier = Modifier.fillMaxWidth().then(if (tag != null) Modifier.testTag(tag) else Modifier),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = if (center) TextAlign.Center else TextAlign.Start,
    )
    Spacer(Modifier.height(8.dp))
}

/** A muted line with an (i) after it, for what is worth saying once. */
@Composable
private fun QuietInfo(text: String, title: String, says: String, tag: String) {
    Row(Modifier.fillMaxWidth().testTag(tag), verticalAlignment = Alignment.CenterVertically) {
        Text(
            text,
            Modifier.weight(1f),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Info(title, says)
    }
}

/** What a receipt is of, as the head of a review: the amount big, what it is for under it. */
@Composable
private fun ReceiptHead(amountMsat: ULong, description: String, amountTag: String, forTag: String) {
    Column(Modifier.fillMaxWidth().padding(vertical = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(figureFraction(msat(amountMsat)), modifier = Modifier.testTag(amountTag), style = Heading)
        Text(
            description.ifEmpty { "No description" },
            modifier = Modifier.padding(top = 4.dp).testTag(forTag),
            style = MaterialTheme.typography.bodyLarge,
            textAlign = TextAlign.Center,
        )
    }
}

@Composable
private fun Field(value: String, label: String, tag: String, lines: Int = 1, keyboard: KeyboardType = KeyboardType.Text, set: (String) -> Unit) {
    OutlinedTextField(
        value = value,
        onValueChange = set,
        modifier = Modifier.fillMaxWidth().testTag(tag),
        minLines = lines,
        maxLines = if (lines > 1) lines + 2 else 1,
        label = { Text(label) },
        keyboardOptions = KeyboardOptions(keyboardType = keyboard),
        shape = RoundedCornerShape(14.dp),
    )
    Spacer(Modifier.height(12.dp))
}

/** What is to be shown to someone: a QR code if it fits one, and its text to copy or share. */
@Composable
private fun Handing(text: String, tag: String) {
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var copied by remember(text) { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        if (fitsQr(text)) {
            QrCode(receiptQr(text), description = "Receipt code")
        } else {
            Quiet("Too long for a QR code: copy or share it.", center = true)
        }
        Spacer(Modifier.height(12.dp))
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            BigButton(if (copied) "Copied" else "Copy", Modifier.weight(1f).testTag("$tag-copy"), quiet = true) {
                scope.launch {
                    clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("Receipt", text)))
                    copied = true
                }
            }
            BigButton("Share", Modifier.weight(1f).testTag("$tag-share"), quiet = true) {
                context.startActivity(sharePaymentText(text))
            }
        }
        Spacer(Modifier.height(12.dp))
    }
}

/** An invoice made: what it asks, its QR code to copy or share, and when it expires. */
@Composable
private fun IssuedInvoiceView(text: String, amountMsat: ULong, description: String, expires: String, textTag: String) {
    ReceiptHead(amountMsat, description, "invoice-amount-made", "invoice-for-made")
    Handing(text, textTag)
    Quiet(expiresWords(expires), "invoice-expiry", center = true)
}

private class MadeInvoice(val issued: ReceiptIssued, val amountMsat: ULong, val description: String, val url: String)

/**
 * Receive > Other > Invoice: an invoice with a signed receipt, for an amount and
 * what it is for, at a hub that issues them, shown as a QR code to copy or share.
 * The form can be filled at once: the hubs are asked behind it, and Create waits
 * on them. Paid at the usual address, or at an identity of its own with One-time identity.
 */
@Composable
internal fun InvoiceMaker(engine: Engine, done: () -> Unit) {
    val scope = rememberCoroutineScope()
    val expiry = rememberExpiry(engine)
    val hubs by hubsOf(engine)
    var chosen by remember { mutableStateOf<ReceiptHub?>(null) }
    var amount by rememberSaveable { mutableStateOf<Long?>(null) }
    var words by rememberSaveable { mutableStateOf("") }
    var oneTime by rememberSaveable { mutableStateOf(false) }
    var made by remember { mutableStateOf<MadeInvoice?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().testTag("receipt-invoice")) {
        made?.let { invoice ->
            Column(Modifier.fillMaxWidth().testTag("invoice-made"), horizontalAlignment = Alignment.CenterHorizontally) {
                IssuedInvoiceView(
                    invoice.issued.text,
                    invoice.amountMsat,
                    invoice.description,
                    expiry.until(invoice.issued.expiry, invoice.url),
                    "invoice-text",
                )
                BigButton("Done", Modifier.fillMaxWidth().testTag("invoice-done"), onClick = done)
                Spacer(Modifier.height(8.dp))
                BigButton("New invoice", Modifier.fillMaxWidth().testTag("invoice-new"), quiet = true) {
                    made = null
                    amount = null
                    words = ""
                }
            }
            return@Column
        }
        val loaded = hubs
        val issuing = loaded?.getOrNull()?.let(::invoicing)
        val hub = issuing?.let { chosen?.takeIf { it in issuing } ?: issuing.firstOrNull() }
        AmountField(amount, { amount = it }, Modifier.padding(vertical = 8.dp))
        Field(words, "For", "invoice-description") { words = it.take(MAX_DESCRIPTION) }
        Toggle("One-time identity", oneTime, means = ONE_TIME_SAYS) { oneTime = it }
        if (issuing != null && issuing.size > 1) {
            Spacer(Modifier.height(8.dp))
            Segmented(issuing.map { host(it.url) }, issuing.indexOf(hub).coerceAtLeast(0), Modifier.fillMaxWidth().testTag("receipt-hub")) {
                chosen = issuing[it]
            }
        }
        val checked = invoiceRequest(hub, amount, words, oneTime)
        loaded?.exceptionOrNull()?.let { Trouble("Couldn't ask your hubs", explain(it), "receipts-hubs-failed") }
        if (issuing != null && issuing.isEmpty()) Problem(NO_INVOICE_HUB, modifier = Modifier.testTag("receipts-blocked"))
        if (checked is Checked.No && checked.why != NO_INVOICE_HUB && !unsaid(checked.why)) {
            Problem(checked.why, modifier = Modifier.testTag("invoice-why"))
        }
        failure?.let { Trouble("Couldn't make the invoice", it, "invoice-failed") }
        Spacer(Modifier.height(8.dp))
        BigButton(
            "Create invoice",
            Modifier.fillMaxWidth().testTag("invoice-make"),
            enabled = checked is Checked.Ok,
            busy = busy || loaded == null,
        ) {
            if (checked !is Checked.Ok) return@BigButton
            busy = true
            failure = null
            scope.launch {
                engine.receiptAction(checked.request).mapCatching(ReceiptAnswer::invoice).fold(
                    {
                        engine.sees(checked.url, it.height)
                        made = MadeInvoice(it, checked.amountMsat, checked.description, checked.url)
                        refreshReceipts(engine)
                    },
                    { failure = explain(it) },
                )
                busy = false
            }
        }
    }
}

/** What an action done leaves to show. */
private sealed interface Done {
    data class Handed(val handover: ReceiptHandover, val url: String) : Done
    data object Accepted : Done
}

@Composable
private fun Finished(done: Done, expiry: Expiry, leave: () -> Unit) {
    Column(Modifier.fillMaxWidth().testTag("receipt-result"), horizontalAlignment = Alignment.CenterHorizontally) {
        when (done) {
            is Done.Handed -> {
                Text("Locked", style = MaterialTheme.typography.titleLarge)
                Quiet(expiresWords(expiry.until(done.handover.expiry, done.url)), center = true)
                if (done.handover.delivered) {
                    Quiet(DELIVERED_SAYS, "handover-delivered", center = true)
                } else {
                    Handing(done.handover.text, "handover-text")
                    Quiet(HANDOVER_SAYS, "handover-share", center = true)
                }
                More("Details") {
                    ProofRow("Lock ID", done.handover.id, "handover-id")
                    if (done.handover.delivered) Handing(done.handover.text, "handover-text")
                }
            }
            Done.Accepted -> {
                Text("Accepted", style = MaterialTheme.typography.titleLarge)
                Quiet("Your signature is now revealed to the payer.", "accepted", center = true)
            }
        }
        Spacer(Modifier.height(12.dp))
        BigButton("Done", Modifier.fillMaxWidth().testTag("receipt-done"), quiet = true, onClick = leave)
    }
}

/**
 * A payment that locks funds, previewed first: what it costs and until when it is
 * held, then one tap, "Confirm payment", that holds the payment to exactly that.
 * Refused at a new price, it asks the preview again; it is never paid at another
 * price, nor as an ordinary payment.
 */
@Composable
private fun LockReview(
    engine: Engine,
    act: ReceiptAct,
    preview: String,
    pay: (ReceiptPreview) -> String,
    amountMsat: ULong,
    description: String,
    to: String?,
    cancel: () -> Unit,
    finish: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val expiry = rememberExpiry(engine)
    val ui by engine.ui.collectAsState()
    var again by remember { mutableIntStateOf(0) }
    var failure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var done by remember { mutableStateOf<Done?>(null) }
    val previewed by produceState<Result<ReceiptPreview>?>(null, preview, again) {
        value = null
        value = engine.receiptAction(preview, changes = false).mapCatching(ReceiptAnswer::preview)
            .onSuccess { engine.sees(it.url, it.height) }
    }
    done?.let { return Finished(it, expiry, finish) }
    Column(Modifier.fillMaxWidth().testTag("receipt-review")) {
        if (act == ReceiptAct.PAY) {
            Text("Review invoice", style = MaterialTheme.typography.titleLarge, modifier = Modifier.testTag("receipt-invoice-review"))
            Spacer(Modifier.height(8.dp))
        }
        val shown = previewed
        val ready = shown?.getOrNull()
        ReceiptHead(amountMsat, description, "confirm-amount", "confirm-description")
        Group("") {
            to?.let { Line("To", shortCode(it), tag = "confirm-to") }
            if (ready != null && ui.hubs.size > 1) Line("Hub", host(ready.url), tag = "confirm-hub")
            if (ready != null) {
                Line("Fee", msat(ready.feeMsat), tag = "confirm-fee")
                Line("Total", msat(totalMsat(ready)), tag = "confirm-total")
                if (ready.lockedMsat != totalMsat(ready)) Line("Held", msat(ready.lockedMsat), tag = "confirm-locked")
                Line("Refund if not accepted", expiry.refund(ready.expiry, ready.url), tag = "confirm-expiry")
            }
        }
        Spacer(Modifier.height(8.dp))
        if (shown == null) Quiet("Getting the price…", "receipt-previewing")
        shown?.exceptionOrNull()?.let { Trouble("Couldn't get the price", explain(it), "receipt-preview-failed") }
        if (act == ReceiptAct.PAY) {
            QuietInfo(HELD_ONCE_SAYS, "Pay once", INVOICE_ONCE_SAYS, "invoice-once")
        } else {
            Quiet(HELD_SAYS, "held-says")
        }
        failure?.let { Trouble("Couldn't go through", it, "confirm-failed") }
        Spacer(Modifier.height(8.dp))
        BigButton(
            "Confirm payment",
            Modifier.fillMaxWidth().testTag("receipt-confirm"),
            enabled = ready != null && !busy,
            busy = busy,
        ) {
            val limits = ready ?: return@BigButton
            failure = null
            busy = true
            scope.launch {
                engine.receiptAction(pay(limits)).mapCatching { ReceiptAnswer.handover(it) }.fold(
                    {
                        done = Done.Handed(it, limits.url)
                        refreshReceipts(engine)
                    },
                    {
                        failure = explain(it) + " " + PREVIEW_CHANGED
                        again += 1
                    },
                )
                busy = false
            }
        }
        Spacer(Modifier.height(8.dp))
        BigButton("Cancel", Modifier.fillMaxWidth().testTag("confirm-cancel"), enabled = !busy, quiet = true, onClick = cancel)
    }
}

/**
 * Require signed receipt, asked on a payment to a static Licash code: always
 * there, off and saying why in a few words where the payment can't carry one.
 * Once on, the text the recipient signs takes the place of the note.
 */
@Composable
internal fun RequireReceipt(
    on: Boolean,
    set: (Boolean) -> Unit,
    reason: String?,
    description: String,
    setDescription: (String) -> Unit,
) {
    Column(Modifier.fillMaxWidth()) {
        Box(Modifier.testTag("require-receipt")) {
            Toggle("Require signed receipt", on, sub = reason, means = REQUIRE_RECEIPT_SAYS, enabled = on || reason == null, set = set)
        }
        if (on) {
            Spacer(Modifier.height(8.dp))
            Field(description, "For", "signed-description") { setDescription(it.take(MAX_DESCRIPTION)) }
        }
    }
}

/** What a payment to a static Licash code under a receipt is, to review in a sheet over its form. */
internal data class SignedPayment(val hub: ReceiptHub, val code: String, val amountMsat: ULong, val description: String)

/** Review and confirm a payment to a static code with a signed receipt: previewed, never sent as an ordinary payment. */
@Composable
internal fun SignedSend(engine: Engine, payment: SignedPayment, close: () -> Unit, leave: () -> Unit) {
    Sheet("Send with a receipt?", dismiss = close) {
        val hub = payment.hub
        val checked = sendRequest(hub, payment.code, payment.amountMsat.toLong(), payment.description)
        when {
            checked is Checked.No -> {
                Trouble("Can't send with a receipt", checked.why, "receipt-blocked")
                BigButton("Close", Modifier.fillMaxWidth().testTag("confirm-cancel"), quiet = true, onClick = close)
            }
            else -> LockReview(
                engine,
                ReceiptAct.SEND,
                ReceiptRequest.preview(hub.url, payment.code, payment.amountMsat, payment.description),
                { ReceiptRequest.send(hub.url, payment.code, payment.amountMsat, payment.description, it) },
                payment.amountMsat,
                payment.description,
                payment.code,
                cancel = close,
                finish = leave,
            )
        }
    }
}

/**
 * What an offer to accept says, and the tap that accepts it, once the hub says it
 * is pending: the core's note of what accepting leaves unprotected only where it
 * gives one.
 */
@Composable
private fun OfferReview(engine: Engine, text: String, first: ReceiptTerms, notNow: () -> Unit, accepted: () -> Unit) {
    val scope = rememberCoroutineScope()
    var terms by remember(first) { mutableStateOf(first) }
    var checking by remember { mutableStateOf(false) }
    val expiry = rememberExpiry(engine)
    var failure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var done by remember { mutableStateOf(false) }
    if (done) return Finished(Done.Accepted, expiry, accepted)
    val can = acceptable(terms)
    Column(Modifier.fillMaxWidth().testTag("receipt-offer")) {
        ReceiptHead(terms.amountMsat, terms.description, "offer-amount", "offer-description")
        Group("") {
            Line("From hub", host(terms.url), tag = "offer-hub")
            Line("Expires", expiry.until(terms.expiry, terms.url), tag = "offer-expiry")
        }
        Spacer(Modifier.height(8.dp))
        if (can) {
            terms.protection?.let { Quiet(it, "accept-protection") }
        } else {
            Quiet(if (notSaid(terms.state)) notReadyWords(terms.protection) else notAcceptable(terms), "accept-blocked")
        }
        failure?.let { Trouble("Couldn't accept", it, "accept-failed") }
        if (can) {
            BigButton("Accept", Modifier.fillMaxWidth().testTag("receipt-accept"), enabled = !busy, busy = busy) {
                failure = null
                busy = true
                scope.launch {
                    engine.receiptAction(ReceiptRequest.accept(text)).mapCatching { ReceiptAnswer.accepted(it) }.fold(
                        {
                            done = true
                            refreshReceipts(engine)
                        },
                        { failure = explain(it) },
                    )
                    busy = false
                }
            }
            Spacer(Modifier.height(8.dp))
        } else if (notSaid(terms.state)) {
            BigButton("Check again", Modifier.fillMaxWidth().testTag("receipt-recheck"), enabled = !checking, busy = checking) {
                checking = true
                failure = null
                scope.launch {
                    engine.receiptAction(ReceiptRequest.inspect(text), changes = false).mapCatching(ReceiptAnswer::inspect).fold(
                        { read ->
                            engine.sees(read.url, read.height)
                            (read as? ReceiptRead.Terms)?.let { terms = it.terms }
                        },
                        { failure = explain(it) },
                    )
                    checking = false
                }
            }
            Spacer(Modifier.height(8.dp))
        }
        BigButton("Not now", Modifier.fillMaxWidth().testTag("receipt-not-now"), enabled = !busy && !checking, quiet = true, onClick = notNow)
    }
}

/** A fact of a receipt, left-aligned: its name small over what it is. */
@Composable
private fun ProofRow(label: String, value: String, tag: String) {
    Column(Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
        Text(label, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(withFraction(value), modifier = Modifier.testTag(tag), style = MaterialTheme.typography.bodyLarge)
    }
}

/** Who signed a receipt, short, with its whole to copy and compare with who was meant. */
@Composable
private fun SignedBy(recipient: String) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var copied by remember(recipient) { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text("Signed by", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(shortAddress(recipient), modifier = Modifier.testTag("proof-recipient"), style = MaterialTheme.typography.bodyLarge)
        }
        TextButton(
            onClick = {
                scope.launch {
                    clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("Signed by", recipient)))
                    copied = true
                }
            },
            modifier = Modifier.testTag("proof-recipient-copy"),
        ) { Text(if (copied) "Copied" else "Copy") }
    }
}

/** A receipt checked on this device: what it says and whose, to compare. Nothing here pays or accepts. */
@Composable
private fun ProofView(p: ReceiptProof, close: () -> Unit) {
    Column(Modifier.fillMaxWidth().testTag("receipt-proof")) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Default.CheckCircle, contentDescription = null, Modifier.size(28.dp), tint = MaterialTheme.colorScheme.primary)
            Spacer(Modifier.width(12.dp))
            Text("Valid receipt", style = MaterialTheme.typography.titleLarge)
        }
        Spacer(Modifier.height(8.dp))
        ReceiptHead(p.amountMsat, p.description, "proof-amount", "proof-description")
        SignedBy(p.recipient)
        Quiet(p.attribution.says, "attribution-${p.attribution.name.lowercase()}")
        More("Details") {
            ProofRow(proofIdLabel(p.attribution), p.id, "proof-id")
            ProofRow("Hub keyset", p.url, "proof-hub")
        }
        Spacer(Modifier.height(8.dp))
        BigButton("Close", Modifier.fillMaxWidth().testTag("proof-close"), quiet = true, onClick = close)
    }
}

/**
 * What Send does with a receipt's text, pasted or scanned: read by the core
 * (`inspect`), then an explicit review of what it is: an invoice to pay, a
 * payment offer to accept, or a receipt to verify. Nothing is done unasked.
 */
@Composable
internal fun ReceiptReview(engine: Engine, text: String, leave: () -> Unit) {
    val read by produceState<Result<ReceiptRead>?>(null, text) {
        value = engine.receiptAction(ReceiptRequest.inspect(text), changes = false).mapCatching(ReceiptAnswer::inspect)
            .onSuccess { engine.sees(it.url, it.height) }
    }
    val found = read
    Column(Modifier.fillMaxWidth().padding(top = 16.dp)) {
        when {
            found == null -> Quiet("Reading…")
            found.isFailure -> {
                Trouble("Couldn't read it", explain(found.exceptionOrNull()!!), "receipt-read-failed")
                BigButton("Back", Modifier.fillMaxWidth().testTag("receipt-back"), quiet = true, onClick = leave)
            }
            else -> when (val what = found.getOrThrow()) {
                is ReceiptRead.Proof -> ProofView(what.proof, leave)
                is ReceiptRead.Terms -> if (what.terms.invoice) {
                    LockReview(
                        engine,
                        ReceiptAct.PAY,
                        ReceiptRequest.preview(text),
                        { ReceiptRequest.pay(text, it) },
                        what.terms.amountMsat,
                        what.terms.description,
                        null,
                        cancel = leave,
                        finish = leave,
                    )
                } else {
                    Text("Payment offer", style = MaterialTheme.typography.titleLarge, modifier = Modifier.testTag("receipt-offer-review"))
                    Spacer(Modifier.height(8.dp))
                    OfferReview(engine, text, what.terms, notNow = leave, accepted = leave)
                }
            }
        }
    }
}

/**
 * A line, from where it is shown, read again by the hub if what is kept of it is old
 * or says nothing, before any action: its state as the hub says now, or why not.
 */
@Composable
private fun Inspected(engine: Engine, line: ReceiptLine, content: @Composable (ReceiptLine, String?, () -> Unit) -> Unit) {
    var current by remember(line) { mutableStateOf(line) }
    var protection by remember(line) { mutableStateOf<String?>(null) }
    var checked by remember(line) { mutableStateOf(!needsInspect(line)) }
    var failure by remember(line) { mutableStateOf<String?>(null) }
    var again by remember(line) { mutableIntStateOf(0) }
    LaunchedEffect(line, again) {
        if (!needsInspect(line)) return@LaunchedEffect
        failure = null
        engine.receiptAction(ReceiptRequest.inspect(line.text), changes = false).mapCatching(ReceiptAnswer::inspect).fold(
            { read ->
                engine.sees(read.url, read.height)
                (read as? ReceiptRead.Terms)?.let {
                    current = inspected(line, it.terms)
                    protection = it.terms.protection
                }
                checked = true
            },
            { failure = explain(it) },
        )
    }
    when {
        failure != null -> {
            Trouble("Couldn't check where it stands", failure!!, "receipt-check-failed")
            BigButton("Check again", Modifier.fillMaxWidth().testTag("receipt-recheck"), quiet = true) { again += 1 }
        }
        !checked -> Quiet("Checking…", "receipt-checking")
        else -> content(current, protection) {
            checked = false
            again += 1
        }
    }
}

/** Accepting a line, in a sheet: its terms read from its own text, then reviewed. */
@Composable
private fun AcceptSheet(engine: Engine, line: ReceiptLine, close: () -> Unit) {
    val read by produceState<Result<ReceiptTerms>?>(null, line.text) {
        value = engine.receiptAction(ReceiptRequest.inspect(line.text), changes = false).mapCatching(ReceiptAnswer::inspect)
            .onSuccess { engine.sees(it.url, it.height) }
            .mapCatching { (it as? ReceiptRead.Terms)?.terms ?: throw IllegalStateException("This is a receipt, not a payment to accept.") }
    }
    Sheet("Payment offer", dismiss = close) {
        val result = read
        val terms = result?.getOrNull()
        when {
            result == null -> Quiet("Asking…")
            terms == null -> {
                Trouble("Couldn't read it", explain(result.exceptionOrNull()!!), "accept-read-failed")
                BigButton("Close", Modifier.fillMaxWidth().testTag("accept-close"), quiet = true, onClick = close)
            }
            else -> OfferReview(engine, line.text, terms, notNow = close, accepted = close)
        }
    }
}

/**
 * What can be done with a line of receipts, in its detail: accept a payment waiting
 * for it or leave it, hand over its payment offer, show or share its receipt.
 */
@Composable
internal fun ReceiptActions(engine: Engine, line: ReceiptLine, leave: () -> Unit) {
    var accepting by remember { mutableStateOf(false) }
    if (accepting) AcceptSheet(engine, line, close = { accepting = false })
    Column(Modifier.fillMaxWidth().testTag("receipt-actions")) {
        Inspected(engine, line) { now, protection, recheck ->
            Line("Receipt", lineStateWords(now), tag = "receipt-state")
            if (now.incoming && now.state == "unknown") {
                Quiet(notReadyWords(protection), "receipt-unavailable")
                BigButton("Check again", Modifier.fillMaxWidth().testTag("receipt-recheck"), quiet = true, onClick = recheck)
                Spacer(Modifier.height(8.dp))
            }
            if (canAccept(now)) {
                BigButton("Accept", Modifier.fillMaxWidth().testTag("receipt-accept"), onClick = { accepting = true })
                Spacer(Modifier.height(8.dp))
                BigButton("Not now", Modifier.fillMaxWidth().testTag("receipt-not-now"), quiet = true, onClick = leave)
            }
            if (canShareOffer(now)) {
                More("Share payment offer") {
                    if (now.delivered) Quiet(DELIVERED_SAYS, "offer-delivered") else Quiet(HANDOVER_SAYS, "offer-undelivered")
                    Handing(now.text, "receipt-share-offer")
                }
            }
            now.receipt?.let { receipt ->
                More("View or share receipt") { Handing(receipt, "receipt-text-out") }
            }
        }
    }
}

/** The line of receipts that is the same payment as the activity of `id`, kept in the feed, with what can be done with it. */
@Composable
internal fun ReceiptDetail(engine: Engine, feed: ReceiptFeed, id: String, leave: () -> Unit) {
    val line = feed.lines?.firstOrNull { it.id.equals(id, ignoreCase = true) } ?: return
    Spacer(Modifier.height(16.dp))
    ReceiptActions(engine, line, leave)
}

/** The icon of a row of Activity: a tile of `tint`, the glyph of its direction in it. */
@Composable
private fun RowIcon(incoming: Boolean, tint: Color) {
    Surface(Modifier.size(40.dp), shape = CircleShape, color = tint.copy(alpha = 0.14f)) {
        Box(contentAlignment = Alignment.Center) {
            Icon(if (incoming) Glyphs.down else Glyphs.up, contentDescription = null, Modifier.size(20.dp), tint = tint)
        }
    }
}

/** A line of receipts standing alone in Activity, as its payment has no line of the wallet's own: what it is for, where it stands, its amount. */
@Composable
internal fun ReceiptRow(line: ReceiptLine, expiry: Expiry, open: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val under = line.state == "pending" || line.state == "refunding" || line.state == "unknown"
    val tint = when {
        line.state == "failed" -> colors.error
        under -> colors.onSurfaceVariant
        line.state == "paid" && line.incoming -> colors.primary
        else -> colors.onSurfaceVariant
    }
    Row(
        Modifier.fillMaxWidth().clickable(onClick = open).heightIn(min = 64.dp).padding(horizontal = 4.dp, vertical = 8.dp).testTag("receipt-line"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RowIcon(line.incoming, tint)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(receiptTitle(line), style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                receiptNote(line, expiry.until(line.expiry, line.url)),
                modifier = Modifier.testTag(if (under) "pending" else "receipt-row-state"),
                style = MaterialTheme.typography.bodySmall,
                color = if (under) colors.tertiary else colors.onSurfaceVariant,
            )
        }
        Spacer(Modifier.width(12.dp))
        Text(
            withFraction("${if (line.incoming) "+" else "−"}${msat(line.amountMsat)}"),
            style = Amounts,
            color = when {
                line.state == "failed" -> colors.error
                line.state == "paid" && line.incoming -> colors.primary
                line.state == "paid" -> colors.onSurface
                else -> colors.onSurfaceVariant
            },
        )
    }
}

/** An invoice this wallet issued: waiting for its payment, or expired. Open, it shows its QR code. */
@Composable
internal fun InvoiceRow(invoice: IssuedInvoice, expiry: Expiry, open: (() -> Unit)?) {
    val colors = MaterialTheme.colorScheme
    val waiting = invoice.state == "open"
    val left = expiry.left(invoice.expiry, invoice.url)
    Row(
        Modifier.fillMaxWidth().then(if (waiting && open != null) Modifier.clickable(onClick = open) else Modifier)
            .heightIn(min = 64.dp).padding(horizontal = 4.dp, vertical = 8.dp).testTag("activity-invoice"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RowIcon(true, colors.onSurfaceVariant)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(
                invoice.description?.takeIf { it.isNotEmpty() } ?: "Invoice",
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                if (waiting) "Waiting for payment" + (left?.let { " · $it" } ?: "") else "Expired",
                modifier = Modifier.testTag("row-invoice"),
                style = MaterialTheme.typography.bodySmall,
                color = colors.onSurfaceVariant,
            )
        }
        Spacer(Modifier.width(12.dp))
        Text(withFraction(msat(invoice.amountMsat)), style = Amounts, color = colors.onSurfaceVariant)
    }
}

/** An open invoice of this wallet, from its row in Activity: what it asks and how long, with its QR code to show again. */
@Composable
internal fun InvoiceSheet(invoice: IssuedInvoice, expiry: Expiry, close: () -> Unit) {
    Sheet("Invoice", dismiss = close) {
        Column(Modifier.fillMaxWidth().testTag("invoice-sheet"), horizontalAlignment = Alignment.CenterHorizontally) {
            ReceiptHead(invoice.amountMsat, invoice.description.orEmpty(), "invoice-sheet-amount", "invoice-sheet-for")
            invoice.text?.let { Handing(it, "invoice-sheet-text") }
            Quiet(expiresWords(expiry.until(invoice.expiry, invoice.url)), "invoice-sheet-expiry", center = true)
            BigButton("Close", Modifier.fillMaxWidth().testTag("invoice-sheet-close"), quiet = true, onClick = close)
        }
    }
}

/** A line of receipts alone, opened: what can be done with it. */
@Composable
internal fun ReceiptSheet(engine: Engine, line: ReceiptLine, close: () -> Unit) {
    val expiry = rememberExpiry(engine)
    Sheet(if (line.incoming) "Payment offer" else "Signed payment", dismiss = close) {
        Line("Amount", msat(line.amountMsat), tag = "receipt-amount")
        Line("For", line.description.ifEmpty { "No description" }, tag = "receipt-description")
        Line("Expires", expiry.until(line.expiry, line.url), tag = "receipt-expiry")
        ReceiptActions(engine, line, close)
        Spacer(Modifier.height(16.dp))
    }
}

/**
 * Payments waiting to be accepted, to review: a titled list on Home and Receive,
 * only while there are any, each opening its own review. Nothing is accepted
 * from the list itself.
 */
@Composable
internal fun IncomingReview(engine: Engine, feed: ReceiptFeed) {
    val waiting = feed.lines.orEmpty().filter(::reviewable)
    var picked by remember { mutableStateOf<ReceiptLine?>(null) }
    picked?.let { line -> AcceptSheet(engine, line) { picked = null } }
    if (waiting.isEmpty()) return
    Column(Modifier.fillMaxWidth().testTag("receipt-incoming")) {
        Group("To accept") {
            waiting.forEach { line ->
                Entry(
                    msat(line.amountMsat),
                    sub = line.description.ifEmpty { "No description" },
                    tag = "receipt-incoming-line",
                ) { picked = line }
            }
        }
    }
}

/**
 * Verify a receipt: its text pasted or scanned, read by the core and shown
 * with its recipient. A text that is not a receipt is not paid or accepted from here.
 */
@Composable
internal fun VerifyReceipt(engine: Engine, close: () -> Unit) {
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboard.current
    var text by rememberSaveable { mutableStateOf("") }
    var scanning by remember { mutableStateOf(false) }
    var cameraDenied by remember { mutableStateOf(false) }
    var proof by remember { mutableStateOf<ReceiptProof?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    val read: (String?) -> Unit = { typed ->
        if (typed != null) {
            failure = null
            scope.launch {
                engine.receiptAction(ReceiptRequest.inspect(typed), changes = false).mapCatching(ReceiptAnswer::inspect).fold(
                    {
                        engine.sees(it.url, it.height)
                        when (it) {
                            is ReceiptRead.Proof -> proof = it.proof
                            is ReceiptRead.Terms -> failure = "This is a payment, not a receipt. Pay or accept it from Send."
                        }
                    },
                    { failure = explain(it) },
                )
            }
        }
    }
    Sheet("Verify receipt", dismiss = close) {
        val verified = proof
        if (verified != null) {
            ProofView(verified, close)
            return@Sheet
        }
        Column(Modifier.fillMaxWidth().testTag("receipt-verify")) {
            Field(text, "Signed receipt", "receipt-text", lines = 4) { text = it }
            failure?.let { Trouble("Couldn't verify it", it, "receipt-read-failed") }
            BigButton("Verify", Modifier.fillMaxWidth().testTag("receipt-verify-go"), enabled = pastedReceipt(text) != null) {
                read(pastedReceipt(text))
            }
            Spacer(Modifier.height(8.dp))
            BigButton("Paste", Modifier.fillMaxWidth().testTag("receipt-paste"), quiet = true) {
                scope.launch {
                    val clip = clipboard.getClipEntry()?.clipData
                    clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()?.takeIf { it.isNotEmpty() }?.let { text = it }
                }
            }
            Spacer(Modifier.height(8.dp))
            BigButton(if (scanning) "Stop scanning" else "Scan a QR code", Modifier.fillMaxWidth().testTag("receipt-scan"), quiet = true) {
                cameraDenied = false
                scanning = !scanning
            }
            if (cameraDenied) Quiet(CAMERA_DENIED, "camera-denied", center = true)
            if (scanning) {
                Spacer(Modifier.height(12.dp))
                Scanner(
                    Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(24.dp)),
                    denied = { scanning = false; cameraDenied = true },
                ) {
                    scanning = false
                    text = it.trim()
                    read(pastedReceipt(it))
                }
            }
            Spacer(Modifier.height(16.dp))
        }
    }
}

/**
 * Activity's own receipt actions, as buttons of its top bar: check a receipt text
 * on its own, and save the signed receipts held as one text to share.
 */
@Composable
internal fun RowScope.ReceiptBarActions(engine: Engine, feed: ReceiptFeed) {
    val context = LocalContext.current
    var verifying by remember { mutableStateOf(false) }
    if (verifying) VerifyReceipt(engine) { verifying = false }
    val export = feed.lines?.let(::receiptsExport)
    IconButton(onClick = { verifying = true }, modifier = Modifier.testTag("receipt-verify-open")) {
        Icon(Icons.Default.Check, contentDescription = "Verify receipt")
    }
    IconButton(
        onClick = { export?.let { context.startActivity(sharePaymentText(it)) } },
        enabled = export != null,
        modifier = Modifier.testTag("receipts-export"),
    ) {
        Icon(Icons.Default.Share, contentDescription = "Export receipts")
    }
}

/** Why the hubs could not be asked for receipts, if they could not: a line under the list. */
@Composable
internal fun ReceiptsFailed(feed: ReceiptFeed) {
    feed.failure?.let { Trouble("Couldn't ask your hubs for receipts", it, "receipts-list-failed") }
}
