package org.licash.wallet

import org.licash.core.Activity
import org.licash.core.PayQuote

/**
 * Signed receipts: a payment that comes back with the recipient's signed
 * acknowledgment, of an invoice the recipient issued (the signature
 * acknowledges the order only) or of an order sent to a static code (the
 * signature names the lock, a proposal the recipient may accept or ignore).
 * The core answers one call, `receiptAction`, a JSON request in and a JSON
 * answer out; this is what is asked, checked and said around it, as the
 * view's receipts-logic.ts does.
 */

/** What a receipt acknowledges: an order alone (an invoice's), or the proposal of a payment (a signature lock's). */
internal enum class Attribution(val title: String, val says: String) {
    INVOICE(
        "Order only",
        "The recipient's signature acknowledges this order. It does not identify a particular payment.",
    ),
    OFFER(
        "A proposal",
        "This payment is a proposal: the recipient may accept or ignore it until it expires. " +
            "The signature, if they accept, names this payment and no other.",
    ),
}

/** A hub, and what it serves of receipts. */
internal data class ReceiptHub(val url: String, val invoices: Boolean, val signatures: Boolean)

/** What is to be paid or accepted: an invoice to pay, or a payment coming in to accept. `id` is null for an invoice no payment has filled. */
internal data class ReceiptTerms(
    val invoice: Boolean,
    val amountMsat: ULong,
    val description: String,
    val expiry: ULong,
    val url: String,
    val id: String?,
    val attribution: Attribution,
    /** Where a payment to accept stands at its hub, and what accepting it risks, in the core's words: none for an invoice. */
    val state: String? = null,
    val protection: String? = null,
)

/** What paying or sending would cost and lock now, and until when: the limits the payment is then held to. */
internal data class ReceiptPreview(
    val feeMsat: ULong,
    val lockedMsat: ULong,
    val expiry: ULong,
    val amountMsat: ULong,
    val url: String,
)

/** A receipt verified on this device: nothing to pay or accept, and the recipient's identifier to compare. */
internal data class ReceiptProof(
    val amountMsat: ULong,
    val description: String,
    val expiry: ULong,
    val url: String,
    val id: String,
    val attribution: Attribution,
    val recipient: String,
)

/** What a payment or an order sent leaves: the text to hand to the recipient, its lock's id and when it expires. */
internal data class ReceiptHandover(val text: String, val id: String, val expiry: ULong, val delivered: Boolean)

/** An invoice issued: the text to show a payer, and when it expires. */
internal data class ReceiptIssued(val text: String, val expiry: ULong)

internal data class ReceiptLine(
    val text: String,
    val id: String,
    val incoming: Boolean,
    val amountMsat: ULong,
    val description: String,
    val expiry: ULong,
    val state: String,
    val attribution: Attribution,
    val receipt: String?,
    val url: String = "",
    val feeMsat: ULong = 0uL,
    /** When it happened, in seconds since 1970, if known. */
    val at: Long? = null,
    /** Read from what the wallet kept, not asked of the hub just now. */
    val stale: Boolean = false,
    /** A payment sent, whose recipient was told by an encrypted notice. */
    val delivered: Boolean = false,
)

/** What `inspect` found: terms to pay or accept, or a receipt already signed. */
internal sealed interface ReceiptRead {
    data class Terms(val terms: ReceiptTerms) : ReceiptRead
    data class Proof(val proof: ReceiptProof) : ReceiptRead
}

/** The requests of `receiptAction`, each as the JSON text the core reads. */
internal object ReceiptRequest {
    fun hubs(): String = json("action" to "hubs")
    /** The legacy listing, kept as the core has it: the live screens ask [sync]. */
    fun list(): String = json("action" to "list")

    /** The lines as [list] has them, with whether each was delivered, the hubs asked: what the screens look for. */
    fun sync(): String = json("action" to "sync")

    /** The same lines as [sync], from what the wallet keeps: nothing asked of a hub. */
    fun local(): String = json("action" to "local")
    fun inspect(text: String): String = json("action" to "inspect", "text" to text)

    /** What paying the invoice `text` would cost and lock. */
    fun preview(text: String): String = json("action" to "preview", "text" to text)

    /** What sending `amountMsat` to the static `code` under a signature lock would cost and lock. */
    fun preview(url: String, code: String, amountMsat: ULong, description: String): String =
        json("action" to "preview", "url" to url, "code" to code, "amount_msat" to amountMsat, "description" to description)

    /** Pay the invoice `text`, held to `limits` (what was previewed and shown) if given. */
    fun pay(text: String, limits: ReceiptPreview? = null): String = json("action" to "pay", "text" to text, *held(limits))
    fun accept(text: String): String = json("action" to "accept", "text" to text)
    fun invoice(url: String, amountMsat: ULong, description: String): String =
        json("action" to "invoice", "url" to url, "amount_msat" to amountMsat, "description" to description)

    fun send(url: String, code: String, amountMsat: ULong, description: String, limits: ReceiptPreview? = null): String =
        json(
            "action" to "send", "url" to url, "code" to code, "amount_msat" to amountMsat, "description" to description,
            *held(limits),
        )

    private fun held(limits: ReceiptPreview?): Array<Pair<String, Any>> = if (limits == null) {
        emptyArray()
    } else {
        arrayOf("max_fee_msat" to limits.feeMsat, "max_locked_msat" to limits.lockedMsat, "expiry" to limits.expiry)
    }
}

/** The answers of `receiptAction`, each checked: a wrong shape throws [UNEXPECTED_RECEIPT], never a half-read receipt. */
internal object ReceiptAnswer {
    fun hubs(answer: String): List<ReceiptHub> = list(answer) {
        ReceiptHub(it.text("url"), it.flag("invoices"), it.flag("signatures"))
    }

    fun inspect(answer: String): ReceiptRead {
        val x = obj(answer)
        val amount = x.count("amount_msat")
        val description = x.text("description")
        val expiry = x.count("expiry")
        val url = x.text("url")
        val attribution = x.attribution()
        if (x["kind"] == "proof") {
            val recipient = x.text("recipient").also { if (it.isEmpty()) unexpected() }
            return ReceiptRead.Proof(ReceiptProof(amount, description, expiry, url, x.text("id"), attribution, recipient))
        }
        val invoice = when (x["kind"]) {
            "invoice" -> true
            "offer" -> false
            else -> unexpected()
        }
        val id = x["id"]
        if (id != null && id !is String) unexpected()
        return ReceiptRead.Terms(
            ReceiptTerms(invoice, amount, description, expiry, url, id as String?, attribution, x.optionalText("state"), x.optionalText("protection")?.takeIf { it.isNotEmpty() }),
        )
    }

    fun preview(answer: String): ReceiptPreview = obj(answer).let {
        ReceiptPreview(it.count("fee_msat"), it.count("locked_msat"), it.count("expiry"), it.count("amount_msat"), it.text("url"))
    }

    fun invoice(answer: String): ReceiptIssued = obj(answer).let { ReceiptIssued(it.nonEmpty("text"), it.count("expiry")) }

    fun handover(answer: String): ReceiptHandover = obj(answer).let {
        ReceiptHandover(it.nonEmpty("text"), it.text("id"), it.count("expiry"), it.flag("delivered"))
    }

    fun accepted(answer: String): String = obj(answer).text("id")

    fun lines(answer: String): List<ReceiptLine> = list(answer) {
        val receipt = it["receipt"]
        if (receipt != null && receipt !is String) unexpected()
        ReceiptLine(
            it.text("text"),
            it.text("id"),
            it.flag("incoming"),
            it.count("amount_msat"),
            it.text("description"),
            it.count("expiry"),
            it.text("state"),
            it.attribution(),
            (receipt as String?)?.takeIf { r -> r.isNotEmpty() },
            it.optionalText("url").orEmpty(),
            if (it["fee_msat"] == null) 0uL else it.count("fee_msat"),
            it["at"]?.let { at -> (at as? Long)?.takeIf { n -> n >= 0 } ?: unexpected() },
            it.optionalFlag("stale"),
            it.optionalFlag("delivered"),
        )
    }

    private fun obj(answer: String): Map<String, Any?> = parseJson(answer).asObject()

    private fun <T> list(answer: String, each: (Map<String, Any?>) -> T): List<T> {
        val x = parseJson(answer) as? List<*> ?: unexpected()
        return x.map { each(it.asObject()) }
    }

    private fun Any?.asObject(): Map<String, Any?> {
        if (this !is Map<*, *>) unexpected()
        @Suppress("UNCHECKED_CAST")
        return this as Map<String, Any?>
    }

    private fun Map<String, Any?>.text(key: String): String = this[key] as? String ?: unexpected()

    private fun Map<String, Any?>.nonEmpty(key: String): String = text(key).also { if (it.isEmpty()) unexpected() }

    private fun Map<String, Any?>.flag(key: String): Boolean = this[key] as? Boolean ?: unexpected()

    private fun Map<String, Any?>.optionalText(key: String): String? = this[key]?.let { it as? String ?: unexpected() }

    private fun Map<String, Any?>.optionalFlag(key: String): Boolean = this[key]?.let { it as? Boolean ?: unexpected() } ?: false

    private fun Map<String, Any?>.count(key: String): ULong {
        val n = this[key] as? Long ?: unexpected()
        if (n < 0) unexpected()
        return n.toULong()
    }

    private fun Map<String, Any?>.attribution(): Attribution = when (this["attribution"]) {
        "invoice" -> Attribution.INVOICE
        "offer" -> Attribution.OFFER
        else -> unexpected()
    }
}

/** Said when the core's answer is not what a receipt looks like. */
internal const val UNEXPECTED_RECEIPT = "The wallet's answer was not what a receipt looks like."

private fun unexpected(): Nothing = throw IllegalStateException(UNEXPECTED_RECEIPT)

/** The most UTF-8 bytes a receipt's description takes. */
internal const val MAX_DESCRIPTION = 160

internal const val NO_INVOICE_HUB = "None of your hubs issues invoices with a signed receipt."
internal const val NO_SIGNATURE_HUB = "None of your hubs holds payments for a signature. Nothing is sent without one."
internal const val NOT_A_LICASH_CODE = "This is not a Licash code. Scan or paste the recipient's static Licash code."
internal const val NEEDS_AMOUNT = "Enter an amount above 0."
internal const val NEEDS_DESCRIPTION = "Say what it is for."

internal const val DELIVERED_SAYS = "Sent to the recipient as an encrypted notice. There is nothing to share."
internal const val HANDOVER_SAYS =
    "Not delivered. Share this text with the recipient yourself: they can't accept without it."
internal const val INVOICE_SAYS =
    "Show this to the payer. Once they pay, accept the payment here to give them your signed receipt."

/** The hubs that issue invoices, and those that hold payments for a signature. */
internal fun invoicing(hubs: List<ReceiptHub>): List<ReceiptHub> = hubs.filter { it.invoices }

internal fun signing(hubs: List<ReceiptHub>): List<ReceiptHub> = hubs.filter { it.signatures }

/** A request that passed its checks, or why not. */
internal sealed interface Checked {
    data class Ok(val request: String, val amountMsat: ULong, val description: String, val url: String, val code: String? = null) : Checked
    data class No(val why: String) : Checked
}

private fun isControl(codePoint: Int): Boolean = Character.getType(codePoint) == Character.CONTROL.toInt()

private fun amountAndWords(amountMsat: Long?, description: String): String? {
    if (amountMsat == null || amountMsat <= 0) return NEEDS_AMOUNT
    val words = description.trim()
    if (words.isEmpty()) return NEEDS_DESCRIPTION
    if (words.toByteArray(Charsets.UTF_8).size > MAX_DESCRIPTION || words.codePoints().anyMatch(::isControl)) {
        return "Use plain text up to $MAX_DESCRIPTION UTF-8 bytes."
    }
    return null
}

/** An invoice asked of a hub that issues them, `amountMsat` as typed, and what it is for. */
internal fun invoiceRequest(hub: ReceiptHub?, amountMsat: Long?, description: String): Checked {
    if (hub?.invoices != true) return Checked.No(NO_INVOICE_HUB)
    amountAndWords(amountMsat, description)?.let { return Checked.No(it) }
    val words = description.trim()
    return Checked.Ok(ReceiptRequest.invoice(hub.url, amountMsat!!.toULong(), words), amountMsat.toULong(), words, hub.url)
}

/** A payment to a static code under a signature lock, at a hub that holds them: never a plain payment in its place. */
internal fun sendRequest(hub: ReceiptHub?, code: String, amountMsat: Long?, description: String): Checked {
    if (hub?.signatures != true) return Checked.No(NO_SIGNATURE_HUB)
    val text = code.trim()
    if (!isLicashCode(text)) return Checked.No(NOT_A_LICASH_CODE)
    amountAndWords(amountMsat, description)?.let { return Checked.No(it) }
    val words = description.trim()
    return Checked.Ok(ReceiptRequest.send(hub.url, text, amountMsat!!.toULong(), words), amountMsat.toULong(), words, hub.url, text)
}

private val LICASH_CODE = Regex("^t?licash1")

/** Whether `text` is a Licash code, with or without its scheme. */
internal fun isLicashCode(text: String): Boolean =
    LICASH_CODE.containsMatchIn(text.trim().substringAfter(':', text.trim()).substringBefore('?').lowercase())

/** What is pasted or scanned, trimmed; null if nothing. A whole file's worth is refused as not a receipt. */
internal fun pastedReceipt(text: String): String? = text.trim().takeIf { it.isNotEmpty() && it.length <= 20_000 }

/** A QR code fits about this many characters: past it, only the text is shown. */
internal const val QR_LIMIT = 1_800

internal fun fitsQr(text: String): Boolean = text.length <= QR_LIMIT

internal fun expiryWords(expiry: ULong): String = "Block ${digits(expiry)}"

/** What the confirmation of an action is called, and the tap that does it. */
internal enum class ReceiptAct(val title: String, val label: String) {
    PAY("Pay this invoice?", "Lock and pay"),
    SEND("Send with a receipt?", "Lock and send"),
    ACCEPT("Accept this payment?", "Accept"),
}

/** The risk of locking funds or accepting a payment through a hub, said before the tap that takes it. */
internal fun capacityRisk(act: ReceiptAct, amountMsat: ULong, hub: String, expiry: ULong?): String {
    val where = host(hub)
    if (act == ReceiptAct.ACCEPT) {
        return "Accepting reveals your signature to $where and the payer. Without a contract you trust $where for the " +
            "entire payment. If your balance at $where is more than your contracts protect, the excess depends on " +
            "$where, and nothing guarantees it is returned automatically."
    }
    val by = if (expiry == null) "it expires" else "${expiryWords(expiry)} passes"
    return "This locks ${msat(amountMsat)} at $where until the recipient accepts or $by. It can't be spent " +
        "meanwhile and is paid only if the recipient accepts. If they never accept, it returns to you only after it expires."
}

/** A line's state in words, from where it stands: unknown states are shown as the core says them. */
internal fun stateWords(state: String, incoming: Boolean): String = when (state) {
    "pending" -> if (incoming) "Waiting for you to accept" else "Waiting for the recipient"
    "paid" -> if (incoming) "Paid to you" else "Paid"
    "refunded" -> if (incoming) "Returned to the payer" else "Returned to you"
    "expired" -> "Expired"
    else -> state
}

/** Whether a line is a payment this wallet sent that waits: its text can be handed over by hand if it was not delivered. */
internal fun canShareOffer(line: ReceiptLine): Boolean = !line.incoming && line.state == "pending"

/** What a receipt's identifier is called: an order's reference for an invoice's, a lock's id otherwise. */
internal fun proofIdLabel(attribution: Attribution): String =
    if (attribution == Attribution.INVOICE) "Order reference" else "Lock"

/** Whether a line can still be accepted: pending as the hub said it just now, and coming to this wallet. */
internal fun canAccept(line: ReceiptLine): Boolean = line.incoming && line.state == "pending" && !line.stale

/**
 * Whether a line coming to this wallet must be asked of its hub again before
 * any action: what is kept of it is old, or does not say where it stands.
 */
internal fun needsInspect(line: ReceiptLine): Boolean = line.incoming && (line.stale || line.state == "unknown")

/** The line as the hub just said it stands: its state, and no longer old. */
internal fun inspected(line: ReceiptLine, terms: ReceiptTerms): ReceiptLine =
    line.copy(state = terms.state ?: line.state, stale = terms.state == null && line.stale)

/** Whether a line is a payment to this wallet worth showing for review: waiting for it, or not known well enough to say. */
internal fun reviewable(line: ReceiptLine): Boolean = line.incoming && (line.state == "pending" || needsInspect(line))

/** A line's state in words, with those of a payment that is returning, failed, a repeat or not known. */
internal fun lineStateWords(line: ReceiptLine): String = when (line.state) {
    "refunding" -> "Returning"
    "failed" -> "Failed"
    "duplicate" -> "Already paid once"
    "unknown" -> if (line.stale) "Checking…" else "Not known yet"
    else -> stateWords(line.state, line.incoming)
}

/** Whether a line is still waiting on something: a payment to accept or one the hub has not settled. */
internal fun unsettled(line: ReceiptLine): Boolean = line.state == "pending" || line.state == "refunding"

/** Those waiting for this wallet to accept first, then the other pending ones, then the rest, each in the order given. */
internal fun ordered(lines: List<ReceiptLine>): List<ReceiptLine> =
    lines.sortedBy { if (canAccept(it)) 0 else if (it.state == "pending") 1 else 2 }

/** The lines as one text to keep: each receipt a signed receipt can be checked from, one per line. */
internal fun receiptsExport(lines: List<ReceiptLine>): String? =
    lines.mapNotNull { it.receipt }.takeIf { it.isNotEmpty() }?.joinToString("\n")

/** What is pasted or scanned that is a signed receipt's text, not a code to pay: an order or a proof. */
internal fun isReceiptText(text: String): Boolean {
    val t = text.trim()
    return t.startsWith("licash-receipt:") || t.startsWith("licash-proof:")
}

/**
 * Whether a code being paid is one a receipt can be asked of at all: an ordinary
 * payment of a code with no reference of its own, not one only visited, nor
 * a cash-out, nor a bearer note taken.
 */
internal fun receiptAllowed(visit: Boolean, reference: String?, cashOut: Boolean, bearerOnly: Boolean): Boolean =
    !visit && reference == null && !cashOut && !bearerOnly

/**
 * The hub a receipt would be asked of: the one that would actually pay, as the
 * quote says, if it is one of the wallet's paying with its own notes (no swap, no
 * reference) and holds payments for a signature. None otherwise: the option is
 * then not offered, and never put in place of what was asked.
 */
internal fun receiptHub(quote: PayQuote, hubs: List<ReceiptHub>): ReceiptHub? {
    if (!quote.trusted || quote.swapFrom != null || quote.reference != null) return null
    return hubs.firstOrNull { it.signatures && it.url.trimEnd('/') == quote.hub.trimEnd('/') }
}

/** Why a signed description is not enough to ask for a receipt, or null if it is. */
internal fun signedWhy(description: String): String? {
    val words = description.trim()
    return when {
        words.isEmpty() -> NEEDS_DESCRIPTION
        words.toByteArray(Charsets.UTF_8).size > MAX_DESCRIPTION || words.codePoints().anyMatch(::isControl) ->
            "Use plain text up to $MAX_DESCRIPTION UTF-8 bytes."
        else -> null
    }
}

/** What a payment costs in all: what is paid and the hub's fee. */
internal fun totalMsat(preview: ReceiptPreview): ULong = preview.amountMsat + preview.feeMsat

/** Said where a payment asks for a receipt: what it is, and that the ordinary payment is not the fallback. */
internal const val NO_RECEIPT_HERE =
    "This payment can't carry a signed receipt: it needs one hub of yours that pays with its own notes and holds payments " +
        "for a signature. Nothing is sent without one. Turn the receipt off to pay as usual."

internal const val CHECKING_RECEIPT = "Checking whether this payment can carry a signed receipt…"

internal const val REQUIRE_RECEIPT_SAYS =
    "The recipient signs for this payment once they accept it. If it can't be sent this way, nothing is sent: it is never " +
        "paid as an ordinary payment instead."

internal const val SIGNED_DESCRIPTION_SAYS = "The recipient signs this description. Replaces the note and your address."

/** Said of an invoice, where it is made: its identity is the main one only. */
internal const val INVOICE_IDENTITY_SAYS =
    "Invoices with a signed receipt are issued by your main identity only, not by a separate one."

/** Said when what the hub's payment would cost and lock changed since it was shown: the payment is refused, never made at a new price. */
internal const val PREVIEW_CHANGED = "The price changed since it was shown. Check it again before you confirm."

/** Said before an invoice is paid: one payment is accepted, but its secret opens every payment to it, as the web wallet says. */
internal const val INVOICE_ONCE_SAYS =
    "Pay this invoice only once. The recipient\u2019s wallet accepts one payment, but the same secret can unlock every " +
        "payment to this invoice. A refund is not guaranteed."

/** How often receipts are asked of the hubs when a screen opens, and while it stays open in the foreground, in ms. */
internal const val RECEIPT_ENTRY_GAP_MS = 15_000L
internal const val RECEIPT_POLL_MS = 30_000L

/**
 * The lines read from what the wallet keeps (`local`) with what was last
 * checked at a hub kept over them: a line that `local` can only call old
 * keeps the state a check gave it, never one asked about again, so that a
 * pending payment does not turn unknown by moving to another screen.
 */
internal fun keepChecked(previous: List<ReceiptLine>?, local: List<ReceiptLine>): List<ReceiptLine> {
    if (previous.isNullOrEmpty()) return local
    val known = previous.filter { !it.stale }.associateBy { it.id.lowercase() }
    return local.map { line ->
        val checked = known[line.id.lowercase()]
        if (line.stale && checked != null && checked.text == line.text) checked else line
    }
}

/** Said where a payment to accept is not known to be pending, when the core gives no protection words of its own. */
internal const val UNKNOWN_SAYS = "Where this payment stands isn't known, so it can't be accepted now. Check it again later."

/** Whether an offer to accept can be, as its hub says it stands: pending only. */
internal fun acceptable(terms: ReceiptTerms): Boolean = !terms.invoice && terms.state == "pending"

/** What Accept's refusal says, for an offer that is not pending: where it stands, in words. */
internal fun notAcceptable(terms: ReceiptTerms): String = when (terms.state) {
    "paid" -> "Already accepted and paid."
    "refunded" -> "Returned to the payer."
    "expired" -> "Expired: it can't be accepted any more."
    "duplicate" -> "A payment for this order was already accepted."
    "refunding", "failed" -> "It is being returned or failed: it can't be accepted."
    else -> "Where it stands isn't known. Check again before accepting."
}

/** Not asked of the hubs more than once in `gapMs`, unless asked by hand: marks its time before the ask, so a failure is not retried at once. */
internal class SyncGate(private val gapMs: Long) {
    private var last: Long? = null

    fun take(now: Long, force: Boolean = false): Boolean {
        val before = last
        if (!force && before != null && now - before < gapMs) return false
        last = now
        return true
    }
}

/** A line of Activity: one of the wallet's own, with the receipt line that is the same payment if any, or a receipt line alone. */
internal sealed interface Merged {
    val line: ReceiptLine?

    data class Plain(val activity: Activity, override val line: ReceiptLine?) : Merged
    data class Only(override val line: ReceiptLine) : Merged
}

private fun same(a: String, b: String): Boolean = a.equals(b, ignoreCase = true)

/**
 * Activity with its receipts: each receipt line sharing the stable id of a line of
 * `all` (the whole history) joins that line, never a second one beside it; the
 * others stand alone, those waiting first, the rest where their time puts them
 * among `visible` (the history as filtered), no time at the end. With `pending`,
 * only the waiting ones stand alone.
 */
internal fun mergedActivity(all: List<Activity>, visible: List<Activity>, lines: List<ReceiptLine>, pending: Boolean): List<Merged> {
    val owned = lines.filter { line -> all.any { same(it.id, line.id) } }
    val plain = visible.map { a -> Merged.Plain(a, owned.firstOrNull { same(it.id, a.id) }) }
    val alone = ordered(lines.filter { it !in owned }.distinctBy { it.id.lowercase() })
        .filter { !pending || unsettled(it) }
        .map { Merged.Only(it) }
    val (first, rest) = alone.partition { unsettled(it.line) }
    val out = ArrayList<Merged>(first)
    out.addAll(plain)
    for (r in rest.sortedByDescending { it.line.at ?: Long.MIN_VALUE }) {
        val at = r.line.at
        val before = if (at == null) -1 else out.indexOfFirst { it is Merged.Plain && (it.activity.at ?: Long.MAX_VALUE) < at }
        if (before < 0) out.add(r) else out.add(before, r)
    }
    return out
}

private fun json(vararg fields: Pair<String, Any>): String = fields.joinToString(",", "{", "}") { (k, v) ->
    "${quoted(k)}:" + if (v is String) quoted(v) else v.toString()
}

private fun quoted(text: String): String = buildString {
    append('"')
    for (c in text) {
        when {
            c == '"' -> append("\\\"")
            c == '\\' -> append("\\\\")
            c == '\n' -> append("\\n")
            c == '\r' -> append("\\r")
            c == '\t' -> append("\\t")
            c < ' ' -> append("\\u%04x".format(c.code))
            else -> append(c)
        }
    }
    append('"')
}

/**
 * `text` as JSON: objects as maps, arrays as lists, strings, whole numbers
 * as [Long], other numbers as [Double], booleans and null. Anything else,
 * or text after the value, is [UNEXPECTED_RECEIPT].
 */
internal fun parseJson(text: String): Any? {
    var at = 0
    fun peek(): Char = if (at < text.length) text[at] else unexpected()
    fun skip() {
        while (at < text.length && text[at].isWhitespace()) at++
    }
    fun expect(c: Char) {
        if (peek() != c) unexpected()
        at++
    }
    fun word(w: String, value: Any?): Any? {
        if (!text.startsWith(w, at)) unexpected()
        at += w.length
        return value
    }
    fun string(): String {
        expect('"')
        val out = StringBuilder()
        while (true) {
            val c = peek()
            at++
            when (c) {
                '"' -> return out.toString()
                '\\' -> {
                    val e = peek()
                    at++
                    when (e) {
                        '"', '\\', '/' -> out.append(e)
                        'b' -> out.append('\b')
                        'f' -> out.append('\u000c')
                        'n' -> out.append('\n')
                        'r' -> out.append('\r')
                        't' -> out.append('\t')
                        'u' -> {
                            val hex = text.substring(at, minOf(at + 4, text.length))
                            if (hex.length != 4) unexpected()
                            out.append((hex.toIntOrNull(16) ?: unexpected()).toChar())
                            at += 4
                        }
                        else -> unexpected()
                    }
                }
                else -> if (c < ' ') unexpected() else out.append(c)
            }
        }
    }
    fun number(): Any {
        val start = at
        while (at < text.length && (text[at].isDigit() || text[at] in "+-.eE")) at++
        val n = text.substring(start, at)
        return n.toLongOrNull() ?: n.toDoubleOrNull() ?: unexpected()
    }
    fun value(): Any? {
        skip()
        return when (peek()) {
            '{' -> {
                at++
                val map = LinkedHashMap<String, Any?>()
                skip()
                if (peek() == '}') {
                    at++
                } else {
                    while (true) {
                        skip()
                        val key = string()
                        skip()
                        expect(':')
                        map[key] = value()
                        skip()
                        if (peek() == ',') at++ else break
                    }
                    expect('}')
                }
                map
            }
            '[' -> {
                at++
                val list = ArrayList<Any?>()
                skip()
                if (peek() == ']') {
                    at++
                } else {
                    while (true) {
                        list.add(value())
                        skip()
                        if (peek() == ',') at++ else break
                    }
                    expect(']')
                }
                list
            }
            '"' -> string()
            't' -> word("true", true)
            'f' -> word("false", false)
            'n' -> word("null", null)
            else -> number()
        }
    }
    val parsed = value()
    skip()
    if (at != text.length) unexpected()
    return parsed
}
