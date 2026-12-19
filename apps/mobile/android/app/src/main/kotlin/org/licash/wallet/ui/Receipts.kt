package org.licash.wallet.ui

import android.content.ClipData
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.licash.wallet.Attribution
import org.licash.wallet.DELIVERED_SAYS
import org.licash.wallet.Engine
import org.licash.wallet.HANDOVER_SAYS
import org.licash.wallet.INVOICE_SAYS
import org.licash.wallet.MAX_DESCRIPTION
import org.licash.wallet.NO_INVOICE_HUB
import org.licash.wallet.NO_SIGNATURE_HUB
import org.licash.wallet.ReceiptAct
import org.licash.wallet.ReceiptAnswer
import org.licash.wallet.ReceiptHandover
import org.licash.wallet.ReceiptHub
import org.licash.wallet.ReceiptIssued
import org.licash.wallet.ReceiptLine
import org.licash.wallet.ReceiptProof
import org.licash.wallet.ReceiptRead
import org.licash.wallet.ReceiptRequest
import org.licash.wallet.ReceiptTerms
import org.licash.wallet.Checked
import org.licash.wallet.canAccept
import org.licash.wallet.canShareOffer
import org.licash.wallet.proofIdLabel
import org.licash.wallet.capacityRisk
import org.licash.wallet.explain
import org.licash.wallet.expiryWords
import org.licash.wallet.fitsQr
import org.licash.wallet.host
import org.licash.wallet.invoiceRequest
import org.licash.wallet.invoicing
import org.licash.wallet.msat
import org.licash.wallet.ordered
import org.licash.wallet.pastedReceipt
import org.licash.wallet.receiptsExport
import org.licash.wallet.sendRequest
import org.licash.wallet.sharePaymentText
import org.licash.wallet.signing
import org.licash.wallet.stateWords

private val RECEIPT_TABS = listOf("Receipts", "Invoice", "Pay", "Send")

/**
 * Signed receipts, a page of Settings and optional: be paid by an invoice
 * and accept what comes, pay one or send to a static code under a signature
 * lock, and the list of each with its receipt, which verifies here. Nothing
 * on it is a way to pay or be paid by default.
 */
@Composable
fun ReceiptsPage(engine: Engine) {
    var tab by rememberSaveable { mutableIntStateOf(0) }
    var again by remember { mutableIntStateOf(0) }
    val hubs by hubsOf(engine)
    val changed = { again += 1 }
    Spacer(Modifier.height(16.dp))
    Segmented(RECEIPT_TABS, tab, Modifier.fillMaxWidth()) { tab = it }
    Spacer(Modifier.height(16.dp))
    hubs?.exceptionOrNull()?.let { Trouble("Couldn't ask your hubs", explain(it), "receipts-hubs-failed") }
    val found = hubs?.getOrNull()
    when (tab) {
        0 -> ReceiptList(engine, again, changed)
        1 -> InvoiceTab(engine, found?.let(::invoicing))
        2 -> PayTab(engine, changed)
        else -> SendTab(engine, found?.let(::signing), changed)
    }
}

@Composable
private fun hubsOf(engine: Engine) = produceState<Result<List<ReceiptHub>>?>(null, engine) {
    value = engine.receiptAction(ReceiptRequest.hubs()).mapCatching(ReceiptAnswer::hubs)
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

@Composable
private fun AmountAndWords(amount: String, setAmount: (String) -> Unit, words: String, setWords: (String) -> Unit, tag: String) {
    Field(amount, "Amount in sat", "$tag-amount", keyboard = KeyboardType.Decimal) { setAmount(amountText(it, amount)) }
    Field(words, "What it is for (up to $MAX_DESCRIPTION UTF-8 bytes)", "$tag-description", set = setWords)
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

@Composable
private fun InvoiceTab(engine: Engine, hubs: List<ReceiptHub>?) {
    val scope = rememberCoroutineScope()
    var chosen by remember { mutableStateOf<ReceiptHub?>(null) }
    var amount by rememberSaveable { mutableStateOf("") }
    var words by rememberSaveable { mutableStateOf("") }
    var made by remember { mutableStateOf<ReceiptIssued?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    if (hubs == null) return Quiet("Asking…")
    made?.let { issued ->
        Column(Modifier.testTag("invoice-made")) {
            Handing(issued.text, "invoice-text")
            Quiet(INVOICE_SAYS, center = true)
            Quiet("Expires at ${expiryWords(issued.expiry)}.", center = true)
            AttributionSays(Attribution.INVOICE)
            BigButton("Done", Modifier.fillMaxWidth().testTag("invoice-done"), quiet = true) {
                made = null
                amount = ""
                words = ""
            }
        }
        return
    }
    val hub = chosen?.takeIf { it in hubs } ?: hubs.firstOrNull()
    if (hubs.isEmpty()) Quiet(NO_INVOICE_HUB, "receipts-blocked") else HubChoice(hubs, hub) { chosen = it }
    AmountAndWords(amount, { amount = it }, words, { words = it }, "invoice")
    val checked = invoiceRequest(hub, typedMsat(amount), words)
    if ((amount.isNotEmpty() || words.isNotEmpty()) && checked is Checked.No && hubs.isNotEmpty()) Quiet(checked.why, "invoice-why")
    failure?.let { Trouble("Couldn't make the invoice", it, "invoice-failed") }
    BigButton("Make invoice", Modifier.fillMaxWidth().testTag("invoice-make"), enabled = checked is Checked.Ok, busy = busy) {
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
}

/** What an action done leaves to show. */
private sealed interface Done {
    data class Handed(val handover: ReceiptHandover, val attribution: Attribution) : Done
    data object Accepted : Done
}

@Composable
private fun Finished(done: Done, again: () -> Unit) {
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
        BigButton("Done", Modifier.fillMaxWidth().testTag("receipt-done"), quiet = true, onClick = again)
    }
}

/** What is about to happen, said whole, and the one tap that does it. */
@Composable
private fun Confirm(
    act: ReceiptAct,
    amountMsat: ULong,
    description: String,
    hub: String,
    expiry: ULong?,
    attribution: Attribution,
    to: String? = null,
    close: () -> Unit,
    run: suspend () -> Result<Unit>,
) {
    val scope = rememberCoroutineScope()
    var failure by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    Sheet(act.title, dismiss = close, dismissable = !busy) {
        Column(Modifier.testTag("receipt-confirm")) {
            Line("Amount", msat(amountMsat), tag = "confirm-amount")
            Line("For", description.ifEmpty { "No description" }, tag = "confirm-description")
            to?.let { Line("To", shortCode(it), tag = "confirm-to") }
            Line("Hub", host(hub), tag = "confirm-hub")
            Line("Expires", expiry?.let(::expiryWords) ?: "At the latest your hub allows", tag = "confirm-expiry")
            AttributionSays(attribution)
            Trouble(
                if (act == ReceiptAct.ACCEPT) "Capacity risk" else "Funds locked",
                capacityRisk(act, amountMsat, hub, expiry),
                "confirm-risk",
            )
            failure?.let { Trouble("Couldn't go through", it, "confirm-failed") }
            BigButton(act.label, Modifier.fillMaxWidth().testTag("confirm-go"), busy = busy) {
                failure = null
                busy = true
                scope.launch {
                    run().onFailure { failure = explain(it) }
                    busy = false
                }
            }
            Spacer(Modifier.height(8.dp))
            BigButton("Cancel", Modifier.fillMaxWidth().testTag("confirm-cancel"), enabled = !busy, quiet = true, onClick = close)
        }
    }
}

/** A receipt checked on this device: what it says and whose, to compare. Nothing here pays or accepts. */
@Composable
private fun Proof(p: ReceiptProof, close: () -> Unit) {
    Sheet("Receipt verified", dismiss = close) {
        Column(Modifier.testTag("receipt-proof")) {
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
}

@Composable
private fun PayTab(engine: Engine, changed: () -> Unit) {
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboard.current
    var text by rememberSaveable { mutableStateOf("") }
    var scanning by remember { mutableStateOf(false) }
    var cameraDenied by remember { mutableStateOf(false) }
    var found by remember { mutableStateOf<Pair<String, ReceiptRead>?>(null) }
    var done by remember { mutableStateOf<Done?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    done?.let { d ->
        return Finished(d) {
            done = null
            text = ""
        }
    }
    val read: (String?) -> Unit = { typed ->
        if (typed != null) {
            failure = null
            scope.launch {
                engine.receiptAction(ReceiptRequest.inspect(typed)).mapCatching(ReceiptAnswer::inspect).fold(
                    { found = typed to it },
                    { failure = explain(it) },
                )
            }
        }
    }
    Quiet("Paste an invoice to pay it, a payment handed to you to accept it, or a receipt (licash-proof:) to check it.")
    Field(text, "Invoice, payment or receipt", "receipt-text", lines = 4) { text = it }
    failure?.let { Trouble("Couldn't read it", it, "receipt-read-failed") }
    BigButton("Continue", Modifier.fillMaxWidth().testTag("receipt-continue"), enabled = pastedReceipt(text) != null) {
        read(pastedReceipt(text))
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
    Spacer(Modifier.height(8.dp))
    BigButton("Paste", Modifier.fillMaxWidth().testTag("receipt-paste"), quiet = true) {
        scope.launch {
            val clip = clipboard.getClipEntry()?.clipData
            clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()?.takeIf { it.isNotEmpty() }?.let { text = it }
        }
    }
    val (pasted, what) = found ?: return
    when (what) {
        is ReceiptRead.Proof -> Proof(what.proof) { found = null }
        is ReceiptRead.Terms -> {
            val t = what.terms
            Confirm(
                if (t.invoice) ReceiptAct.PAY else ReceiptAct.ACCEPT,
                t.amountMsat,
                t.description,
                t.url,
                t.expiry,
                t.attribution,
                close = { found = null },
            ) {
                engine.receiptAction(if (t.invoice) ReceiptRequest.pay(pasted) else ReceiptRequest.accept(pasted)).mapCatching {
                    done = if (t.invoice) {
                        Done.Handed(ReceiptAnswer.handover(it), t.attribution)
                    } else {
                        ReceiptAnswer.accepted(it)
                        Done.Accepted
                    }
                    found = null
                    changed()
                }
            }
        }
    }
}

@Composable
private fun SendTab(engine: Engine, hubs: List<ReceiptHub>?, changed: () -> Unit) {
    var chosen by remember { mutableStateOf<ReceiptHub?>(null) }
    var code by rememberSaveable { mutableStateOf("") }
    var amount by rememberSaveable { mutableStateOf("") }
    var words by rememberSaveable { mutableStateOf("") }
    var scanning by remember { mutableStateOf(false) }
    var cameraDenied by remember { mutableStateOf(false) }
    var reviewing by remember { mutableStateOf(false) }
    var done by remember { mutableStateOf<Done?>(null) }
    if (hubs == null) return Quiet("Asking…")
    done?.let { d ->
        return Finished(d) {
            done = null
            code = ""
            amount = ""
            words = ""
        }
    }
    val hub = chosen?.takeIf { it in hubs } ?: hubs.firstOrNull()
    val checked = sendRequest(hub, code, typedMsat(amount), words)
    Quiet("Pay a static Licash code so that the payment is only paid once its owner signs for it. If the hub can't hold it for a signature, nothing is sent.")
    if (hubs.isEmpty()) Quiet(NO_SIGNATURE_HUB, "receipts-blocked") else HubChoice(hubs, hub) { chosen = it }
    Field(code, "The recipient's static Licash code", "send-code", lines = 3, keyboard = KeyboardType.Uri) { code = it }
    AmountAndWords(amount, { amount = it }, words, { words = it }, "send")
    if ((code.isNotEmpty() || amount.isNotEmpty() || words.isNotEmpty()) && checked is Checked.No && hubs.isNotEmpty()) {
        Quiet(checked.why, "send-why")
    }
    BigButton("Review", Modifier.fillMaxWidth().testTag("send-review"), enabled = checked is Checked.Ok) { reviewing = true }
    Spacer(Modifier.height(8.dp))
    BigButton(if (scanning) "Stop scanning" else "Scan a QR code", Modifier.fillMaxWidth().testTag("send-scan"), quiet = true) {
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
            code = it.trim()
        }
    }
    if (reviewing && checked is Checked.Ok) {
        Confirm(
            ReceiptAct.SEND,
            checked.amountMsat,
            checked.description,
            checked.url,
            null,
            Attribution.OFFER,
            to = checked.code,
            close = { reviewing = false },
        ) {
            engine.receiptAction(checked.request).mapCatching {
                done = Done.Handed(ReceiptAnswer.handover(it), Attribution.OFFER)
                reviewing = false
                changed()
            }
        }
    }
}

@Composable
private fun ReceiptList(engine: Engine, again: Int, changed: () -> Unit) {
    val context = LocalContext.current
    var lines by remember { mutableStateOf<List<ReceiptLine>?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var accepting by remember { mutableStateOf<ReceiptLine?>(null) }
    var refresh by remember { mutableIntStateOf(0) }
    LaunchedEffect(engine, again, refresh) {
        engine.receiptAction(ReceiptRequest.list()).mapCatching { ordered(ReceiptAnswer.lines(it)) }.fold(
            { lines = it; failure = null },
            { failure = explain(it) },
        )
    }
    failure?.let { Trouble("Couldn't list your receipts", it, "receipts-list-failed") }
    val shown = lines
    if (shown == null) {
        if (failure == null) Quiet("Asking…")
        return
    }
    BigButton("Refresh", Modifier.fillMaxWidth().testTag("receipts-refresh"), quiet = true) { refresh += 1 }
    Spacer(Modifier.height(12.dp))
    if (shown.isEmpty()) return Quiet("No receipts yet.", "receipts-empty", center = true)
    receiptsExport(shown)?.let { export ->
        BigButton("Export receipts", Modifier.fillMaxWidth().testTag("receipts-export"), quiet = true) {
            context.startActivity(sharePaymentText(export))
        }
    }
    Group("") {
        shown.forEachIndexed { i, line ->
            if (i > 0) Divider()
            LineRow(line) { accepting = line }
        }
    }
    accepting?.let { line ->
        AcceptLine(engine, line, close = { accepting = null }) {
            accepting = null
            changed()
        }
    }
}

@Composable
private fun LineRow(line: ReceiptLine, accept: () -> Unit) {
    Column(Modifier.fillMaxWidth().testTag("receipt-line")) {
        Entry(
            "${if (line.incoming) "From payer" else "To recipient"} · ${msat(line.amountMsat)}",
            sub = "${line.description.ifEmpty { "No description" }} · ${stateWords(line.state, line.incoming)}",
        )
        AttributionSays(line.attribution)
        Quiet("Expires at ${expiryWords(line.expiry)}")
        if (canShareOffer(line)) More("Share offer") { Handing(line.text, "receipt-share-offer") }
        if (canAccept(line)) {
            Quiet("Leave it alone to ignore it: it expires.", "receipt-ignore")
            BigButton("Accept", Modifier.fillMaxWidth().testTag("receipt-accept"), onClick = accept)
            Spacer(Modifier.height(8.dp))
        }
        line.receipt?.let { receipt ->
            More("Signed receipt") { Handing(receipt, "receipt-text-out") }
        }
    }
}

/** Accepting a line of the list: its terms read from its own text, then confirmed. */
@Composable
private fun AcceptLine(engine: Engine, line: ReceiptLine, close: () -> Unit, done: () -> Unit) {
    var read by remember(line.text) { mutableStateOf<Result<ReceiptTerms>?>(null) }
    LaunchedEffect(line.text) {
        read = engine.receiptAction(ReceiptRequest.inspect(line.text)).mapCatching(ReceiptAnswer::inspect).mapCatching {
            (it as? ReceiptRead.Terms)?.terms ?: throw IllegalStateException("This is a receipt, not a payment to accept.")
        }
    }
    val result = read
    val terms = result?.getOrNull()
    if (terms == null) {
        Sheet(if (result == null) "Reading" else "Couldn't read it", dismiss = close) {
            if (result == null) {
                Quiet("Asking…")
            } else {
                Trouble("Couldn't read it", explain(result.exceptionOrNull()!!), "accept-read-failed")
                BigButton("Close", Modifier.fillMaxWidth(), quiet = true, onClick = close)
            }
        }
        return
    }
    Confirm(ReceiptAct.ACCEPT, terms.amountMsat, terms.description, terms.url, terms.expiry, terms.attribution, close = close) {
        engine.receiptAction(ReceiptRequest.accept(line.text)).mapCatching {
            ReceiptAnswer.accepted(it)
            done()
        }
    }
}
