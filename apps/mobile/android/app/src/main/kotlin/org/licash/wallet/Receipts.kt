package org.licash.wallet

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
)

/** What `inspect` found: terms to pay or accept, or a receipt already signed. */
internal sealed interface ReceiptRead {
    data class Terms(val terms: ReceiptTerms) : ReceiptRead
    data class Proof(val proof: ReceiptProof) : ReceiptRead
}

/** The requests of `receiptAction`, each as the JSON text the core reads. */
internal object ReceiptRequest {
    fun hubs(): String = json("action" to "hubs")
    fun list(): String = json("action" to "list")
    fun inspect(text: String): String = json("action" to "inspect", "text" to text)
    fun pay(text: String): String = json("action" to "pay", "text" to text)
    fun accept(text: String): String = json("action" to "accept", "text" to text)
    fun invoice(url: String, amountMsat: ULong, description: String): String =
        json("action" to "invoice", "url" to url, "amount_msat" to amountMsat, "description" to description)

    fun send(url: String, code: String, amountMsat: ULong, description: String): String =
        json("action" to "send", "url" to url, "code" to code, "amount_msat" to amountMsat, "description" to description)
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
        return ReceiptRead.Terms(ReceiptTerms(invoice, amount, description, expiry, url, id as String?, attribution))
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

/** Whether a line can still be accepted: pending, and coming to this wallet. */
internal fun canAccept(line: ReceiptLine): Boolean = line.incoming && line.state == "pending"

/** Those waiting for this wallet to accept first, then the other pending ones, then the rest, each in the order given. */
internal fun ordered(lines: List<ReceiptLine>): List<ReceiptLine> =
    lines.sortedBy { if (canAccept(it)) 0 else if (it.state == "pending") 1 else 2 }

/** The lines as one text to keep: each receipt a signed receipt can be checked from, one per line. */
internal fun receiptsExport(lines: List<ReceiptLine>): String? =
    lines.mapNotNull { it.receipt }.takeIf { it.isNotEmpty() }?.joinToString("\n")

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
