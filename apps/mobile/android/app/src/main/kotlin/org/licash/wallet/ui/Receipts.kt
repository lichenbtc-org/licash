package org.licash.wallet.ui

import android.content.ClipData
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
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
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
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
import org.licash.wallet.Attribution
import org.licash.wallet.Checked
import org.licash.wallet.DELIVERED_SAYS
import org.licash.wallet.Engine
import org.licash.wallet.HANDOVER_SAYS
import org.licash.wallet.INVOICE_IDENTITY_SAYS
import org.licash.wallet.INVOICE_SAYS
import org.licash.wallet.MAX_DESCRIPTION
import org.licash.wallet.NO_INVOICE_HUB
import org.licash.wallet.NO_SIGNATURE_HUB
import org.licash.wallet.PREVIEW_CHANGED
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
import org.licash.wallet.SIGNED_DESCRIPTION_SAYS
import org.licash.wallet.INVOICE_ONCE_SAYS
import org.licash.wallet.RECEIPT_ENTRY_GAP_MS
import org.licash.wallet.RECEIPT_POLL_MS
import org.licash.wallet.SyncGate
import org.licash.wallet.keepChecked
import org.licash.wallet.UNKNOWN_SAYS
import org.licash.wallet.acceptable
import org.licash.wallet.canAccept
import org.licash.wallet.canShareOffer
import org.licash.wallet.capacityRisk
import org.licash.wallet.explain
import org.licash.wallet.expiryWords
import org.licash.wallet.fitsQr
import org.licash.wallet.host
import org.licash.wallet.inspected
import org.licash.wallet.invoiceRequest
import org.licash.wallet.invoicing
import org.licash.wallet.lineStateWords
import org.licash.wallet.msat
import org.licash.wallet.needsInspect
import org.licash.wallet.notAcceptable
import org.licash.wallet.ordered
import org.licash.wallet.pastedReceipt
import org.licash.wallet.proofIdLabel
import org.licash.wallet.receiptsExport
import org.licash.wallet.reviewable
import org.licash.wallet.sendRequest
import org.licash.wallet.sharePaymentText
import org.licash.wallet.totalMsat

/**
 * The receipt lines the wallet keeps, one feed for the whole wallet so that what a
 * check found is not lost by moving between screens: read from what it holds at
 * once (`local`, nothing asked of a hub), laid over what the last check found, then
 * asked of the hubs (`sync`) once the gate allows or `force` says so. Nothing here
 * loops: what is shown changing does not ask again.
 */
@Stable
internal class ReceiptFeed {
    var lines by mutableStateOf<List<ReceiptLine>?>(null)
        private set
    var failure by mutableStateOf<String?>(null)
        private set
    var syncing by mutableStateOf(false)
        private set
    private val gate = SyncGate(RECEIPT_ENTRY_GAP_MS)
    private val turn = Mutex()

    /** Forgotten with the wallet: nothing of it stays for the next to see. */
    fun clear() {
        lines = null
        failure = null
    }

    suspend fun load(engine: Engine, sync: Boolean, force: Boolean = false) = turn.withLock {
        engine.receiptAction(ReceiptRequest.local(), changes = false).mapCatching { ReceiptAnswer.lines(it) }
            .onSuccess { lines = ordered(keepChecked(lines, it)); failure = null }
            .onFailure { failure = explain(it) }
        if (!sync || !gate.take(System.currentTimeMillis(), force)) return@withLock
        syncing = true
        engine.receiptAction(ReceiptRequest.sync()).mapCatching { ReceiptAnswer.lines(it) }
            .onSuccess { lines = ordered(it); failure = null }
            .onFailure { failure = explain(it) }
        syncing = false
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

/** Look again at once, by hand or after an action that changed a line: the hubs asked whatever the gate says. */
internal suspend fun refreshReceipts(engine: Engine) = feedOf(engine).load(engine, sync = true, force = true)

@Composable
private fun hubsOf(engine: Engine) = produceState<Result<List<ReceiptHub>>?>(null, engine) {
    value = engine.receiptAction(ReceiptRequest.hubs(), changes = false).mapCatching(ReceiptAnswer::hubs)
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

@Composable
private fun AttributionSays(kind: Attribution) {
    Quiet("${kind.title}. ${kind.says}", "attribution-${kind.name.lowercase()}")
}

@Composable
private fun HubChoice(hubs: List<ReceiptHub>, chosen: ReceiptHub?, choose: (ReceiptHub) -> Unit) {
    if (hubs.size < 2) {
        hubs.firstOrNull()?.let { Line("Hub", host(it.url), tag = "receipt-hub") }
        return
    }
    Segmented(hubs.map { host(it.url) }, hubs.indexOf(chosen).coerceAtLeast(0), Modifier.fillMaxWidth()) { choose(hubs[it]) }
    Spacer(Modifier.height(12.dp))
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
            QrCode(text, description = "Receipt code")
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

/**
 * Receive > Licash > Invoice: an invoice with a signed receipt, for an amount and
 * what it is for, at a hub that issues them, shown as a QR code to copy or share.
 * Made by the main identity only: said under the form, whichever identity the
 * payment code shows.
 */
@Composable
internal fun InvoiceMaker(engine: Engine) {
    val scope = rememberCoroutineScope()
    val hubs by hubsOf(engine)
    var chosen by remember { mutableStateOf<ReceiptHub?>(null) }
    var amount by rememberSaveable { mutableStateOf<Long?>(null) }
    var words by rememberSaveable { mutableStateOf("") }
    var made by remember { mutableStateOf<ReceiptIssued?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().testTag("receipt-invoice")) {
        val loaded = hubs
        val issuing = loaded?.getOrNull()?.let(::invoicing)
        loaded?.exceptionOrNull()?.let { Trouble("Couldn't ask your hubs", explain(it), "receipts-hubs-failed") }
        if (issuing == null) {
            if (loaded == null) Quiet("Asking…")
            return@Column
        }
        made?.let { issued ->
            Column(Modifier.testTag("invoice-made")) {
                Handing(issued.text, "invoice-text")
                Quiet(INVOICE_SAYS, center = true)
                Quiet("Expires at ${expiryWords(issued.expiry)}.", center = true)
                AttributionSays(Attribution.INVOICE)
                BigButton("Done", Modifier.fillMaxWidth().testTag("invoice-done"), quiet = true) {
                    made = null
                    amount = null
                    words = ""
                }
            }
            return@Column
        }
        val hub = chosen?.takeIf { it in issuing } ?: issuing.firstOrNull()
        if (issuing.isEmpty()) Quiet(NO_INVOICE_HUB, "receipts-blocked") else HubChoice(issuing, hub) { chosen = it }
        AmountField(amount, { amount = it }, Modifier.padding(vertical = 8.dp))
        Field(words, "What it is for (up to $MAX_DESCRIPTION UTF-8 bytes)", "invoice-description") { words = it }
        val checked = invoiceRequest(hub, amount, words)
        if ((amount != null || words.isNotEmpty()) && checked is Checked.No && issuing.isNotEmpty()) Quiet(checked.why, "invoice-why")
        failure?.let { Trouble("Couldn't make the invoice", it, "invoice-failed") }
        BigButton("Create invoice", Modifier.fillMaxWidth().testTag("invoice-make"), enabled = checked is Checked.Ok, busy = busy) {
            if (checked !is Checked.Ok) return@BigButton
            busy = true
            failure = null
            scope.launch {
                engine.receiptAction(checked.request).mapCatching(ReceiptAnswer::invoice).fold(
                    { made = it },
                    { failure = explain(it) },
                )
                busy = false
            }
        }
        Quiet(INVOICE_IDENTITY_SAYS, "invoice-identity")
    }
}

/** What an action done leaves to show. */
private sealed interface Done {
    data class Handed(val handover: ReceiptHandover, val attribution: Attribution) : Done
    data object Accepted : Done
}

@Composable
private fun Finished(done: Done, leave: () -> Unit) {
    Column(Modifier.fillMaxWidth().testTag("receipt-result"), horizontalAlignment = Alignment.CenterHorizontally) {
        when (done) {
            is Done.Handed -> {
                Text("Locked", style = MaterialTheme.typography.titleLarge)
                Quiet("Expires at ${expiryWords(done.handover.expiry)}", center = true)
                if (done.handover.delivered) {
                    Quiet(DELIVERED_SAYS, "handover-delivered", center = true)
                    More("Show the text anyway") { Handing(done.handover.text, "handover-text") }
                } else {
                    Handing(done.handover.text, "handover-text")
                    Quiet(HANDOVER_SAYS, "handover-share", center = true)
                }
                Line("Lock", done.handover.id, tag = "handover-id")
                AttributionSays(done.attribution)
            }
            Done.Accepted -> {
                Text("Accepted", style = MaterialTheme.typography.titleLarge)
                Quiet("Accepted. Your signature is now revealed to the payer.", "accepted", center = true)
            }
        }
        Spacer(Modifier.height(12.dp))
        BigButton("Done", Modifier.fillMaxWidth().testTag("receipt-done"), quiet = true, onClick = leave)
    }
}

/**
 * A payment that locks funds, previewed first: what it costs, what it locks and
 * until when, then one tap, "Confirm payment", that holds the payment to exactly
 * that. Refused at a new price, it asks the preview again; it is never paid at
 * another price, nor as an ordinary payment.
 */
@Composable
private fun LockReview(
    engine: Engine,
    act: ReceiptAct,
    preview: String,
    pay: (ReceiptPreview) -> String,
    description: String,
    to: String?,
    attribution: Attribution,
    cancel: () -> Unit,
    finish: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var again by remember { mutableIntStateOf(0) }
    var failure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var done by remember { mutableStateOf<Done?>(null) }
    val previewed by produceState<Result<ReceiptPreview>?>(null, preview, again) {
        value = null
        value = engine.receiptAction(preview, changes = false).mapCatching(ReceiptAnswer::preview)
    }
    done?.let { return Finished(it, finish) }
    Column(Modifier.fillMaxWidth().testTag("receipt-review")) {
        val shown = previewed
        val ready = shown?.getOrNull()
        if (shown == null) Quiet("Getting the price…", "receipt-previewing")
        shown?.exceptionOrNull()?.let { Trouble("Couldn't get the price", explain(it), "receipt-preview-failed") }
        if (ready != null) {
            Line("Amount", msat(ready.amountMsat), tag = "confirm-amount")
            Line("Fee", msat(ready.feeMsat), tag = "confirm-fee")
            Line("Total", msat(totalMsat(ready)), tag = "confirm-total")
            Line("Locked", msat(ready.lockedMsat), tag = "confirm-locked")
            Line("Expires", expiryWords(ready.expiry), tag = "confirm-expiry")
        }
        Line("For", description.ifEmpty { "No description" }, tag = "confirm-description")
        to?.let { Line("To", shortCode(it), tag = "confirm-to") }
        ready?.let { Line("Hub", host(it.url), tag = "confirm-hub") }
        AttributionSays(attribution)
        if (act == ReceiptAct.PAY) Trouble("Pay once", INVOICE_ONCE_SAYS, "invoice-once")
        if (ready != null) {
            Trouble("Funds locked", capacityRisk(act, ready.lockedMsat, ready.url, ready.expiry), "confirm-risk")
        }
        failure?.let { Trouble("Couldn't go through", it, "confirm-failed") }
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
                        refreshReceipts(engine)
                        done = Done.Handed(it, attribution)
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

/** Require signed receipt, asked on a payment to a static Licash code, with the description the recipient signs. */
@Composable
internal fun RequireReceipt(on: Boolean, set: (Boolean) -> Unit, description: String, setDescription: (String) -> Unit) {
    Column(Modifier.fillMaxWidth()) {
        Box(Modifier.testTag("require-receipt")) {
            Toggle("Require signed receipt", on, sub = "Off by default", means = REQUIRE_RECEIPT_SAYS, set = set)
        }
        if (on) {
            Spacer(Modifier.height(8.dp))
            Field(description, "What it is for (up to $MAX_DESCRIPTION UTF-8 bytes)", "signed-description") { setDescription(it) }
            Quiet(SIGNED_DESCRIPTION_SAYS, "signed-says")
        }
    }
}

/** What a payment to a static Licash code under a receipt is, to review in a sheet over its form. */
internal data class SignedPayment(val url: String, val code: String, val amountMsat: ULong, val description: String)

/** Review and confirm a payment to a static code with a signed receipt: previewed, never sent as an ordinary payment. */
@Composable
internal fun SignedSend(engine: Engine, payment: SignedPayment, close: () -> Unit, leave: () -> Unit) {
    val hubs by hubsOf(engine)
    Sheet("Send with a receipt?", dismiss = close) {
        val loaded = hubs
        val hub = loaded?.getOrNull()?.firstOrNull { it.url == payment.url }
        val checked = sendRequest(hub, payment.code, payment.amountMsat.toLong(), payment.description)
        when {
            loaded == null -> Quiet("Asking…")
            loaded.isFailure -> Trouble("Couldn't ask your hubs", explain(loaded.exceptionOrNull()!!), "receipts-hubs-failed")
            checked is Checked.No -> {
                Trouble("Can't send with a receipt", checked.why, "receipt-blocked")
                BigButton("Close", Modifier.fillMaxWidth().testTag("confirm-cancel"), quiet = true, onClick = close)
            }
            else -> LockReview(
                engine,
                ReceiptAct.SEND,
                ReceiptRequest.preview(payment.url, payment.code, payment.amountMsat, payment.description),
                { ReceiptRequest.send(payment.url, payment.code, payment.amountMsat, payment.description, it) },
                payment.description,
                payment.code,
                Attribution.OFFER,
                cancel = close,
                finish = leave,
            )
        }
    }
}

/** What an offer to accept says, and the tap that accepts it, once the hub says it is pending. */
@Composable
private fun OfferReview(engine: Engine, text: String, terms: ReceiptTerms, notNow: () -> Unit, accepted: () -> Unit) {
    val scope = rememberCoroutineScope()
    var failure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var done by remember { mutableStateOf(false) }
    if (done) return Finished(Done.Accepted, accepted)
    Column(Modifier.fillMaxWidth().testTag("receipt-offer")) {
        Line("Amount", msat(terms.amountMsat), tag = "offer-amount")
        Line("For", terms.description.ifEmpty { "No description" }, tag = "offer-description")
        Line("Hub", host(terms.url), tag = "offer-hub")
        Line("Expires", expiryWords(terms.expiry), tag = "offer-expiry")
        terms.state?.let { Line("State", lineStateWords(stateLine(terms)), tag = "offer-state") }
        AttributionSays(terms.attribution)
        (terms.protection ?: if (terms.state == "unknown") UNKNOWN_SAYS else capacityRisk(ReceiptAct.ACCEPT, terms.amountMsat, terms.url, terms.expiry).takeIf { acceptable(terms) })?.let {
            Trouble(if (acceptable(terms)) "Capacity risk" else "Can't accept it now", it, "accept-protection")
        }
        failure?.let { Trouble("Couldn't accept", it, "accept-failed") }
        if (acceptable(terms)) {
            BigButton("Accept payment", Modifier.fillMaxWidth().testTag("receipt-accept"), enabled = !busy, busy = busy) {
                failure = null
                busy = true
                scope.launch {
                    engine.receiptAction(ReceiptRequest.accept(text)).mapCatching { ReceiptAnswer.accepted(it) }.fold(
                        {
                            refreshReceipts(engine)
                            done = true
                        },
                        { failure = explain(it) },
                    )
                    busy = false
                }
            }
            Spacer(Modifier.height(8.dp))
            Quiet("Leave it alone to ignore it: it expires.", "receipt-ignore")
        } else {
            Quiet(notAcceptable(terms), "accept-blocked")
        }
        BigButton("Not now", Modifier.fillMaxWidth().testTag("receipt-not-now"), enabled = !busy, quiet = true, onClick = notNow)
    }
}

private fun stateLine(terms: ReceiptTerms): ReceiptLine =
    ReceiptLine("", "", true, terms.amountMsat, terms.description, terms.expiry, terms.state.orEmpty(), terms.attribution, null)

/** A receipt checked on this device: what it says and whose, to compare. Nothing here pays or accepts. */
@Composable
private fun ProofView(p: ReceiptProof, close: () -> Unit) {
    Column(Modifier.fillMaxWidth().testTag("receipt-proof")) {
        Quiet("The recipient's signature checks out on this device.")
        Line("Amount", msat(p.amountMsat), tag = "proof-amount")
        Line("For", p.description.ifEmpty { "No description" }, tag = "proof-description")
        Line("Keyset", p.url, tag = "proof-hub")
        Line(proofIdLabel(p.attribution), p.id, tag = "proof-id")
        Line("Expires", expiryWords(p.expiry), tag = "proof-expiry")
        Quiet("Signed by this recipient. Compare it with who you meant to pay: a valid signature from someone else is not your recipient's.")
        Line("Recipient", p.recipient, tag = "proof-recipient")
        AttributionSays(p.attribution)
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
                is ReceiptRead.Proof -> {
                    Text("Receipt verified", style = MaterialTheme.typography.titleLarge, modifier = Modifier.testTag("receipt-verify"))
                    Spacer(Modifier.height(8.dp))
                    ProofView(what.proof, leave)
                }
                is ReceiptRead.Terms -> if (what.terms.invoice) {
                    Text("Review invoice", style = MaterialTheme.typography.titleLarge, modifier = Modifier.testTag("receipt-invoice-review"))
                    Spacer(Modifier.height(8.dp))
                    LockReview(
                        engine,
                        ReceiptAct.PAY,
                        ReceiptRequest.preview(text),
                        { ReceiptRequest.pay(text, it) },
                        what.terms.description,
                        null,
                        what.terms.attribution,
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
private fun Inspected(engine: Engine, line: ReceiptLine, content: @Composable (ReceiptLine, String?) -> Unit) {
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
        !checked -> Quiet("Checking where it stands…", "receipt-checking")
        else -> content(current, protection)
    }
}

/** Accepting a line, in a sheet: its terms read from its own text, then reviewed. */
@Composable
private fun AcceptSheet(engine: Engine, line: ReceiptLine, close: () -> Unit) {
    val read by produceState<Result<ReceiptTerms>?>(null, line.text) {
        value = engine.receiptAction(ReceiptRequest.inspect(line.text), changes = false).mapCatching(ReceiptAnswer::inspect)
            .mapCatching { (it as? ReceiptRead.Terms)?.terms ?: throw IllegalStateException("This is a receipt, not a payment to accept.") }
    }
    Sheet("Accept this payment?", dismiss = close) {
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
        Line("Receipt", lineStateWords(line), tag = "receipt-state")
        Inspected(engine, line) { now, protection ->
            Line("Receipt state", lineStateWords(now), tag = "receipt-state-now")
            if (now.incoming && now.state == "unknown") {
                Trouble("Can't accept it now", protection ?: UNKNOWN_SAYS, "receipt-unavailable")
            }
            AttributionSays(now.attribution)
            if (canAccept(now)) {
                BigButton("Accept payment", Modifier.fillMaxWidth().testTag("receipt-accept"), onClick = { accepting = true })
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

/** A line of receipts standing alone in Activity, as its payment has no line of the wallet's own: its icon, what it is, its state and amount. */
@Composable
internal fun ReceiptRow(line: ReceiptLine, now: Long, open: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val under = line.state == "pending" || line.state == "refunding"
    val tint = if (line.state == "failed") colors.error else if (under) colors.onSurfaceVariant else colors.primary
    Row(
        Modifier.fillMaxWidth().clickable(onClick = open).heightIn(min = 64.dp).padding(horizontal = 4.dp, vertical = 8.dp).testTag("receipt-line"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Surface(Modifier.size(40.dp), shape = CircleShape, color = tint.copy(alpha = 0.14f)) {
            Box(contentAlignment = Alignment.Center) {
                Icon(if (line.incoming) Glyphs.down else Glyphs.up, contentDescription = null, Modifier.size(20.dp), tint = tint)
            }
        }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(
                if (line.incoming) "Payment to accept" else "Sent with a receipt",
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (line.description.isNotEmpty()) {
                Text(
                    line.description,
                    modifier = Modifier.testTag("row-memo"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                lineStateWords(line),
                modifier = Modifier.testTag(if (under) "pending" else "receipt-row-state"),
                style = MaterialTheme.typography.bodySmall,
                color = if (under) colors.tertiary else colors.onSurfaceVariant,
            )
        }
        Spacer(Modifier.width(12.dp))
        Text(
            withFraction("${if (line.incoming) "+" else "−"}${msat(line.amountMsat)}"),
            style = Amounts,
            color = if (under) colors.onSurfaceVariant else colors.onSurface,
        )
    }
}

/** A line of receipts alone, opened: what can be done with it. */
@Composable
internal fun ReceiptSheet(engine: Engine, line: ReceiptLine, close: () -> Unit) {
    Sheet(if (line.incoming) "Payment to accept" else "Sent with a receipt", dismiss = close) {
        Line("Amount", msat(line.amountMsat), tag = "receipt-amount")
        Line("For", line.description.ifEmpty { "No description" }, tag = "receipt-description")
        Line("Expires", expiryWords(line.expiry), tag = "receipt-expiry")
        ReceiptActions(engine, line, close)
        Spacer(Modifier.height(16.dp))
    }
}

/**
 * Payments waiting to be accepted, to review: a card on Home and Receive, only while one
 * is, opening them one by one. Nothing is accepted from the card itself.
 */
@Composable
internal fun IncomingReview(engine: Engine, feed: ReceiptFeed) {
    val waiting = feed.lines.orEmpty().filter(::reviewable)
    var listing by remember { mutableStateOf(false) }
    var picked by remember { mutableStateOf<ReceiptLine?>(null) }
    picked?.let { line -> AcceptSheet(engine, line) { picked = null; listing = false } }
    if (listing && picked == null) {
        Sheet("Payments to review", dismiss = { listing = false }) {
            waiting.forEach { line ->
                Entry(
                    msat(line.amountMsat),
                    sub = line.description.ifEmpty { "No description" },
                    tag = "receipt-incoming-line",
                ) { picked = line }
            }
            Spacer(Modifier.height(16.dp))
        }
    }
    if (waiting.isEmpty()) return
    StepCard(
        StepWords(
            if (waiting.size == 1) "A payment to review" else "${waiting.size} payments to review",
            "Accept to give the payer your signed receipt",
            "Review",
        ),
        Glyphs.down,
        "receipt-incoming",
    ) { if (waiting.size == 1) picked = waiting.first() else listing = true }
}

/**
 * Verify a receipt, in Activity: its text pasted or scanned, read by the core and
 * shown with its recipient. A text that is not a receipt is not paid or accepted from here.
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
    Sheet("Verify a receipt", dismiss = close) {
        val verified = proof
        if (verified != null) {
            ProofView(verified, close)
            return@Sheet
        }
        Column(Modifier.fillMaxWidth().testTag("receipt-verify")) {
            Quiet("Paste or scan a signed receipt (licash-proof:) to check it on this device.")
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
 * Under Activity: verify a receipt, export the signed receipts kept, and look
 * for receipts again by hand. Quiet rows, not a page of their own.
 */
@Composable
internal fun ReceiptTools(engine: Engine, feed: ReceiptFeed) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var verifying by remember { mutableStateOf(false) }
    if (verifying) VerifyReceipt(engine) { verifying = false }
    val export = feed.lines?.let(::receiptsExport)
    Column(Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
        Entry("Verify a receipt", sub = "Check a signed receipt on this device", tag = "receipt-verify") { verifying = true }
        export?.let {
            Entry("Export receipts", sub = "Keep every signed receipt as text", tag = "receipts-export") {
                context.startActivity(sharePaymentText(it))
            }
        }
        feed.failure?.let { Trouble("Couldn't list your receipts", it, "receipts-list-failed") }
        Entry(
            if (feed.syncing) "Checking receipts…" else "Check receipts again",
            tag = "receipts-refresh",
            onClick = if (feed.syncing) null else ({ scope.launch { refreshReceipts(engine) } }),
        )
    }
}
